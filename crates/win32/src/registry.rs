//! HKLM helpers: read-only detection of installed components (AGENTS.md §7.B, §9 O-3/O-4), and
//! the service's volatile "already started this boot" marker (§5.B).
//!
//! Installed versions of PawnIO and the PresentMon Service come from their Windows "Uninstall"
//! entries (64-bit registry view): `HKLM\...\Uninstall\PawnIO` (`DisplayVersion` `2.2.0.0`) and
//! the PresentMon MSI product key `{GUID}` (`DisplayName` `Intel(R) PresentMon`), verified on the
//! reference machine on 2026-12-10.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_CREATE_KEY_DISPOSITION,
    REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::{Win32Error, to_wide_str};

/// Volatile key the service creates at every start. Windows never writes volatile keys to disk,
/// so it exists only until the next reboot (`REG_OPTION_VOLATILE`). The installer deletes
/// `HKLM\SOFTWARE\Millivolt` on uninstall.
pub const SERVICE_BOOT_MARKER_KEY: &str = r"SOFTWARE\Millivolt\ServiceStartedThisBoot";

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

/// One Windows "Apps & features" uninstall entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UninstallEntry {
    /// Registry subkey name (product code `{GUID}` for MSI packages).
    pub key_name: String,
    pub display_name: Option<String>,
    pub display_version: Option<String>,
    pub quiet_uninstall_string: Option<String>,
}

struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by `RegOpenKeyExW` and is closed exactly once.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_hklm(subkey: &str) -> Option<OwnedKey> {
    let sub = to_wide_str(subkey);
    let mut key = HKEY::default();
    // SAFETY: `sub` is NUL-terminated; `key` is a valid out-pointer wrapped for closing.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            0,
            KEY_READ | KEY_WOW64_64KEY,
            &mut key,
        )
    };
    (status == ERROR_SUCCESS).then_some(OwnedKey(key))
}

fn read_string(key: HKEY, subkey: Option<&str>, value: &str) -> Option<String> {
    let sub = subkey.map(to_wide_str);
    let sub_ptr = sub.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    let val = to_wide_str(value);
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: `key` is an open registry key; every buffer outlives the call and `bytes` is its
    // size in bytes. `RRF_RT_REG_SZ` guarantees NUL-terminated string data.
    let status = unsafe {
        RegGetValueW(
            key,
            sub_ptr,
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let chars = (bytes as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..chars]);
    let s = s.trim_end_matches('\0').trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Read a `REG_SZ` value from `HKLM\<subkey>` (64-bit view).
pub fn read_hklm_string(subkey: &str, value: &str) -> Option<String> {
    let key = open_hklm(subkey)?;
    read_string(key.0, None, value)
}

/// All HKLM uninstall entries (64-bit view).
pub fn uninstall_entries() -> Vec<UninstallEntry> {
    let Some(root) = open_hklm(UNINSTALL_KEY) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for index in 0u32..4096 {
        let mut name = vec![0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `root` is open; `name` has `len` UTF-16 units of capacity.
        let status = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                PWSTR(name.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        let key_name = String::from_utf16_lossy(&name[..len as usize]);
        out.push(UninstallEntry {
            display_name: read_string(root.0, Some(&key_name), "DisplayName"),
            display_version: read_string(root.0, Some(&key_name), "DisplayVersion"),
            quiet_uninstall_string: read_string(root.0, Some(&key_name), "QuietUninstallString"),
            key_name,
        });
    }
    out
}

/// The uninstall entry whose subkey name equals `key_name` (case-insensitive).
pub fn uninstall_entry_by_key(key_name: &str) -> Option<UninstallEntry> {
    uninstall_entries()
        .into_iter()
        .find(|e| e.key_name.eq_ignore_ascii_case(key_name))
}

/// The first uninstall entry whose `DisplayName` equals `display_name`.
pub fn uninstall_entry_by_display_name(display_name: &str) -> Option<UninstallEntry> {
    uninstall_entries()
        .into_iter()
        .find(|e| e.display_name.as_deref() == Some(display_name))
}

/// Creates the volatile [`SERVICE_BOOT_MARKER_KEY`] and returns whether this call created it, i.e.
/// whether this is the service's first start since Windows booted. Needs write access to HKLM
/// (the service runs as SYSTEM).
pub fn mark_service_started_this_boot() -> Result<bool, Win32Error> {
    let sub = to_wide_str(SERVICE_BOOT_MARKER_KEY);
    let mut key = HKEY::default();
    let mut disposition = REG_CREATE_KEY_DISPOSITION::default();
    // SAFETY: `sub` is NUL-terminated; `key` and `disposition` are valid out-pointers, and the key
    // is wrapped in `OwnedKey` so it is closed exactly once.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(sub.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_VOLATILE,
            KEY_READ | KEY_WOW64_64KEY,
            None,
            &mut key,
            Some(&mut disposition),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(Win32Error::Api {
            api: "RegCreateKeyExW",
            message: format!("failed creating the service boot marker: {status:?}"),
        });
    }
    let _key = OwnedKey(key);
    Ok(disposition == REG_CREATED_NEW_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerating_uninstall_entries_does_not_fail() {
        // Every Windows installation has at least one uninstall entry; the call must not panic.
        let _ = uninstall_entries();
        assert_eq!(
            read_hklm_string(r"SOFTWARE\Millivolt\DoesNotExist", "X"),
            None
        );
    }
}
