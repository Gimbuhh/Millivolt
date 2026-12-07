//! Safe Win32 wrappers for PDH CPU counters (Tier 2 fallback), system memory (`GlobalMemoryStatusEx`),
//! and read-only HKLM registry queries.

use millivolt_shared::MemStats;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PdhAddEnglishCounterW, PdhCloseQuery,
    PdhCollectQueryData, PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// Unprivileged PDH query sampling total CPU utilization (%) and effective performance (% of base).
pub struct PdhCpuSampler {
    query: isize,
    usage_counter: isize,
    perf_counter: Option<isize>,
    base_clock_mhz: Option<u32>,
    primed: bool,
}

/// Snapshot produced by [`PdhCpuSampler::sample`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PdhCpuSample {
    pub usage_pct: Option<f32>,
    pub clock_mhz: Option<u32>,
}

// SAFETY: PDH query handles are accessed exclusively through `&mut self` (or external Mutex).
unsafe impl Send for PdhCpuSampler {}

impl PdhCpuSampler {
    /// Open a PDH query with English locale-independent processor counters and collect the
    /// initial baseline sample.
    pub fn open() -> Result<Self, Win32Error> {
        let mut query = 0isize;
        // SAFETY: `PdhOpenQueryW` initializes `query` with no real-time log source.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
        if status != 0 {
            return Err(Win32Error::Api {
                api: "PdhOpenQueryW",
                message: format!("PDH status 0x{status:08x}"),
            });
        }

        let usage_path = to_wide_str(r"\Processor Information(_Total)\% Processor Time");
        let mut usage_counter = 0isize;
        // SAFETY: `query` is open and `usage_path` is null-terminated UTF-16.
        let status = unsafe {
            PdhAddEnglishCounterW(query, PCWSTR(usage_path.as_ptr()), 0, &mut usage_counter)
        };
        if status != 0 {
            // SAFETY: Close `query` on error path to prevent handle leaks.
            unsafe {
                let _ = PdhCloseQuery(query);
            }
            return Err(Win32Error::Api {
                api: "PdhAddEnglishCounterW(% Processor Time)",
                message: format!("PDH status 0x{status:08x}"),
            });
        }

        // `% Processor Performance` can report >100% under turbo boost; optional so PDH still works
        // even on stripped Windows images.
        let perf_path = to_wide_str(r"\Processor Information(_Total)\% Processor Performance");
        let mut perf_handle = 0isize;
        // SAFETY: `query` is open and `perf_path` is null-terminated UTF-16.
        let perf_status = unsafe {
            PdhAddEnglishCounterW(query, PCWSTR(perf_path.as_ptr()), 0, &mut perf_handle)
        };
        let perf_counter = (perf_status == 0).then_some(perf_handle);

        let base_clock_mhz =
            read_hklm_dword(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "~MHz");

        let mut sampler = Self {
            query,
            usage_counter,
            perf_counter,
            base_clock_mhz,
            primed: false,
        };
        // Collect initial baseline sample (rate counters need two collections to produce a delta).
        // SAFETY: `sampler.query` is a valid open PDH query.
        if unsafe { PdhCollectQueryData(sampler.query) } == 0 {
            sampler.primed = true;
        }
        Ok(sampler)
    }

    /// Collect the next PDH sample. Returns `None` for any counter that cannot be formatted yet
    /// (AGENTS.md H9).
    pub fn sample(&mut self) -> PdhCpuSample {
        // SAFETY: `self.query` is a valid open PDH query handle.
        let status = unsafe { PdhCollectQueryData(self.query) };
        if status != 0 {
            return PdhCpuSample::default();
        }
        if !self.primed {
            self.primed = true;
            return PdhCpuSample::default();
        }

        let usage_pct = read_counter_double(self.usage_counter)
            .filter(|v| v.is_finite())
            .map(|v| (v as f32).clamp(0.0, 100.0));

        let clock_mhz = self
            .perf_counter
            .and_then(read_counter_double)
            .filter(|v| v.is_finite() && *v > 0.0)
            .and_then(|perf_pct| {
                self.base_clock_mhz
                    .map(|base| ((base as f64) * (perf_pct / 100.0)).round() as u32)
            });

        PdhCpuSample {
            usage_pct,
            clock_mhz,
        }
    }
}

impl Drop for PdhCpuSampler {
    fn drop(&mut self) {
        // SAFETY: `self.query` was opened by `PdhOpenQueryW` and is closed once on drop.
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

fn read_counter_double(counter: isize) -> Option<f64> {
    let mut val = PDH_FMT_COUNTERVALUE::default();
    // SAFETY: `counter` belongs to our live PDH query and `val` is a valid out-pointer.
    let status = unsafe { PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &mut val) };
    if status == 0 && val.CStatus == 0 {
        // SAFETY: `PDH_FMT_DOUBLE` populates `Anonymous.doubleValue`.
        Some(unsafe { val.Anonymous.doubleValue })
    } else {
        None
    }
}

/// Read system physical memory used / total in MiB via `GlobalMemoryStatusEx`.
pub fn read_system_memory() -> Result<MemStats, Win32Error> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status.dwLength` is set to `sizeof(MEMORYSTATUSEX)`.
    unsafe {
        GlobalMemoryStatusEx(&mut status).map_err(|e| Win32Error::Api {
            api: "GlobalMemoryStatusEx",
            message: e.to_string(),
        })?;
    }
    let total_mb = status.ullTotalPhys / (1024 * 1024);
    let avail_mb = status.ullAvailPhys / (1024 * 1024);
    let used_mb = total_mb.saturating_sub(avail_mb);
    Ok(MemStats {
        ram_used_mb: used_mb,
        ram_total_mb: total_mb,
    })
}

/// Read a `REG_SZ` or `REG_EXPAND_SZ` string value from `HKLM\<subkey>\<value_name>`.
pub fn read_hklm_string(subkey: &str, value_name: &str) -> Option<String> {
    let subkey_w = to_wide_str(subkey);
    let value_w = to_wide_str(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: `subkey_w` is null-terminated UTF-16; opens read-only handle to HKLM subkey.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }

    let mut reg_type = REG_VALUE_TYPE::default();
    let mut byte_len = 0u32;
    // SAFETY: First call queries required buffer size in bytes.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut byte_len),
        )
    };
    if rc != ERROR_SUCCESS || byte_len == 0 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
        // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        return None;
    }

    let mut buf = vec![0u8; byte_len as usize];
    // SAFETY: `buf` has size `byte_len` bytes as queried above.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr()),
            Some(&mut byte_len),
        )
    };
    // SAFETY: `hkey` was opened by `RegOpenKeyExW` and is closed exactly once.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if rc != ERROR_SUCCESS {
        return None;
    }

    let u16_slice: Vec<u16> = buf[..byte_len as usize]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let end = u16_slice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(u16_slice.len());
    Some(String::from_utf16_lossy(&u16_slice[..end]))
}

/// Read a `REG_DWORD` value from `HKLM\<subkey>\<value_name>`.
pub fn read_hklm_dword(subkey: &str, value_name: &str) -> Option<u32> {
    let subkey_w = to_wide_str(subkey);
    let value_w = to_wide_str(value_name);
    let mut hkey = HKEY::default();

    // SAFETY: `subkey_w` is null-terminated UTF-16; opens read-only handle to HKLM subkey.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }

    let mut reg_type = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut byte_len = std::mem::size_of::<u32>() as u32;
    // SAFETY: `val` is a 4-byte aligned `u32` buffer matching `byte_len`.
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut byte_len),
        )
    };
    // SAFETY: `hkey` was opened by `RegOpenKeyExW` and is closed once.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if rc == ERROR_SUCCESS && reg_type == REG_DWORD && byte_len == 4 {
        Some(val)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_system_memory_successfully() {
        let mem = read_system_memory().expect("GlobalMemoryStatusEx must succeed on Windows");
        assert!(mem.ram_total_mb > 0);
        assert!(mem.ram_used_mb <= mem.ram_total_mb);
    }

    #[test]
    fn pdh_sampler_opens_and_collects_without_panicking() {
        let mut sampler = PdhCpuSampler::open().expect("PdhCpuSampler::open must succeed");
        std::thread::sleep(std::time::Duration::from_millis(50));
        let sample = sampler.sample();
        if let Some(usage) = sample.usage_pct {
            assert!((0.0..=100.0).contains(&usage));
        }
    }
}
