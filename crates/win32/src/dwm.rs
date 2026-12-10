//! Window-frame helpers for the desktop app's integrated title bar: the Windows build number
//! (to decide whether the Mica backdrop is available) and forcing a dark window frame so Mica
//! is tinted dark even when Windows itself uses the light theme.

use std::ffi::c_void;

use windows::Win32::Foundation::{BOOL, ERROR_SUCCESS, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::PCWSTR;

use crate::to_wide_str;

/// First Windows 11 build with `DWMWA_SYSTEMBACKDROP_TYPE` (22H2). Older builds ignore the
/// Mica request, so the app must paint an opaque background there.
pub const MICA_MIN_BUILD: u32 = 22621;

/// Windows build number from `HKLM\...\CurrentVersion\CurrentBuildNumber`, or `None` if it
/// cannot be read.
pub fn windows_build_number() -> Option<u32> {
    let subkey = to_wide_str(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let value = to_wide_str("CurrentBuildNumber");
    let mut buf = [0u16; 32];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: both names are NUL-terminated; `buf`/`len` describe a writable buffer whose size in
    // bytes is passed in `len`, and RegGetValueW NUL-terminates REG_SZ data it returns.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            Some(&mut len),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let chars = (len as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..chars]);
    text.trim_end_matches('\0').trim().parse().ok()
}

/// Whether this Windows build can show the Mica backdrop.
pub fn supports_mica() -> bool {
    windows_build_number().is_some_and(|b| b >= MICA_MIN_BUILD)
}

/// Ask DWM to draw `hwnd`'s frame (and Mica tint) in dark mode. Returns `false` if the call
/// failed or `hwnd` is null.
pub fn set_dark_window_frame(hwnd: isize, dark: bool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let value = BOOL::from(dark);
    // SAFETY: `hwnd` is a window handle owned by this process; the attribute takes a BOOL and we
    // pass a pointer to one with its exact size.
    unsafe {
        DwmSetWindowAttribute(
            HWND(hwnd as *mut c_void),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&value as *const BOOL).cast::<c_void>(),
            std::mem::size_of::<BOOL>() as u32,
        )
    }
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_number_is_readable_on_supported_windows() {
        // Every supported Windows (10 22H2 = 19045 and later) has a numeric build here.
        let build = windows_build_number().expect("CurrentBuildNumber should be readable");
        assert!(build >= 10240, "unexpected build {build}");
    }

    #[test]
    fn dark_frame_rejects_null_window() {
        assert!(!set_dark_window_frame(0, true));
    }
}
