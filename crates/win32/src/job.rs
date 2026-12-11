//! Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and console Ctrl+C helpers.
//!
//! Ensures child helper processes like `millivolt-overlay.exe` are automatically terminated if
//! the hub dies abruptly (belt-and-suspenders alongside stdin EOF detection).

use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE};
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::core::PCWSTR;

use crate::Win32Error;

static CTRL_C_RECEIVED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn console_ctrl_handler(_ctrl_type: u32) -> BOOL {
    CTRL_C_RECEIVED.store(true, Ordering::SeqCst);
    BOOL(1)
}

/// Install a process-wide console Ctrl+C / Ctrl+Break handler that sets an atomic flag instead of
/// abruptly killing the process, allowing graceful shutdown of child overlays.
pub fn install_ctrl_c_handler() -> Result<(), Win32Error> {
    CTRL_C_RECEIVED.store(false, Ordering::SeqCst);
    // SAFETY: `console_ctrl_handler` has the exact `PHANDLER_ROUTINE` ABI and touches only an atomic.
    unsafe { SetConsoleCtrlHandler(Some(console_ctrl_handler), true) }.map_err(|e| {
        Win32Error::Api {
            api: "SetConsoleCtrlHandler",
            message: e.to_string(),
        }
    })
}

/// Returns `true` once Ctrl+C / Ctrl+Break / console close has been signaled.
pub fn ctrl_c_requested() -> bool {
    CTRL_C_RECEIVED.load(Ordering::SeqCst)
}

/// Owns a Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
/// When this handle is dropped (or the owning process crashes), Windows terminates assigned children.
pub struct KillOnCloseJob {
    handle: HANDLE,
}

// SAFETY: A job object handle is a kernel handle owned exclusively by this value; Win32 job
// APIs may be called on it from any thread, and it is closed exactly once in `Drop`.
unsafe impl Send for KillOnCloseJob {}

impl KillOnCloseJob {
    pub fn new() -> Result<Self, Win32Error> {
        // SAFETY: Creating an anonymous Job Object with default security attributes.
        let handle =
            unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|e| Win32Error::Api {
                api: "CreateJobObjectW",
                message: e.to_string(),
            })?;

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        // SAFETY: `handle` is a valid job handle and `info` matches `JobObjectExtendedLimitInformation`.
        let res = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if let Err(e) = res {
            // SAFETY: Cleaning up valid handle on setup error.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(Win32Error::Api {
                api: "SetInformationJobObject",
                message: e.to_string(),
            });
        }

        Ok(Self { handle })
    }

    /// Assign a spawned child process to this job object.
    pub fn assign_child(&self, child: &Child) -> Result<(), Win32Error> {
        let proc_handle = HANDLE(child.as_raw_handle());
        // SAFETY: Both `self.handle` (job) and `proc_handle` (live child process) are valid handles.
        unsafe { AssignProcessToJobObject(self.handle, proc_handle) }.map_err(|e| Win32Error::Api {
            api: "AssignProcessToJobObject",
            message: e.to_string(),
        })
    }
}

impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` was returned by `CreateJobObjectW` and is closed once.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_drops_kill_on_close_job() {
        let job = KillOnCloseJob::new().expect("CreateJobObjectW should succeed");
        drop(job);
    }
}
