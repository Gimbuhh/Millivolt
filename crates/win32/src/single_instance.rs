//! Per-user single-instance guard with "show the existing window" handoff.
//!
//! The first process creates a named mutex plus a named auto-reset event. A later launch sees the
//! mutex already exists, signals the event, and exits; the first process waits on the event (on a
//! background thread) and opens its window. Both objects live in the per-session `Local\`
//! namespace, so they never cross user sessions.
//!
//! A second named event (`Local\\<app>.Quit`) lets the uninstaller ask a running instance to exit
//! gracefully (`millivolt.exe --quit`) before files are removed.

use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_ABANDONED_0, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, OpenMutexW,
    SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// Outcome of [`acquire`].
pub enum SingleInstance {
    /// This process is the first instance and owns the guard.
    Primary(PrimaryInstance),
    /// Another instance already holds the guard and has been asked to show itself.
    AlreadyRunning,
}

/// Guard held by the first instance. Dropping it releases the mutex and event.
pub struct PrimaryInstance {
    mutex: OwnedHandle,
    event: OwnedHandle,
    quit_event: Option<OwnedHandle>,
}

struct OwnedHandle(HANDLE);

// SAFETY: Kernel object handles are process-wide and may be used and closed from any thread.
unsafe impl Send for OwnedHandle {}
// SAFETY: The handle value is only read (waited on / signalled) concurrently, never mutated.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    /// Block until the object is signalled. Returns `true` on a normal signal.
    fn wait_signalled(&self) -> bool {
        // SAFETY: `self.0` is a valid waitable kernel handle owned by this wrapper.
        unsafe { WaitForSingleObject(self.0, INFINITE) }.0 == 0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: We own this handle and close it exactly once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn mutex_name(app_id: &str) -> Vec<u16> {
    to_wide_str(&format!("Local\\{app_id}.SingleInstance"))
}

fn event_name(app_id: &str) -> Vec<u16> {
    to_wide_str(&format!("Local\\{app_id}.Activate"))
}

fn quit_event_name(app_id: &str) -> Vec<u16> {
    to_wide_str(&format!("Local\\{app_id}.Quit"))
}

/// Ask a running instance to quit. Returns `Ok(false)` when no instance is running.
pub fn request_quit(app_id: &str) -> Result<bool, Win32Error> {
    let name = quit_event_name(app_id);
    // SAFETY: `name` is a valid NUL-terminated UTF-16 buffer; we only need SetEvent rights.
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) })
    else {
        return Ok(false);
    };
    let event = OwnedHandle(event);
    // SAFETY: `event.0` is a valid event handle opened with EVENT_MODIFY_STATE.
    unsafe { SetEvent(event.0) }.map_err(|e| Win32Error::Api {
        api: "SetEvent",
        message: e.message(),
    })?;
    Ok(true)
}

/// Block (up to `timeout`) until the primary instance of `app_id` has exited. Returns `true`
/// when it exited or none was running. Event-driven: waits on the mutex the primary instance's
/// main thread owns, which the kernel abandons when that process ends.
pub fn wait_for_exit(app_id: &str, timeout: std::time::Duration) -> bool {
    let name = mutex_name(app_id);
    // SAFETY: `name` is a valid NUL-terminated UTF-16 buffer; SYNCHRONIZE is enough to wait.
    let Ok(mutex) =
        (unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) })
    else {
        return true;
    };
    let mutex = OwnedHandle(mutex);
    let ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `mutex.0` is a valid mutex handle opened with SYNCHRONIZE.
    let r = unsafe { WaitForSingleObject(mutex.0, ms) };
    // Acquiring it (abandoned or not) means no live primary instance holds it any more. The
    // handle closes on drop; this process exits right after, releasing any ownership.
    r == WAIT_ABANDONED_0 || r == WAIT_OBJECT_0
}

/// Try to become the single instance for `app_id` (a fixed, hardcoded identifier).
///
/// Returns [`SingleInstance::AlreadyRunning`] after signalling the existing instance to show its
/// window. The caller should then exit.
pub fn acquire(app_id: &str) -> Result<SingleInstance, Win32Error> {
    let mutex_name = mutex_name(app_id);
    // The first instance creates the mutex *owned* by its main thread, so the mutex is abandoned
    // (and waiters wake) exactly when that process exits; see [`wait_for_exit`]. For an existing
    // mutex the initial-owner flag is ignored.
    // SAFETY: `mutex_name` is a valid NUL-terminated UTF-16 buffer that outlives the call.
    let mutex = unsafe { CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr())) }.map_err(|e| {
        Win32Error::Api {
            api: "CreateMutexW",
            message: e.message(),
        }
    })?;
    let mutex = OwnedHandle(mutex);
    // SAFETY: Reads the calling thread's last-error value set by `CreateMutexW` above.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;

    if already_exists {
        signal_existing(app_id)?;
        return Ok(SingleInstance::AlreadyRunning);
    }

    let event_name = event_name(app_id);
    // SAFETY: `event_name` is a valid NUL-terminated UTF-16 buffer; auto-reset, initially unset.
    let event =
        unsafe { CreateEventW(None, false, false, PCWSTR(event_name.as_ptr())) }.map_err(|e| {
            Win32Error::Api {
                api: "CreateEventW",
                message: e.message(),
            }
        })?;
    let quit_name = quit_event_name(app_id);
    // SAFETY: `quit_name` is a valid NUL-terminated UTF-16 buffer; auto-reset, initially unset.
    let quit_event = unsafe { CreateEventW(None, false, false, PCWSTR(quit_name.as_ptr())) }
        .ok()
        .map(OwnedHandle);
    Ok(SingleInstance::Primary(PrimaryInstance {
        mutex,
        event: OwnedHandle(event),
        quit_event,
    }))
}

fn signal_existing(app_id: &str) -> Result<(), Win32Error> {
    let event_name = event_name(app_id);
    // SAFETY: `event_name` is a valid NUL-terminated UTF-16 buffer; we only need SetEvent rights.
    let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(event_name.as_ptr())) }
        .map_err(|e| Win32Error::Api {
            api: "OpenEventW",
            message: e.message(),
        })?;
    let event = OwnedHandle(event);
    // SAFETY: `event.0` is a valid event handle opened with EVENT_MODIFY_STATE.
    unsafe { SetEvent(event.0) }.map_err(|e| Win32Error::Api {
        api: "SetEvent",
        message: e.message(),
    })
}

impl PrimaryInstance {
    /// Spawn a background thread that calls `on_quit` once when `request_quit` is signalled.
    /// Call before [`Self::listen_for_activation`]. Blocks in the kernel (no polling).
    pub fn listen_for_quit(
        &mut self,
        on_quit: impl FnOnce() + Send + 'static,
    ) -> Result<Option<JoinHandle<()>>, Win32Error> {
        let Some(quit) = self.quit_event.take() else {
            return Ok(None);
        };
        let handle = thread::Builder::new()
            .name("single-instance-quit".into())
            .spawn(move || {
                if quit.wait_signalled() {
                    on_quit();
                }
            })?;
        Ok(Some(handle))
    }

    /// Spawn a background thread that calls `on_activate` every time a later launch asks this
    /// instance to show itself. The thread blocks in the kernel between requests (no polling) and
    /// ends with the process.
    pub fn listen_for_activation(
        self,
        on_activate: impl Fn() + Send + 'static,
    ) -> Result<JoinHandle<()>, Win32Error> {
        let handle = thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                let PrimaryInstance { mutex, event, .. } = self;
                let _mutex = mutex;
                while event.wait_signalled() {
                    on_activate();
                }
            })?;
        Ok(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn quit_request_reaches_primary_and_wait_follows_its_exit() {
        let app_id = format!("Millivolt.Test.{}", std::process::id());
        let (ready_tx, ready_rx) = mpsc::channel();
        let (quit_tx, quit_rx) = mpsc::channel();
        let id = app_id.clone();
        // The primary instance lives on its own thread; it "exits" when that thread ends.
        let primary = thread::spawn(move || {
            let Ok(SingleInstance::Primary(mut p)) = acquire(&id) else {
                panic!("expected primary instance");
            };
            p.listen_for_quit(move || {
                let _ = quit_tx.send(());
            })
            .unwrap();
            ready_tx.send(()).unwrap();
            quit_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(p);
        });
        ready_rx.recv().unwrap();

        // Still running: a short wait times out.
        assert!(!wait_for_exit(&app_id, Duration::from_millis(50)));
        assert!(request_quit(&app_id).unwrap());
        assert!(wait_for_exit(&app_id, Duration::from_secs(5)));
        primary.join().unwrap();

        // Nothing running any more.
        assert!(!request_quit(&app_id).unwrap());
        assert!(wait_for_exit(&app_id, Duration::from_millis(10)));
    }
}
