//! Authenticode verification (`WinVerifyTrust`) with signer-name pinning (AGENTS.md §7.B).
//!
//! Used as defence in depth next to the SHA-256 from the signed manifest: a file must carry a
//! valid, trusted, non-revoked Authenticode signature (whole-chain revocation checking) whose
//! leaf certificate's simple display name (subject CN) equals the manifest's expected publisher,
//! e.g. `namazso.eu` for PawnIO or `Intel Corporation` for PresentMon (§9 V-13).

use std::path::Path;

use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Security::Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW};
use windows::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CHOICE_FILE, WTD_REVOCATION_CHECK_CHAIN, WTD_REVOKE_WHOLECHAIN, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};
use windows::core::PCWSTR;

use crate::to_wide_null;

/// Verify `path`'s Authenticode signature and return the signer's simple display name.
pub fn verify_authenticode(path: &Path) -> Result<String, String> {
    let wide = to_wide_null(path.as_os_str());
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE::default(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_REVOCATION_CHECK_CHAIN,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // `INVALID_HANDLE_VALUE` as the window: never show UI.
    let no_ui = HWND(-1isize as *mut core::ffi::c_void);

    // SAFETY: `data` and `file_info` (and the `wide` path buffer they point at) live until the
    // closing `WinVerifyTrust(WTD_STATEACTION_CLOSE)` call below, which releases the state data.
    unsafe {
        let status = WinVerifyTrust(no_ui, &mut action, (&mut data as *mut WINTRUST_DATA).cast());
        let result = if status != 0 {
            Err(format!(
                "Authenticode verification failed for '{}' (WinVerifyTrust 0x{:08X})",
                path.display(),
                status as u32
            ))
        } else {
            signer_name(data.hWVTStateData).ok_or_else(|| {
                format!(
                    "could not read the Authenticode signer of '{}'",
                    path.display()
                )
            })
        };
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        let _ = WinVerifyTrust(no_ui, &mut action, (&mut data as *mut WINTRUST_DATA).cast());
        result
    }
}

/// Verify the signature and require the signer name to equal `expected_publisher` exactly.
pub fn verify_authenticode_publisher(path: &Path, expected_publisher: &str) -> Result<(), String> {
    let signer = verify_authenticode(path)?;
    if signer == expected_publisher {
        Ok(())
    } else {
        Err(format!(
            "Authenticode signer of '{}' is '{signer}', expected '{expected_publisher}'",
            path.display()
        ))
    }
}

/// # Safety
/// `state` must be the `hWVTStateData` of a successful, not yet closed `WinVerifyTrust` call.
unsafe fn signer_name(state: HANDLE) -> Option<String> {
    // SAFETY: Guaranteed by the caller; every pointer is null-checked before dereferencing and
    // all of them point into the provider data owned by `state`.
    unsafe {
        let prov = WTHelperProvDataFromStateData(state);
        if prov.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
        if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return None;
        }
        let cert = (*(*signer).pasCertChain).pCert;
        if cert.is_null() {
            return None;
        }
        let mut buf = [0u16; 256];
        let len = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut buf));
        if len <= 1 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..(len as usize - 1)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_file_is_rejected() {
        let dir = std::env::temp_dir().join(format!("mv_authenticode_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("unsigned.exe");
        std::fs::write(&file, b"MZ not really an executable").unwrap();
        assert!(verify_authenticode(&file).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live check (run manually): `MV_AUTHENTICODE_FILE=<path> MV_AUTHENTICODE_PUBLISHER=<name>
    /// cargo test -p millivolt-win32 live_authenticode -- --ignored --nocapture`.
    #[test]
    #[ignore = "live: needs a signed file path and network access for revocation checks"]
    fn live_authenticode_signer_matches_expected_publisher() {
        let file = std::env::var("MV_AUTHENTICODE_FILE").expect("MV_AUTHENTICODE_FILE");
        let expected =
            std::env::var("MV_AUTHENTICODE_PUBLISHER").expect("MV_AUTHENTICODE_PUBLISHER");
        let signer = verify_authenticode(Path::new(&file)).expect("signature must verify");
        println!("signer of {file}: {signer}");
        assert_eq!(signer, expected);
        assert!(verify_authenticode_publisher(Path::new(&file), "Someone Else").is_err());
    }
}
