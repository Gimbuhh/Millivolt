//! Power requests that keep the PC awake (and optionally the displays on) while a long GPU test
//! runs.
//!
//! `PowerCreateRequest` / `PowerSetRequest` (kernel32): a system-required request stops sleep for
//! inactivity, and a display-required request also stops the displays from turning off, until the
//! request is cleared or its handle closed. `powercfg /requests` lists it with its reason.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{
    POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest,
};
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::core::PWSTR;

use crate::Win32Error;
use millivolt_shared::{Clock, SystemClock};

/// Wall time for events, unbiased interrupt time for active durations.
pub struct WindowsClock;

impl Clock for WindowsClock {
    fn now_unix_s(&self) -> u64 {
        SystemClock.now_unix_s()
    }
    fn now_unix_ms(&self) -> u64 {
        SystemClock.now_unix_ms()
    }
    fn monotonic_ms(&self) -> u64 {
        SystemClock.monotonic_ms()
    }

    fn awake_ms(&self) -> Option<u64> {
        let mut ticks = 0;
        // SAFETY: ticks is a valid writable u64. The API returns 100 ns units.
        unsafe {
            windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut ticks)
        }
        .as_bool()
        .then_some(ticks / 10_000)
    }
}

/// `POWER_REQUEST_CONTEXT_VERSION` (0 in `windows` 0.58 `Win32::System::SystemServices`).
const POWER_REQUEST_CONTEXT_VERSION: u32 = 0;
const ALL: [POWER_REQUEST_TYPE; 2] = [PowerRequestSystemRequired, PowerRequestDisplayRequired];

/// Keeps the PC awake, and the displays on when asked, while it lives.
pub struct PowerRequest {
    handle: HANDLE,
}

// SAFETY: the handle is a kernel object handle, usable from any thread.
unsafe impl Send for PowerRequest {}

impl PowerRequest {
    /// `reason` is shown by `powercfg /requests`. `displays`: keep the displays on too.
    pub fn new(reason: &str, displays: bool) -> Result<Self, Win32Error> {
        let mut text = crate::to_wide_str(reason);
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: PWSTR(text.as_mut_ptr()),
            },
        };
        // SAFETY: `context` and the string it points to outlive the call, which copies the
        // reason. The returned handle is owned by `PowerRequest` and closed in `Drop`.
        let handle =
            unsafe { PowerCreateRequest(&context) }.map_err(|e| api("PowerCreateRequest", e))?;
        let request = Self { handle };
        for kind in &ALL[..if displays { 2 } else { 1 }] {
            // SAFETY: `handle` is the live power request created above.
            unsafe { PowerSetRequest(request.handle, *kind) }
                .map_err(|e| api("PowerSetRequest", e))?;
        }
        Ok(request)
    }
}

impl Drop for PowerRequest {
    fn drop(&mut self) {
        for kind in ALL {
            // SAFETY: `handle` is the live power request. Clearing a request that was never set
            // fails harmlessly.
            let _ = unsafe { PowerClearRequest(self.handle, kind) };
        }
        // SAFETY: we own the handle and close it once.
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

fn api(api: &'static str, e: windows::core::Error) -> Win32Error {
    Win32Error::Api {
        api,
        message: e.message().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_requests_are_created_set_and_released() {
        for displays in [false, true] {
            let request = PowerRequest::new("Millivolt test", displays).expect("power request");
            drop(request);
        }
        // A second request works after the first was released.
        PowerRequest::new("Millivolt test", false).expect("second power request");
    }

    /// Manual check: run `powercfg /requests` (elevated) while this holds the request.
    #[test]
    #[ignore]
    fn hold_an_awake_request_for_45_seconds() {
        let _request = PowerRequest::new("Millivolt Auto-tune is testing the graphics card", false)
            .expect("power request");
        std::thread::sleep(std::time::Duration::from_secs(45));
    }
}
