//! Display-driver reload watcher: `CM_Register_Notification` for the display-adapter device
//! interface (`GUID_DEVINTERFACE_DISPLAY_ADAPTER`), counting arrivals of the NVIDIA adapter.
//!
//! Verified 2026-12-12 on Windows 11 build 26300 (RTX 5070 Ti, driver 621.47), from a SYSTEM
//! process in Session 0 and from the user session: `pnputil /restart-device` on the GPU removes
//! the NVIDIA adapter interface, and it arrives again about 2 s later. Registering reports only
//! later changes, never adapters that are already present.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use millivolt_shared::DisplayReloadSource;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_EVENT_DATA,
    CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
    CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Devices::Display::GUID_DEVINTERFACE_DISPLAY_ADAPTER;

use crate::Win32Error;

/// Whether a display-adapter interface symbolic link belongs to an NVIDIA PCI device, such as
/// `\\?\PCI#VEN_10DE&DEV_2C05&...#{5b45201d-...}`.
pub fn is_nvidia_adapter_link(link: &str) -> bool {
    link.to_ascii_uppercase().contains("VEN_10DE")
}

struct Context {
    arrivals: AtomicU32,
}

/// Reads the null-terminated symbolic link that follows `CM_NOTIFY_EVENT_DATA`'s class GUID.
///
/// # Safety
/// `data` must point to a device-interface `CM_NOTIFY_EVENT_DATA` of `size` bytes.
unsafe fn symbolic_link(data: *const CM_NOTIFY_EVENT_DATA, size: u32) -> String {
    // SAFETY: the caller guarantees a device-interface event; the link is a WSTR inside the
    // `size` bytes the PnP manager passed, so the scan is bounded by `size`.
    unsafe {
        let start = std::ptr::addr_of!((*data).u.DeviceInterface.SymbolicLink).cast::<u16>();
        let offset = start.cast::<u8>().offset_from(data.cast::<u8>()).max(0) as usize;
        let max = (size as usize).saturating_sub(offset) / 2;
        let mut len = 0;
        while len < max && *start.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(start, len))
    }
}

// SAFETY: called by the PnP manager on its own thread. `context` points to the `Context` boxed in
// `DisplayReloadWatcher`, which outlives the registration (`CM_Unregister_Notification` waits for
// running callbacks before `Drop` frees it).
unsafe extern "system" fn notify_callback(
    _notify: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    data: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    if action != CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL || context.is_null() || data.is_null() {
        return 0;
    }
    // SAFETY: interface arrivals carry device-interface event data (filter type DEVICEINTERFACE).
    let link = unsafe { symbolic_link(data, size) };
    if is_nvidia_adapter_link(&link) {
        // SAFETY: see the function comment.
        let ctx = unsafe { &*(context as *const Context) };
        ctx.arrivals.fetch_add(1, Ordering::SeqCst);
    }
    0
}

/// Live watcher; unregisters on drop.
pub struct DisplayReloadWatcher {
    handle: HCMNOTIFICATION,
    context: *mut Context,
}

// SAFETY: the handle is used only to unregister once in `Drop`; the context is reached through an
// atomic counter only.
unsafe impl Send for DisplayReloadWatcher {}
// SAFETY: shared references only read the atomic counter.
unsafe impl Sync for DisplayReloadWatcher {}

impl DisplayReloadWatcher {
    pub fn start() -> Result<Self, Win32Error> {
        let context = Box::into_raw(Box::new(Context {
            arrivals: AtomicU32::new(0),
        }));
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = GUID_DEVINTERFACE_DISPLAY_ADAPTER;
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: `filter` is fully initialised; `context` stays valid until `Drop` has
        // unregistered the handle.
        let result = unsafe {
            CM_Register_Notification(
                &filter,
                Some(context.cast_const().cast()),
                Some(notify_callback),
                &mut handle,
            )
        };
        if result != CR_SUCCESS {
            // SAFETY: registration failed, so no callback can hold the context.
            drop(unsafe { Box::from_raw(context) });
            return Err(Win32Error::Api {
                api: "CM_Register_Notification",
                message: format!("CONFIGRET {}", result.0),
            });
        }
        Ok(Self { handle, context })
    }
}

impl DisplayReloadSource for DisplayReloadWatcher {
    fn drain_reloads(&self) -> u32 {
        // SAFETY: the context lives as long as `self`.
        unsafe { &*self.context }.arrivals.swap(0, Ordering::SeqCst)
    }
}

impl Drop for DisplayReloadWatcher {
    fn drop(&mut self) {
        // SAFETY: the handle came from a successful registration and is unregistered once;
        // unregistering waits for running callbacks, so the context can be freed afterwards.
        unsafe {
            let _ = CM_Unregister_Notification(self.handle);
            drop(Box::from_raw(self.context));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nvidia_adapter_links_count() {
        assert!(is_nvidia_adapter_link(
            r"\\?\PCI#VEN_10DE&DEV_2C05&SUBSYS_53151462&REV_A1#B251A9974E2DB04800#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"
        ));
        assert!(is_nvidia_adapter_link(
            r"\\?\pci#ven_10de&dev_2c05#x#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"
        ));
        // The integrated AMD GPU, Microsoft Basic Display and a virtual display adapter.
        assert!(!is_nvidia_adapter_link(
            r"\\?\PCI#VEN_1002&DEV_13C0&SUBSYS_88771043&REV_CB#4&1ebe6a9c&0&0041#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"
        ));
        assert!(!is_nvidia_adapter_link(
            r"\\?\ROOT#BasicDisplay#0000#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"
        ));
        assert!(!is_nvidia_adapter_link(
            r"\\?\ROOT#DISPLAY#0000#{5b45201d-f2f2-4f3b-85bb-30ff1f953599}"
        ));
    }
}
