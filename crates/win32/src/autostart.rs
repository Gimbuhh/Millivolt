//! Standard-user Windows logon autostart (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)
//! per AGENTS.md §5.B and H4 (never elevated).

use std::path::Path;

use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const MILLIVOLT_RUN_VALUE: &str = "Millivolt";

/// Format the quoted autostart command line launching the tray app minimized at logon.
pub fn format_autostart_command(exe_path: &Path) -> String {
    format!("\"{}\" --minimized", exe_path.display())
}

/// Check whether the given HKCU Run autostart entry currently exists.
pub fn is_hkcu_autostart_enabled(value_name: &str) -> Result<bool, Win32Error> {
    let subkey = to_wide_str(RUN_SUBKEY);
    let val_name = to_wide_str(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: `subkey` is NUL-terminated; `hkey` is a valid out-pointer closed before return.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status.is_err() {
        return Err(Win32Error::Api {
            api: "RegOpenKeyExW",
            message: format!("failed opening HKCU Run key: {status:?}"),
        });
    }

    let mut data_len = 0u32;
    // SAFETY: `hkey` is open and valid; querying required byte length with null buffer.
    let query = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut data_len),
        )
    };
    // SAFETY: `hkey` was successfully opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }

    if query == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if query.is_err() {
        return Err(Win32Error::Api {
            api: "RegQueryValueExW",
            message: format!("failed querying HKCU Run value '{value_name}': {query:?}"),
        });
    }
    Ok(data_len > 2)
}

/// Enable (`Some(command_line)`) or disable (`None`) the given HKCU Run autostart entry.
pub fn set_hkcu_autostart(value_name: &str, command_line: Option<&str>) -> Result<(), Win32Error> {
    let subkey = to_wide_str(RUN_SUBKEY);
    let val_name = to_wide_str(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: `subkey` is NUL-terminated; `hkey` is closed before returning.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status.is_err() {
        return Err(Win32Error::Api {
            api: "RegOpenKeyExW",
            message: format!("failed opening HKCU Run key for write: {status:?}"),
        });
    }

    let result = match command_line {
        Some(cmd) => {
            let wide = to_wide_str(cmd);
            // SAFETY: `wide` is a valid UTF-16 NUL-terminated slice whose byte slice matches `wide.len() * 2`.
            let bytes =
                unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
            // SAFETY: `hkey` is open with `KEY_SET_VALUE` and `val_name`/`bytes` are valid.
            let set =
                unsafe { RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes)) };
            if set.is_err() {
                Err(Win32Error::Api {
                    api: "RegSetValueExW",
                    message: format!("failed writing HKCU Run value '{value_name}': {set:?}"),
                })
            } else {
                Ok(())
            }
        }
        None => {
            // SAFETY: `hkey` is open with `KEY_SET_VALUE` and `val_name` is NUL-terminated.
            let del = unsafe { RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr())) };
            if del.is_ok() || del == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(Win32Error::Api {
                    api: "RegDeleteValueW",
                    message: format!("failed deleting HKCU Run value '{value_name}': {del:?}"),
                })
            }
        }
    };

    // SAFETY: `hkey` was successfully opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn formats_quoted_minimized_autostart_command() {
        let p = PathBuf::from(r"C:\Program Files\Millivolt\millivolt.exe");
        assert_eq!(
            format_autostart_command(&p),
            r#""C:\Program Files\Millivolt\millivolt.exe" --minimized"#
        );
    }
}
