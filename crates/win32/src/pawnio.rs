//! Safe Win32 wrapper for the official signed PawnIO kernel driver (`\\?\GLOBALROOT\Device\PawnIO`),
//! PCI config-space synchronization (`Global\Access_PCI`), and x86_64 CPUID identification.
//!
//! Only the signed PawnIO driver, and only vetted modules:
//! - Only communicates with the official signed PawnIO driver.
//! - Callers (`hw-service`) MUST verify protected-storage DACLs and pinned SHA-256 of any `.bin`
//!   module before calling [`PawnIoDevice::load_module`].

use std::ffi::c_void;

use windows::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// PawnIO kernel device path (verified from PawnIO SDK / `PawnIo.cs`).
pub const PAWNIO_DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";

/// Shared cross-tool PCI config-space mutex (documented in `AMDFamily17.p`, used by HWiNFO64/LHM).
pub const ACCESS_PCI_MUTEX_NAME: &str = r"Global\Access_PCI";

const PAWNIO_DEVICE_TYPE: u32 = 41394u32 << 16;
const IOCTL_PIO_LOAD_BINARY: u32 = PAWNIO_DEVICE_TYPE | (0x821u32 << 2);
const IOCTL_PIO_EXECUTE_FN: u32 = PAWNIO_DEVICE_TYPE | (0x841u32 << 2);
const FN_NAME_LENGTH: usize = 32;

/// Open handle to a PawnIO device instance with a single loaded signed module.
pub struct PawnIoDevice {
    handle: HANDLE,
}

// SAFETY: A Win32 device handle is an OS kernel object reference safe to move between threads;
// callers synchronize concurrent IOCTLs externally (e.g. via `Mutex<PawnIoDevice>`).
unsafe impl Send for PawnIoDevice {}

impl PawnIoDevice {
    /// Open `\\?\GLOBALROOT\Device\PawnIO`.
    pub fn open() -> Result<Self, Win32Error> {
        let wide = to_wide_str(PAWNIO_DEVICE_PATH);
        // SAFETY: `wide` is null-terminated UTF-16; standard `CreateFileW` open of an existing
        // kernel device with no overlapped I/O.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
            .map_err(|e| Win32Error::Api {
                api: "CreateFileW(PawnIO)",
                message: e.to_string(),
            })?
        };
        Ok(Self { handle })
    }

    /// Load a signed PawnIO module binary (`.bin`) into this handle.
    /// The PawnIO driver itself rejects unsigned or tampered modules.
    pub fn load_module(&mut self, module_bytes: &[u8]) -> Result<(), Win32Error> {
        let len = u32::try_from(module_bytes.len()).map_err(|_| Win32Error::Api {
            api: "DeviceIoControl(IOCTL_PIO_LOAD_BINARY)",
            message: "module size exceeds u32::MAX".into(),
        })?;
        let mut bytes_returned = 0u32;
        // SAFETY: `self.handle` is a valid PawnIO handle; `module_bytes` is a valid read-only slice
        // of `len` bytes; output buffer is null/0 as required by `IOCTL_PIO_LOAD_BINARY`.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_LOAD_BINARY,
                Some(module_bytes.as_ptr().cast::<c_void>()),
                len,
                None,
                0,
                Some(&mut bytes_returned),
                None,
            )
            .map_err(|e| Win32Error::Api {
                api: "DeviceIoControl(IOCTL_PIO_LOAD_BINARY)",
                message: e.to_string(),
            })?;
        }
        Ok(())
    }

    /// Execute a named IOCTL entry point exported by the loaded PawnIO module.
    pub fn execute(
        &self,
        fn_name: &str,
        input: &[i64],
        out_len: usize,
    ) -> Result<Vec<i64>, Win32Error> {
        if !fn_name.is_ascii() || fn_name.len() >= FN_NAME_LENGTH {
            return Err(Win32Error::Api {
                api: "PawnIoDevice::execute",
                message: format!("invalid function name '{fn_name}'"),
            });
        }

        let in_bytes_len = FN_NAME_LENGTH + std::mem::size_of_val(input);
        let mut stack_in = [0u8; FN_NAME_LENGTH + 8 * 8];
        let mut heap_in;
        let in_buf: &mut [u8] = if in_bytes_len <= stack_in.len() {
            &mut stack_in[..in_bytes_len]
        } else {
            heap_in = vec![0u8; in_bytes_len];
            &mut heap_in
        };
        in_buf[..fn_name.len()].copy_from_slice(fn_name.as_bytes());
        for (i, &val) in input.iter().enumerate() {
            let start = FN_NAME_LENGTH + i * 8;
            in_buf[start..start + 8].copy_from_slice(&val.to_le_bytes());
        }

        let out_bytes_len = out_len * std::mem::size_of::<i64>();
        let mut stack_out = [0u8; 8 * 8];
        let mut heap_out;
        let out_buf: &mut [u8] = if out_bytes_len <= stack_out.len() {
            &mut stack_out[..out_bytes_len]
        } else {
            heap_out = vec![0u8; out_bytes_len];
            &mut heap_out
        };
        let mut bytes_returned = 0u32;

        // SAFETY: `self.handle` is a valid PawnIO handle; `in_buf` and `out_buf` remain live for
        // the synchronous `DeviceIoControl` call with exact byte lengths.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_PIO_EXECUTE_FN,
                Some(in_buf.as_ptr().cast::<c_void>()),
                in_buf.len() as u32,
                if out_buf.is_empty() {
                    None
                } else {
                    Some(out_buf.as_mut_ptr().cast::<c_void>())
                },
                out_buf.len() as u32,
                Some(&mut bytes_returned),
                None,
            )
            .map_err(|e| Win32Error::Api {
                api: "DeviceIoControl(IOCTL_PIO_EXECUTE_FN)",
                message: format!("{fn_name}: {e}"),
            })?;
        }

        let count = (bytes_returned as usize).min(out_buf.len()) / std::mem::size_of::<i64>();
        let mut result = Vec::with_capacity(count);
        for &chunk in out_buf[..count * 8].as_chunks::<8>().0 {
            result.push(i64::from_le_bytes(chunk));
        }
        Ok(result)
    }
}

impl Drop for PawnIoDevice {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was opened by `CreateFileW` and is closed exactly once on drop.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Named Win32 mutex guarding shared PCI config-space index/data accesses (`Global\Access_PCI`).
pub struct PciBusMutex {
    handle: HANDLE,
}

// SAFETY: Mutex handle is owned exclusively and synchronized via acquire/drop.
unsafe impl Send for PciBusMutex {}

/// RAII lock guard for [`PciBusMutex`].
pub struct PciBusGuard<'a> {
    mutex: &'a PciBusMutex,
}

impl PciBusMutex {
    /// Open or create `Global\Access_PCI`.
    pub fn open_or_create() -> Result<Self, Win32Error> {
        let wide = to_wide_str(ACCESS_PCI_MUTEX_NAME);
        // SAFETY: `wide` is null-terminated UTF-16; creates or opens the named mutex unowned.
        let handle = unsafe {
            CreateMutexW(None, false, PCWSTR(wide.as_ptr())).map_err(|e| Win32Error::Api {
                api: "CreateMutexW(Global\\Access_PCI)",
                message: e.to_string(),
            })?
        };
        Ok(Self { handle })
    }

    /// Acquire the mutex with a bounded timeout (e.g. 10 ms) to avoid deadlocking if another tool
    /// stalls. Treats `WAIT_ABANDONED` as acquired per Win32 semantics.
    pub fn lock(&self, timeout_ms: u32) -> Result<PciBusGuard<'_>, Win32Error> {
        // SAFETY: `self.handle` is a valid mutex handle.
        let wait = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Ok(PciBusGuard { mutex: self })
        } else {
            Err(Win32Error::Api {
                api: "WaitForSingleObject(Global\\Access_PCI)",
                message: format!("wait returned 0x{:08x}", wait.0),
            })
        }
    }
}

impl Drop for PciBusGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: This guard was only constructed after `WaitForSingleObject` granted ownership.
        unsafe {
            let _ = ReleaseMutex(self.mutex.handle);
        }
    }
}

impl Drop for PciBusMutex {
    fn drop(&mut self) {
        // SAFETY: `self.handle` was created by `CreateMutexW` and is closed once on drop.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// CPU vendor identified from `CPUID` leaf 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuVendor {
    Amd,
    Intel,
    Other,
}

/// Basic x86_64 CPU identification read directly from `CPUID`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CpuIdentity {
    pub vendor: CpuVendor,
    pub family: u32,
    pub model: u32,
    pub stepping: u32,
    pub brand: String,
}

/// Query CPU vendor, family, model, stepping, and brand string via x86_64 `CPUID`.
pub fn cpu_identity() -> CpuIdentity {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;

        let leaf0 = __cpuid(0);
        let mut vendor_bytes = [0u8; 12];
        vendor_bytes[0..4].copy_from_slice(&leaf0.ebx.to_le_bytes());
        vendor_bytes[4..8].copy_from_slice(&leaf0.edx.to_le_bytes());
        vendor_bytes[8..12].copy_from_slice(&leaf0.ecx.to_le_bytes());
        let vendor = match &vendor_bytes {
            b"AuthenticAMD" => CpuVendor::Amd,
            b"GenuineIntel" => CpuVendor::Intel,
            _ => CpuVendor::Other,
        };

        let leaf1 = __cpuid(1);
        let stepping = leaf1.eax & 0xF;
        let base_model = (leaf1.eax >> 4) & 0xF;
        let base_family = (leaf1.eax >> 8) & 0xF;
        let ext_model = (leaf1.eax >> 16) & 0xF;
        let ext_family = (leaf1.eax >> 20) & 0xFF;

        let family = if base_family == 0xF {
            base_family + ext_family
        } else {
            base_family
        };
        let model = if base_family == 0x6 || base_family == 0xF {
            (ext_model << 4) | base_model
        } else {
            base_model
        };

        let ext_max = __cpuid(0x8000_0000).eax;
        let brand = if ext_max >= 0x8000_0004 {
            let mut raw = [0u8; 48];
            for (idx, leaf) in [0x8000_0002u32, 0x8000_0003, 0x8000_0004]
                .into_iter()
                .enumerate()
            {
                let res = __cpuid(leaf);
                let off = idx * 16;
                raw[off..off + 4].copy_from_slice(&res.eax.to_le_bytes());
                raw[off + 4..off + 8].copy_from_slice(&res.ebx.to_le_bytes());
                raw[off + 8..off + 12].copy_from_slice(&res.ecx.to_le_bytes());
                raw[off + 12..off + 16].copy_from_slice(&res.edx.to_le_bytes());
            }
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            String::from_utf8_lossy(&raw[..end]).trim().to_string()
        } else {
            "Unknown x86_64 CPU".into()
        };

        CpuIdentity {
            vendor,
            family,
            model,
            stepping,
            brand,
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        CpuIdentity {
            vendor: CpuVendor::Other,
            family: 0,
            model: 0,
            stepping: 0,
            brand: "Unknown CPU".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_codes_match_pawnio_driver_spec() {
        assert_eq!(IOCTL_PIO_LOAD_BINARY, 0xA1B2_2084);
        assert_eq!(IOCTL_PIO_EXECUTE_FN, 0xA1B2_2104);
    }

    #[test]
    fn cpuid_returns_non_empty_brand() {
        let id = cpu_identity();
        assert!(!id.brand.is_empty());
        assert!(id.family > 0);
    }
}
