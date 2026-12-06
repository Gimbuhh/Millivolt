//! Security descriptor, SDDL, and protected storage ACL inspection (AGENTS.md §4.C, §7.A).

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use millivolt_shared::StorageHealth;
use windows::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
    GetSecurityDescriptorControl, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SE_DACL_PROTECTED, WinBuiltinAdministratorsSid, WinLocalSystemSid,
};

/// Win32 `winnt.h` `ACCESS_ALLOWED_ACE_TYPE` constant (`0x0`).
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
use windows::Win32::Storage::FileSystem::{
    DELETE, FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_APPEND_DATA, FILE_DELETE_CHILD,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, WRITE_DAC, WRITE_OWNER,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_null, to_wide_str};

/// Protected SDDL DACL for `\\.\pipe\Millivolt.Service` (AGENTS.md §7.A):
/// - Protected DACL (`P`, no inheritance)
/// - `SY` (SYSTEM): Generic All (`GA`)
/// - `BA` (Builtin Administrators): Generic All (`GA`)
/// - `IU` (INTERACTIVE, S-1-5-4): Generic Read + Generic Write (`GRGW`)
/// - Nothing for `Everyone`, `NETWORK`, or anonymous.
pub const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

/// Mask of access rights that allow modifying, deleting, or weakening a directory/file ACL.
/// Deliberately excludes `FILE_GENERIC_WRITE` because that composite macro includes
/// `READ_CONTROL` (0x20000) and `SYNCHRONIZE` (0x100000), which are also part of benign
/// `Users:(RX)` (`0x001200A9`). All actual write/append/delete/ACL-change bits are listed explicitly.
const DANGEROUS_WRITE_MASK: u32 = FILE_WRITE_DATA.0
    | FILE_APPEND_DATA.0
    | FILE_ADD_FILE.0
    | FILE_ADD_SUBDIRECTORY.0
    | FILE_WRITE_EA.0
    | FILE_WRITE_ATTRIBUTES.0
    | FILE_DELETE_CHILD.0
    | DELETE.0
    | WRITE_DAC.0
    | WRITE_OWNER.0
    | GENERIC_WRITE.0
    | GENERIC_ALL.0;

/// RAII wrapper over a Win32 `PSECURITY_DESCRIPTOR` allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`
/// or `GetNamedSecurityInfoW` (freed with `LocalFree`).
pub struct OwnedSecurityDescriptor {
    raw: PSECURITY_DESCRIPTOR,
}

// SAFETY: `OwnedSecurityDescriptor` exclusively owns an immutable self-relative security
// descriptor buffer allocated via LocalAlloc and freed once on Drop; moving it across threads is safe.
unsafe impl Send for OwnedSecurityDescriptor {}

impl OwnedSecurityDescriptor {
    pub fn from_sddl(sddl: &str) -> Result<Self, Win32Error> {
        let wide = to_wide_str(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `wide` is null-terminated; `sd` receives an OS-allocated descriptor freed in Drop.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(|e| Win32Error::Api {
                api: "ConvertStringSecurityDescriptorToSecurityDescriptorW",
                message: e.to_string(),
            })?;
        }
        Ok(Self { raw: sd })
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.raw.0
    }
}

impl Drop for OwnedSecurityDescriptor {
    fn drop(&mut self) {
        if !self.raw.0.is_null() {
            // SAFETY: `self.raw` was allocated by a LocalAlloc-family security API and is freed once.
            unsafe {
                let _ = LocalFree(HLOCAL(self.raw.0));
            }
            self.raw = PSECURITY_DESCRIPTOR::default();
        }
    }
}

fn well_known_sid(kind: windows::Win32::Security::WELL_KNOWN_SID_TYPE) -> Result<Vec<u8>, String> {
    let mut size: u32 = 68;
    let mut buf = vec![0u8; size as usize];
    // SAFETY: `buf` has capacity `size`; `CreateWellKnownSid` writes at most `size` bytes.
    let res = unsafe {
        CreateWellKnownSid(
            kind,
            PSID::default(),
            PSID(buf.as_mut_ptr().cast()),
            &mut size,
        )
    };
    res.map_err(|e| format!("CreateWellKnownSid({kind:?}) failed: {e}"))?;
    buf.truncate(size as usize);
    Ok(buf)
}

fn is_privileged_sid(sid: PSID, system_sid: &[u8], admins_sid: &[u8]) -> bool {
    if sid.0.is_null() {
        return false;
    }
    // SAFETY: `sid` comes from a valid OS security descriptor/ACE and the well-known SID buffers are valid.
    unsafe {
        EqualSid(sid, PSID(system_sid.as_ptr() as *mut c_void)).is_ok()
            || EqualSid(sid, PSID(admins_sid.as_ptr() as *mut c_void)).is_ok()
    }
}

/// Verify that `path` has:
/// 1. No reparse point / symlink attribute (prevents junction redirection),
/// 2. Owner equal to `SYSTEM` or `Administrators`,
/// 3. `SE_DACL_PROTECTED` set (inheritance disabled, per AGENTS.md §4.C),
/// 4. Explicit non-null DACL with NO `ACCESS_ALLOWED` ACE granting write/delete/ACL-change
///    rights to any SID other than `SYSTEM` or `Administrators`.
pub fn verify_protected_path(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "path '{}' is a symlink/reparse point",
            path.display()
        ));
    }

    let system_sid = well_known_sid(WinLocalSystemSid)?;
    let admins_sid = well_known_sid(WinBuiltinAdministratorsSid)?;

    let wide = to_wide_null(path.as_os_str());
    let mut owner_sid = PSID::default();
    let mut dacl_ptr: *mut ACL = ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();

    // SAFETY: `wide` is null-terminated; out pointers are valid; returned `sd` is wrapped in `OwnedSecurityDescriptor`.
    let win32_err = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner_sid),
            None,
            Some(&mut dacl_ptr),
            None,
            &mut sd,
        )
    };
    if win32_err.0 != 0 {
        return Err(format!(
            "GetNamedSecurityInfoW('{}') failed with Win32 error {}",
            path.display(),
            win32_err.0
        ));
    }
    let _owned_sd = OwnedSecurityDescriptor { raw: sd };

    if !is_privileged_sid(owner_sid, &system_sid, &admins_sid) {
        return Err(format!(
            "owner of '{}' is not SYSTEM or Administrators",
            path.display()
        ));
    }

    let mut control: u16 = 0;
    let mut revision: u32 = 0;
    // SAFETY: `sd` is valid for the lifetime of `_owned_sd`.
    unsafe {
        GetSecurityDescriptorControl(sd, &mut control, &mut revision)
            .map_err(|e| format!("GetSecurityDescriptorControl failed: {e}"))?;
    }
    if (control & SE_DACL_PROTECTED.0) == 0 {
        return Err(format!(
            "DACL inheritance is NOT disabled (SE_DACL_PROTECTED missing) on '{}'",
            path.display()
        ));
    }

    if dacl_ptr.is_null() {
        return Err(format!(
            "NULL DACL (world-writable) on '{}'",
            path.display()
        ));
    }

    let mut acl_size = ACL_SIZE_INFORMATION::default();
    // SAFETY: `dacl_ptr` points into valid `_owned_sd` and `acl_size` matches `AclSizeInformation`.
    unsafe {
        GetAclInformation(
            dacl_ptr,
            (&mut acl_size as *mut ACL_SIZE_INFORMATION).cast(),
            std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
        .map_err(|e| format!("GetAclInformation failed: {e}"))?;
    }

    for idx in 0..acl_size.AceCount {
        let mut ace_ptr: *mut c_void = ptr::null_mut();
        // SAFETY: `idx < acl_size.AceCount` and `dacl_ptr` is valid.
        unsafe {
            GetAce(dacl_ptr, idx, &mut ace_ptr)
                .map_err(|e| format!("GetAce({idx}) failed: {e}"))?;
            let header = &*(ace_ptr as *const ACE_HEADER);
            if header.AceType == ACCESS_ALLOWED_ACE_TYPE {
                let allowed = &*(ace_ptr as *const ACCESS_ALLOWED_ACE);
                let ace_sid = PSID((&allowed.SidStart as *const u32 as *mut u32).cast());
                if !is_privileged_sid(ace_sid, &system_sid, &admins_sid)
                    && (allowed.Mask & DANGEROUS_WRITE_MASK) != 0
                {
                    return Err(format!(
                        "non-privileged SID has write/modify mask 0x{:08X} on '{}'",
                        allowed.Mask,
                        path.display()
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Verify `%ProgramData%\Millivolt` and any subpaths / executable paths per AGENTS.md §4.C.
pub fn verify_storage_paths(root: &Path, subpaths: &[&Path]) -> StorageHealth {
    let canonical_root = match std::fs::canonicalize(root) {
        Ok(p) => p,
        Err(e) => {
            return StorageHealth::Insecure {
                reason: format!(
                    "protected storage root '{}' missing or unreadable: {e}",
                    root.display()
                ),
            };
        }
    };

    if let Err(reason) = verify_protected_path(root) {
        return StorageHealth::Insecure { reason };
    }

    for sub in subpaths {
        if let Err(reason) = verify_protected_path(sub) {
            return StorageHealth::Insecure { reason };
        }
        match std::fs::canonicalize(sub) {
            Ok(canon) => {
                if !canon.starts_with(&canonical_root) {
                    return StorageHealth::Insecure {
                        reason: format!(
                            "path '{}' resolves outside protected root '{}'",
                            sub.display(),
                            root.display()
                        ),
                    };
                }
            }
            Err(e) => {
                return StorageHealth::Insecure {
                    reason: format!("cannot canonicalize '{}': {e}", sub.display()),
                };
            }
        }
    }

    StorageHealth::Healthy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_sddl_parses_cleanly() {
        let sd = OwnedSecurityDescriptor::from_sddl(PIPE_SDDL).expect("SDDL should parse");
        assert!(!sd.as_ptr().is_null());
    }

    #[test]
    fn rx_mask_is_not_flagged_as_dangerous_write() {
        // Standard Windows Users:(OI)(CI)(RX) access mask = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE.
        const USERS_RX_MASK: u32 = 0x0012_00A9;
        assert_eq!(USERS_RX_MASK & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(FILE_WRITE_DATA.0 & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(FILE_APPEND_DATA.0 & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(DELETE.0 & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(WRITE_DAC.0 & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(WRITE_OWNER.0 & DANGEROUS_WRITE_MASK, 0);
        assert_ne!(GENERIC_WRITE.0 & DANGEROUS_WRITE_MASK, 0);
    }

    #[test]
    fn user_temp_dir_is_rejected_as_insecure() {
        let temp = std::env::temp_dir();
        let res = verify_protected_path(&temp);
        assert!(
            res.is_err(),
            "user temp directory must fail protected storage ACL check"
        );
    }
}
