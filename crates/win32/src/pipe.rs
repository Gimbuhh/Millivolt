//! Named-pipe server and client with Millivolt's pipe security rules (first instance, local clients only, restricted DACL).

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};

use millivolt_shared::MAX_FRAME_BYTES;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    GetNamedPipeClientSessionId, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::core::PCWSTR;

use crate::acl::{OwnedSecurityDescriptor, PIPE_SDDL};
use crate::process::{active_console_session_id, query_process_image_path, query_service_pid};
use crate::{Win32Error, to_wide_str};

/// Audited identity of a connected named-pipe client.
#[derive(Clone, Debug)]
pub struct PipeClientIdentity {
    pub pid: u32,
    pub session_id: u32,
    pub image_path: Option<String>,
    pub is_active_console_session: bool,
}

/// Active server-side pipe connection. Disconnects and closes on `Drop`.
pub struct PipeConnection {
    handle: HANDLE,
    identity: PipeClientIdentity,
}

// SAFETY: Win32 named-pipe `HANDLE`s are process-wide kernel handles (not thread-affine)
// and `PipeConnection` exclusively owns `handle`, closing it once in `Drop`.
unsafe impl Send for PipeConnection {}

impl PipeConnection {
    pub fn identity(&self) -> &PipeClientIdentity {
        &self.identity
    }
}

impl Read for PipeConnection {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut read_bytes = 0u32;
        let to_read = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: `self.handle` is a valid connected pipe handle and `buf` is valid for `to_read` bytes.
        let res = unsafe {
            windows::Win32::Storage::FileSystem::ReadFile(
                self.handle,
                Some(&mut buf[..to_read as usize]),
                Some(&mut read_bytes),
                None,
            )
        };
        match res {
            Ok(()) => Ok(read_bytes as usize),
            Err(e)
                if e.code() == ERROR_BROKEN_PIPE.to_hresult()
                    || e.code() == ERROR_PIPE_NOT_CONNECTED.to_hresult() =>
            {
                Ok(0)
            }
            Err(e) => Err(std::io::Error::from_raw_os_error(e.code().0)),
        }
    }
}

impl Write for PipeConnection {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut written = 0u32;
        let to_write = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        // SAFETY: `self.handle` is a valid connected pipe handle and `buf` is valid for `to_write` bytes.
        unsafe {
            windows::Win32::Storage::FileSystem::WriteFile(
                self.handle,
                Some(&buf[..to_write as usize]),
                Some(&mut written),
                None,
            )
            .map_err(|e| std::io::Error::from_raw_os_error(e.code().0))?;
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        // SAFETY: `self.handle` is a valid connected pipe handle.
        unsafe {
            let _ = windows::Win32::Storage::FileSystem::FlushFileBuffers(self.handle);
        }
        Ok(())
    }
}

impl Drop for PipeConnection {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: Disconnects and closes the owned pipe instance handle exactly once.
            unsafe {
                let _ = DisconnectNamedPipe(self.handle);
                let _ = CloseHandle(self.handle);
            }
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

/// Named-pipe listener enforcing those flags and the DACL.
pub struct NamedPipeListener {
    pipe_name: String,
    first_instance_pending: bool,
    sd: OwnedSecurityDescriptor,
}

impl NamedPipeListener {
    pub fn new(pipe_name: impl Into<String>) -> Result<Self, Win32Error> {
        let sd = OwnedSecurityDescriptor::from_sddl(PIPE_SDDL)?;
        Ok(Self {
            pipe_name: pipe_name.into(),
            first_instance_pending: true,
            sd,
        })
    }

    /// Create the next pipe instance (using `FILE_FLAG_FIRST_PIPE_INSTANCE` on the initial instance
    /// to prevent pipe-squatting) and block until a client connects.
    pub fn accept(&mut self) -> Result<PipeConnection, Win32Error> {
        let wide_name = to_wide_str(&self.pipe_name);
        let mut open_mode = PIPE_ACCESS_DUPLEX;
        if self.first_instance_pending {
            open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }

        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.sd.as_ptr(),
            bInheritHandle: false.into(),
        };

        let buf_size = (MAX_FRAME_BYTES + 4) as u32;
        // SAFETY: `wide_name` is null-terminated and `sa` points to `self.sd` which stays alive for this call.
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                buf_size,
                buf_size,
                5_000,
                Some(&sa),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            // SAFETY: `GetLastError` is safe immediately after a failed Win32 call.
            let err = unsafe { GetLastError() };
            return Err(Win32Error::Api {
                api: "CreateNamedPipeW",
                message: format!("Win32 error {}", err.0),
            });
        }
        self.first_instance_pending = false;

        // SAFETY: `handle` is a valid newly-created server pipe instance.
        let connect_res = unsafe { ConnectNamedPipe(handle, None) };
        if let Err(e) = connect_res {
            // `ERROR_PIPE_CONNECTED` means the client connected between CreateNamedPipeW and ConnectNamedPipe.
            if e.code() != ERROR_PIPE_CONNECTED.to_hresult() {
                // SAFETY: Close owned handle on error.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(Win32Error::Api {
                    api: "ConnectNamedPipe",
                    message: e.to_string(),
                });
            }
        }

        let mut client_pid: u32 = 0;
        let mut client_sid: u32 = u32::MAX;
        // SAFETY: `handle` is connected; out pointers are valid.
        unsafe {
            let _ = GetNamedPipeClientProcessId(handle, &mut client_pid);
            let _ = GetNamedPipeClientSessionId(handle, &mut client_sid);
        }

        let active_console = active_console_session_id();
        let is_active_console_session =
            active_console.is_some_and(|console_sid| console_sid == client_sid);
        let image_path = if client_pid != 0 {
            query_process_image_path(client_pid)
        } else {
            None
        };

        Ok(PipeConnection {
            handle,
            identity: PipeClientIdentity {
                pid: client_pid,
                session_id: client_sid,
                image_path,
                is_active_console_session,
            },
        })
    }
}

/// Client-side named pipe stream that verifies the server's PID against SCM before sending any bytes.
pub struct VerifiedPipeStream {
    file: File,
    server_pid: u32,
}

impl VerifiedPipeStream {
    /// Connect to `pipe_name` and verify `GetNamedPipeServerProcessId` matches the SCM PID of `service_name`.
    pub fn connect_verified(pipe_name: &str, service_name: &str) -> Result<Self, Win32Error> {
        let expected_pid = query_service_pid(service_name)?;
        Self::connect_with_expected_pid(pipe_name, Some(expected_pid))
    }

    /// Connect and verify against an explicit expected server PID (or `None` only for explicit
    /// `--dev-console` local testing where the server is not SCM-hosted).
    pub fn connect_with_expected_pid(
        pipe_name: &str,
        expected_pid: Option<u32>,
    ) -> Result<Self, Win32Error> {
        let wide_name = to_wide_str(pipe_name);
        // Retry only before connecting. Never replay a transmitted request.
        let mut retries = 10;
        let handle = loop {
            // SAFETY: wide_name remains terminated and live for the call.
            let opened = unsafe {
                CreateFileW(
                    PCWSTR(wide_name.as_ptr()),
                    0x12019b,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS,
                    HANDLE::default(),
                )
            };
            match opened {
                Ok(handle) => break handle,
                Err(e) if e.code() == ERROR_PIPE_BUSY.to_hresult() && retries > 0 => {
                    retries -= 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                Err(e) => {
                    return Err(Win32Error::Api {
                        api: "CreateFileW(pipe)",
                        message: e.to_string(),
                    });
                }
            }
        };

        let mut server_pid: u32 = 0;
        // SAFETY: `handle` is an open client pipe handle; `server_pid` is a valid out pointer.
        let pid_res = unsafe { GetNamedPipeServerProcessId(handle, &mut server_pid) };
        if let Err(e) = pid_res {
            // SAFETY: Close handle on error.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(Win32Error::Api {
                api: "GetNamedPipeServerProcessId",
                message: e.to_string(),
            });
        }

        if let Some(expected) = expected_pid
            && server_pid != expected
        {
            // SAFETY: Close handle immediately; never transmit data to an unverified server.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(Win32Error::ServerPidMismatch {
                pipe_pid: server_pid,
                scm_pid: expected,
            });
        }

        // SAFETY: `handle` is exclusively owned and valid; `OwnedHandle` closes it on Drop.
        let owned = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self {
            file: File::from(owned),
            server_pid,
        })
    }

    pub fn server_pid(&self) -> u32 {
        self.server_pid
    }
}

impl Read for VerifiedPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl Write for VerifiedPipeStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn client_rejects_mismatched_server_pid() {
        let pipe_name = format!(r"\\.\pipe\Millivolt.Test.{}", std::process::id());
        let mut listener = NamedPipeListener::new(&pipe_name).expect("create listener");
        let (tx, rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            let _ = tx.send(());
            // Keep the server end open until the client has read the server PID; closing it
            // early makes GetNamedPipeServerProcessId fail with ERROR_PIPE_NOT_CONNECTED.
            let conn = listener.accept();
            let _ = done_rx.recv();
            drop(conn);
        });
        let _ = rx.recv();

        // Deliberately pass a bogus expected PID (current PID + 1). `accept()` creates the pipe
        // instance on the other thread, and there is no OS event for "a pipe with this name now
        // exists" (WaitNamedPipe fails immediately while it doesn't), so retry the open until it
        // does. A fixed sleep was flaky on slow CI runners (the open failed with
        // ERROR_FILE_NOT_FOUND instead of reaching the PID check).
        let bogus_pid = std::process::id().wrapping_add(1);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let res = loop {
            let res = VerifiedPipeStream::connect_with_expected_pid(&pipe_name, Some(bogus_pid));
            match &res {
                Err(Win32Error::Api {
                    api: "CreateFileW(pipe)",
                    ..
                }) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                _ => break res,
            }
        };
        assert!(
            matches!(res, Err(Win32Error::ServerPidMismatch { .. })),
            "{:?}",
            res.as_ref().err()
        );
        let _ = done_tx.send(());
        let _ = handle.join();
    }
}
