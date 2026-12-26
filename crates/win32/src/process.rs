//! Process execution (direct Session 0 + retargeted-SYSTEM-token fallback), SCM queries,
//! and session/process inspection.

use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Security::{
    DuplicateTokenEx, SECURITY_ATTRIBUTES, SecurityImpersonation, SetTokenInformation,
    TOKEN_ALL_ACCESS, TokenPrimary, TokenSessionId,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTSFreeMemory, WTSGetActiveConsoleSessionId,
    WTSQuerySessionInformationW, WTSUserName,
};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_MANAGER_CONNECT,
    SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS_PROCESS,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetCurrentProcess, GetCurrentProcessId,
    GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_INFORMATION, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, STARTF_USESTDHANDLES,
    STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

use crate::{Win32Error, to_wide_null, to_wide_str};

/// Output collected from an executed child process.
#[derive(Clone, Debug)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Session ID of the current process (0 when running as a Windows service).
pub fn current_session_id() -> u32 {
    let mut sid = u32::MAX;
    // SAFETY: `GetCurrentProcessId` and `ProcessIdToSessionId` are thread-safe Win32 queries with a valid out pointer.
    unsafe {
        let pid = GetCurrentProcessId();
        let _ = ProcessIdToSessionId(pid, &mut sid);
    }
    sid
}

/// Active physical console session ID, or `None` if no session is attached (`0xFFFFFFFF`).
pub fn active_console_session_id() -> Option<u32> {
    // SAFETY: `WTSGetActiveConsoleSessionId` has no preconditions.
    let sid = unsafe { WTSGetActiveConsoleSessionId() };
    if sid == u32::MAX { None } else { Some(sid) }
}

/// Whether a user is signed in to the active console session (a session can exist at the
/// sign-in screen with no user).
pub fn console_user_signed_in() -> bool {
    let Some(sid) = active_console_session_id() else {
        return false;
    };
    let mut buf = PWSTR::null();
    let mut bytes = 0u32;
    // SAFETY: valid out pointers; on success `buf` is a WTS-allocated, null-terminated string that
    // is freed with `WTSFreeMemory` before returning.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            sid,
            WTSUserName,
            &mut buf,
            &mut bytes,
        )
        .is_err()
            || buf.is_null()
        {
            return false;
        }
        let signed_in = !buf.as_wide().is_empty();
        WTSFreeMemory(buf.0.cast());
        signed_in
    }
}

/// Seconds since Windows started.
pub fn system_uptime_s() -> u64 {
    // SAFETY: `GetTickCount64` has no preconditions.
    unsafe { GetTickCount64() / 1000 }
}

/// Query the full image path of a process by PID for audit logging.
pub fn query_process_image_path(pid: u32) -> Option<String> {
    // SAFETY: Process handle is checked for errors and closed before returning.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

/// Query the Service Control Manager for the PID of a running Windows service (clients verify the pipe server).
pub fn query_service_pid(service_name: &str) -> Result<u32, Win32Error> {
    let ssp = query_service_status(service_name)?;
    if ssp.dwProcessId == 0 {
        return Err(Win32Error::ServiceNotRunning {
            service: service_name.to_string(),
        });
    }
    Ok(ssp.dwProcessId)
}

/// Whether the SCM reports `service_name` as `SERVICE_RUNNING`. Unlike [`query_service_pid`] this
/// also works for kernel-driver services (e.g. `PawnIO`), which never have a process ID.
pub fn service_is_running(service_name: &str) -> bool {
    query_service_status(service_name).is_ok_and(|ssp| ssp.dwCurrentState == SERVICE_RUNNING)
}

fn query_service_status(service_name: &str) -> Result<SERVICE_STATUS_PROCESS, Win32Error> {
    let name_wide = to_wide_str(service_name);
    // SAFETY: Both SCM and service handles are closed before returning.
    unsafe {
        let scm =
            OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map_err(|e| {
                Win32Error::Api {
                    api: "OpenSCManagerW",
                    message: e.to_string(),
                }
            })?;

        let svc_res = OpenServiceW(scm, PCWSTR(name_wide.as_ptr()), SERVICE_QUERY_STATUS);
        let svc = match svc_res {
            Ok(h) => h,
            Err(e) => {
                let _ = CloseServiceHandle(scm);
                return Err(Win32Error::Api {
                    api: "OpenServiceW",
                    message: e.to_string(),
                });
            }
        };

        let mut ssp = SERVICE_STATUS_PROCESS::default();
        let mut bytes_needed = 0u32;
        let buf = std::slice::from_raw_parts_mut(
            (&mut ssp as *mut SERVICE_STATUS_PROCESS).cast::<u8>(),
            std::mem::size_of::<SERVICE_STATUS_PROCESS>(),
        );
        let qres = QueryServiceStatusEx(svc, SC_STATUS_PROCESS_INFO, Some(buf), &mut bytes_needed);
        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);

        qres.map_err(|e| Win32Error::Api {
            api: "QueryServiceStatusEx",
            message: e.to_string(),
        })?;

        Ok(ssp)
    }
}

/// How long a terminated process gets to exit before the caller stops waiting for it.
pub const KILL_GRACE: Duration = Duration::from_secs(10);
const KILL_GRACE_MS: u32 = 10_000;

/// Waits up to `timeout` for `child` to exit, without polling. `false` if it is still running.
pub fn wait_for_exit(child: &Child, timeout: Duration) -> bool {
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: the handle belongs to `child`, which outlives this call.
    unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), ms) == WAIT_OBJECT_0 }
}

/// Cap captured stdout/stderr per child process so a runaway tool cannot exhaust service memory.
const MAX_PROCESS_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

/// Execute `exe` directly in the current session (Session 0 when invoked from `hw-service`),
/// with `CREATE_NO_WINDOW`, piped stdout/stderr, a kill-on-close job, and a hard timeout.
pub fn run_direct_with_timeout(
    exe: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<ProcessOutput, Win32Error> {
    let job = crate::job::KillOnCloseJob::new().ok();
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()?;
    if let Some(ref j) = job {
        let _ = j.assign_child(&child);
    }

    // Drain stdout and stderr concurrently with a hard byte cap to avoid pipe deadlocks or OOM.
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    let stdout_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = stdout_pipe {
            let _ = p.take(MAX_PROCESS_OUTPUT_BYTES).read_to_end(&mut buf);
            let _ = std::io::copy(p, &mut std::io::sink());
        }
        buf
    });
    let stderr_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut p) = stderr_pipe {
            let _ = p.take(MAX_PROCESS_OUTPUT_BYTES).read_to_end(&mut buf);
            let _ = std::io::copy(p, &mut std::io::sink());
        }
        buf
    });

    if !wait_for_exit(&child, timeout) {
        let _ = child.kill();
        // A process stuck inside a driver may never exit, and a process it started can keep
        // the output pipes open. Wait for neither without a limit, or the caller hangs too.
        // The output readers end on their own once the pipes close.
        if wait_for_exit(&child, KILL_GRACE) {
            let _ = child.wait();
        }
        drop((stdout_thread, stderr_thread));
        return Err(Win32Error::ProcessTimeout {
            timeout_secs: timeout.as_secs(),
        });
    }
    let status = child.wait()?;

    let stdout_bytes = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();

    Ok(ProcessOutput {
        exit_code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
    })
}

/// Quote a single Windows command-line argument according to MSVCRT rules.
pub fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Fallback execution path (verified live):
/// duplicates the service's own `SYSTEM` token, retargets `TokenSessionId` to the active console
/// session, and spawns `exe` via `CreateProcessAsUserW` (never uses the user's unelevated token).
pub fn run_in_console_session_as_system(
    exe: &Path,
    args: &[String],
    target_session_id: u32,
    timeout: Duration,
) -> Result<ProcessOutput, Win32Error> {
    // SAFETY: Every Win32 handle is checked for errors and closed deterministically on all paths.
    unsafe {
        let mut self_token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut self_token).map_err(|e| {
            Win32Error::Api {
                api: "OpenProcessToken",
                message: e.to_string(),
            }
        })?;

        let mut dup_token = HANDLE::default();
        let dup_res = DuplicateTokenEx(
            self_token,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut dup_token,
        );
        let _ = CloseHandle(self_token);
        dup_res.map_err(|e| Win32Error::Api {
            api: "DuplicateTokenEx",
            message: e.to_string(),
        })?;

        if let Err(e) = SetTokenInformation(
            dup_token,
            TokenSessionId,
            (&target_session_id as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        ) {
            let _ = CloseHandle(dup_token);
            return Err(Win32Error::Api {
                api: "SetTokenInformation(TokenSessionId)",
                message: e.to_string(),
            });
        }

        let mut read_pipe = HANDLE::default();
        let mut write_pipe = HANDLE::default();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: true.into(),
        };
        if let Err(e) = CreatePipe(&mut read_pipe, &mut write_pipe, Some(&sa), 0) {
            let _ = CloseHandle(dup_token);
            return Err(Win32Error::Api {
                api: "CreatePipe",
                message: e.to_string(),
            });
        }
        let _ = SetHandleInformation(read_pipe, HANDLE_FLAG_INHERIT.0, Default::default());

        let mut cmdline = quote_win_arg(&exe.to_string_lossy());
        for arg in args {
            cmdline.push(' ');
            cmdline.push_str(&quote_win_arg(arg));
        }
        let mut cmdline_wide = to_wide_str(&cmdline);
        let app_wide = to_wide_null(exe.as_os_str());
        let mut desktop_wide = to_wide_str("winsta0\\default");

        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop_wide.as_mut_ptr()),
            dwFlags: STARTF_USESTDHANDLES,
            hStdOutput: write_pipe,
            hStdError: write_pipe,
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();

        let create_res = CreateProcessAsUserW(
            dup_token,
            PCWSTR(app_wide.as_ptr()),
            PWSTR(cmdline_wide.as_mut_ptr()),
            None,
            None,
            true,
            CREATE_NO_WINDOW,
            None,
            None,
            &si,
            &mut pi,
        );
        let _ = CloseHandle(dup_token);
        let _ = CloseHandle(write_pipe);

        if let Err(e) = create_res {
            let _ = CloseHandle(read_pipe);
            return Err(Win32Error::Api {
                api: "CreateProcessAsUserW",
                message: e.to_string(),
            });
        }

        // Drain pipe on a helper thread so we can wait with a hard timeout.
        let owned_read = OwnedHandle::from_raw_handle(read_pipe.0);
        let reader_thread = std::thread::spawn(move || {
            let mut file = File::from(owned_read);
            let mut buf = Vec::new();
            let _ = file.read_to_end(&mut buf);
            buf
        });

        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        let wait = WaitForSingleObject(pi.hProcess, timeout_ms);
        if wait == WAIT_TIMEOUT {
            let _ = TerminateProcess(pi.hProcess, 1);
            let _ = WaitForSingleObject(pi.hProcess, KILL_GRACE_MS);
            let _ = CloseHandle(pi.hThread);
            let _ = CloseHandle(pi.hProcess);
            // Never wait for the output reader: a process stuck in a driver keeps its pipe
            // open. The reader ends on its own once the pipe closes.
            drop(reader_thread);
            return Err(Win32Error::ProcessTimeout {
                timeout_secs: timeout.as_secs(),
            });
        }

        let mut exit_code: u32 = 1;
        if wait == WAIT_OBJECT_0 {
            let _ = GetExitCodeProcess(pi.hProcess, &mut exit_code);
        }
        let _ = CloseHandle(pi.hThread);
        let _ = CloseHandle(pi.hProcess);

        let combined = reader_thread.join().unwrap_or_default();
        Ok(ProcessOutput {
            exit_code: exit_code as i32,
            stdout: String::from_utf8_lossy(&combined).into_owned(),
            stderr: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_user_and_uptime_queries_do_not_fail() {
        // Signed in on a dev PC, maybe not on a CI runner; either way it must not panic.
        eprintln!("console user signed in: {}", console_user_signed_in());
        assert!(system_uptime_s() > 0);
    }

    #[test]
    fn service_state_check_covers_kernel_drivers() {
        // RpcSs (a user-mode service with a PID) and Tcpip (a kernel driver, PID 0, like PawnIO)
        // run on every Windows install.
        assert!(service_is_running("RpcSs"));
        assert!(query_service_pid("RpcSs").is_ok());
        assert!(service_is_running("Tcpip"));
        assert!(query_service_pid("Tcpip").is_err());
        assert!(!service_is_running("MillivoltNoSuchService"));
    }

    #[test]
    fn a_process_past_its_timeout_is_ended_and_a_finished_one_returns_its_output() {
        let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join(r"System32\cmd.exe");
        let args = |a: &str| a.split(' ').map(String::from).collect::<Vec<_>>();
        let out =
            run_direct_with_timeout(&cmd, &args("/c echo ok"), Duration::from_secs(30)).unwrap();
        assert_eq!((out.exit_code, out.stdout.trim()), (0, "ok"));
        let started = std::time::Instant::now();
        let slow = run_direct_with_timeout(
            &cmd,
            &args("/c ping -n 30 127.0.0.1"),
            Duration::from_millis(500),
        );
        assert!(matches!(slow, Err(Win32Error::ProcessTimeout { .. })));
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn quote_win_arg_handles_spaces_and_quotes() {
        assert_eq!(quote_win_arg("--mv"), "--mv");
        assert_eq!(
            quote_win_arg(r"C:\Program Data\a b.json"),
            r#""C:\Program Data\a b.json""#
        );
        assert_eq!(quote_win_arg(r#"a"b"#), r#""a\"b""#);
    }
}
