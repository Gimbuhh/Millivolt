//! Security descriptor, SDDL, and protected storage ACL inspection.

use std::ffi::c_void;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::ptr;
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT};

use millivolt_shared::StorageHealth;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Foundation::{GENERIC_ALL, GENERIC_WRITE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1,
    SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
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

/// Protected SDDL DACL for `\\.\pipe\Millivolt.Service`:
/// - Protected DACL (`P`, no inheritance)
/// - `SY` (SYSTEM): Generic All (`GA`)
/// - `BA` (Builtin Administrators): Generic All (`GA`)
/// - `IU` (INTERACTIVE, S-1-5-4): file read/write without FILE_CREATE_PIPE_INSTANCE
/// - Nothing for `Everyone`, `NETWORK`, or anonymous.
pub const PIPE_SDDL: &str = "D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)";

/// Protected storage DACL for directories under `%ProgramData%\Millivolt\`:
/// owner Administrators, inheritance disabled (`P`), SYSTEM + Administrators full control,
/// Users read & execute (`0x1200A9`), inherited by children (`OICI`). The installer
/// (`millivolt-hw-service setup storage`) and the service use this exact string, and
/// [`verify_protected_path`] accepts it.
pub const STORAGE_DIR_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

/// Same as [`STORAGE_DIR_SDDL`] for files (no inheritance flags).
pub const STORAGE_FILE_SDDL: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";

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

fn cached_privileged_sids() -> Result<(&'static [u8], &'static [u8]), String> {
    static SYSTEM_SID: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    static ADMINS_SID: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let sys = match SYSTEM_SID.get() {
        Some(v) => v.as_slice(),
        None => {
            let sid = well_known_sid(WinLocalSystemSid)?;
            SYSTEM_SID.get_or_init(|| sid).as_slice()
        }
    };
    let adm = match ADMINS_SID.get() {
        Some(v) => v.as_slice(),
        None => {
            let sid = well_known_sid(WinBuiltinAdministratorsSid)?;
            ADMINS_SID.get_or_init(|| sid).as_slice()
        }
    };
    Ok((sys, adm))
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
/// 3. `SE_DACL_PROTECTED` set (inheritance disabled),
/// 4. Explicit non-null DACL with NO `ACCESS_ALLOWED` ACE granting write/delete/ACL-change
///    rights to any SID other than `SYSTEM` or `Administrators`.
pub fn verify_protected_path(path: &Path) -> Result<(), String> {
    inspect_path(path, true)
}

fn inspect_path(path: &Path, require_protected: bool) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat '{}': {e}", path.display()))?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(format!(
            "path '{}' is a symlink/reparse point",
            path.display()
        ));
    }

    let (system_sid, admins_sid) = cached_privileged_sids()?;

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

    if !is_privileged_sid(owner_sid, system_sid, admins_sid) {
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
    if require_protected && (control & SE_DACL_PROTECTED.0) == 0 {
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
            let ace = ptr::NonNull::new(ace_ptr)
                .ok_or_else(|| format!("GetAce({idx}) returned a null entry"))?;
            // SAFETY: GetAce returns an entry in the live descriptor. Every entry
            // starts with an ACE_HEADER, but only allow entries have this layout.
            let header = ace.cast::<ACE_HEADER>().as_ref();
            if header.AceType != ACCESS_ALLOWED_ACE_TYPE {
                return Err(format!("unsupported ACE on '{}'", path.display()));
            }
            {
                if usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>() {
                    return Err(format!("GetAce({idx}) returned a truncated allow entry"));
                }
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>().as_ptr();
                // The variable-length SID extends past the fixed struct.
                let ace_sid = PSID((&raw mut (*allowed).SidStart).cast());
                let mask = (*allowed).Mask;
                if !is_privileged_sid(ace_sid, system_sid, admins_sid)
                    && (mask & DANGEROUS_WRITE_MASK) != 0
                {
                    return Err(format!(
                        "non-privileged SID has write/modify mask 0x{:08X} on '{}'",
                        mask,
                        path.display()
                    ));
                }
            }
        }
    }

    Ok(())
}

/// Verify `%ProgramData%\Millivolt` and any subpaths / executable paths (protected DACL, trusted owner).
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
        let Ok(relative) = sub.strip_prefix(root) else {
            return StorageHealth::Insecure {
                reason: "path outside storage".into(),
            };
        };
        let mut current = root.to_path_buf();
        for part in relative.components() {
            let std::path::Component::Normal(name) = part else {
                return StorageHealth::Insecure {
                    reason: "invalid storage path".into(),
                };
            };
            current.push(name);
            if let Err(reason) = verify_protected_path(&current) {
                return StorageHealth::Insecure { reason };
            }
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

/// Apply the protected storage owner + DACL ([`STORAGE_DIR_SDDL`] / [`STORAGE_FILE_SDDL`]) to
/// one existing path. Requires SYSTEM or an elevated administrator (it sets the owner).
pub fn apply_protected_dacl(path: &Path) -> Result<(), Win32Error> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(Win32Error::Api {
            api: "apply_protected_dacl",
            message: format!(
                "refusing to change ACL of reparse point '{}'",
                path.display()
            ),
        });
    }
    let sddl = if meta.is_dir() {
        STORAGE_DIR_SDDL
    } else {
        STORAGE_FILE_SDDL
    };
    let sd = OwnedSecurityDescriptor::from_sddl(sddl)?;
    let mut owner = PSID::default();
    let mut owner_defaulted = BOOL(0);
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut dacl_present = BOOL(0);
    let mut dacl_defaulted = BOOL(0);
    let wide = to_wide_null(path.as_os_str());
    // SAFETY: `sd` is a valid self-relative descriptor that outlives the owner/DACL pointers taken
    // from it; `wide` is NUL-terminated and outlives the call.
    unsafe {
        let psd = PSECURITY_DESCRIPTOR(sd.as_ptr());
        GetSecurityDescriptorOwner(psd, &mut owner, &mut owner_defaulted).map_err(|e| {
            Win32Error::Api {
                api: "GetSecurityDescriptorOwner",
                message: e.to_string(),
            }
        })?;
        GetSecurityDescriptorDacl(psd, &mut dacl_present, &mut dacl, &mut dacl_defaulted).map_err(
            |e| Win32Error::Api {
                api: "GetSecurityDescriptorDacl",
                message: e.to_string(),
            },
        )?;
        let err = SetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION,
            owner,
            PSID::default(),
            Some(dacl),
            None,
        );
        if err.0 != 0 {
            return Err(Win32Error::Api {
                api: "SetNamedSecurityInfoW",
                message: format!("'{}': Win32 error {}", path.display(), err.0),
            });
        }
    }
    Ok(())
}

/// Create `dir` (and missing parents below `root`) and give every directory created here the
/// protected storage DACL, so it passes [`verify_protected_path`]. `dir` must be inside `root`.
pub fn create_protected_dir_all(root: &Path, dir: &Path) -> Result<(), Win32Error> {
    check_directory(root)?;
    let rel = dir.strip_prefix(root).map_err(|_| Win32Error::Api {
        api: "create_protected_dir_all",
        message: format!("'{}' is not inside '{}'", dir.display(), root.display()),
    })?;
    let mut current = root.to_path_buf();
    for part in rel.components() {
        match part {
            std::path::Component::Normal(name) => current.push(name),
            _ => {
                return Err(Win32Error::Api {
                    api: "create_protected_dir_all",
                    message: format!("unexpected path component in '{}'", dir.display()),
                });
            }
        }
        if !current.try_exists()? {
            create_directory(&current)?;
        }
        check_directory(&current)?;
    }
    Ok(())
}

fn check_directory(path: &Path) -> Result<(), Win32Error> {
    verify_protected_path(path).map_err(|message| Win32Error::Api {
        api: "protected directory",
        message,
    })?;
    if !path.is_dir() {
        return Err(Win32Error::Api {
            api: "protected directory",
            message: path.display().to_string(),
        });
    }
    Ok(())
}

fn create_directory(path: &Path) -> Result<(), Win32Error> {
    let sd = OwnedSecurityDescriptor::from_sddl(STORAGE_DIR_SDDL)?;
    let attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.as_ptr(),
        bInheritHandle: BOOL(0),
    };
    let wide = to_wide_null(path.as_os_str());
    // SAFETY: the terminated path and descriptor stay alive throughout creation.
    unsafe { CreateDirectoryW(PCWSTR(wide.as_ptr()), Some(&attrs)) }.map_err(|e| Win32Error::Api {
        api: "CreateDirectoryW",
        message: e.to_string(),
    })
}

// Ordinary state files can inherit from a trusted directory. Inspect each entry
// before descending, and never promote an existing weak tree by rewriting its ACL.
fn trusted_contents(dir: &Path) -> Result<bool, std::io::Error> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if inspect_path(&path, false).is_err() || (path.is_dir() && !trusted_contents(&path)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Installer only. A competing creator must make setup fail, never supply the new root.
pub fn prepare_storage_root(root: &Path) -> Result<(), Win32Error> {
    match std::fs::symlink_metadata(root) {
        Ok(_) if check_directory(root).is_ok() && trusted_contents(root)? => return Ok(()),
        Ok(_) => {
            let mut aside = root.as_os_str().to_owned();
            aside.push(format!(
                ".untrusted.{}.{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::rename(root, aside)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    create_directory(root)?;
    check_directory(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_sddl_strings_parse() {
        for sddl in [STORAGE_DIR_SDDL, STORAGE_FILE_SDDL] {
            let sd = OwnedSecurityDescriptor::from_sddl(sddl).expect("SDDL should parse");
            assert!(!sd.as_ptr().is_null());
        }
    }

    #[test]
    fn pipe_sddl_parses_cleanly() {
        let rights = PIPE_SDDL
            .strip_suffix(";;;IU)")
            .unwrap()
            .rsplit_once(";;")
            .unwrap()
            .1;
        let mask = u32::from_str_radix(rights.strip_prefix("0x").unwrap(), 16).unwrap();
        assert_eq!(
            mask & (FILE_APPEND_DATA.0 | GENERIC_WRITE.0 | GENERIC_ALL.0),
            0
        );
        assert_ne!(mask & FILE_WRITE_DATA.0, 0);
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
