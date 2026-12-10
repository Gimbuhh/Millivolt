//! Per-user single-instance guard with "show the existing window" handoff.
//!
//! The first process creates a named mutex plus a named auto-reset event. A later launch sees the
//! mutex already exists, signals the event, and exits; the first process waits on the event (on a
//! background thread) and opens its window. Both objects live in the per-session `Local\`
//! namespace, so they never cross user sessions.

use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent,
    WaitForSingleObject,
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

/// Try to become the single instance for `app_id` (a fixed, hardcoded identifier).
///
/// Returns [`SingleInstance::AlreadyRunning`] after signalling the existing instance to show its
/// window. The caller should then exit.
pub fn acquire(app_id: &str) -> Result<SingleInstance, Win32Error> {
    let mutex_name = mutex_name(app_id);
    // SAFETY: `mutex_name` is a valid NUL-terminated UTF-16 buffer that outlives the call.
    let mutex = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }.map_err(|e| {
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
    Ok(SingleInstance::Primary(PrimaryInstance {
        mutex,
        event: OwnedHandle(event),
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
                let PrimaryInstance { mutex, event } = self;
                let _mutex = mutex;
                while event.wait_signalled() {
                    on_activate();
                }
            })?;
        Ok(handle)
    }
}
