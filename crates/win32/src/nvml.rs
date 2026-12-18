//! Safe dynamic wrapper over `nvml.dll` (NVIDIA Management Library).
//!
//! Loads `nvml.dll` exclusively from `System32` (`LOAD_LIBRARY_SEARCH_SYSTEM32`) to avoid DLL
//! search-order hijacking. Every numeric sensor returns `Option<_>` and maps any non-`NVML_SUCCESS`
//! return code or missing symbol to `None`.

use std::ffi::{CStr, c_char, c_uint, c_ulonglong, c_void};

use millivolt_shared::GpuStats;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

use crate::{Win32Error, to_wide_str};

const NVML_SUCCESS: c_uint = 0;
const NVML_TEMPERATURE_GPU: c_uint = 0;
const NVML_CLOCK_GRAPHICS: c_uint = 0;
const NVML_DEVICE_NAME_BUFFER_SIZE: usize = 96;

type NvmlDevice = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmlUtilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NvmlMemory {
    total: c_ulonglong,
    free: c_ulonglong,
    used: c_ulonglong,
}

/// Versioned struct for `nvmlDeviceGetFanSpeedRPM` (`nvmlFanSpeedInfo_v1_t`).
#[repr(C)]
#[derive(Clone, Copy)]
struct NvmlFanSpeedInfoV1 {
    version: c_uint,
    fan: c_uint,
    speed: c_uint,
}

impl NvmlFanSpeedInfoV1 {
    /// `NVML_STRUCT_VERSION(FanSpeedInfo, 1) = sizeof(nvmlFanSpeedInfo_v1_t) | (1 << 24)`.
    const VERSION_V1: c_uint = (std::mem::size_of::<Self>() as c_uint) | (1u32 << 24);

    fn new(fan: u32) -> Self {
        Self {
            version: Self::VERSION_V1,
            fan,
            speed: 0,
        }
    }
}

type FnNvmlInitV2 = unsafe extern "C" fn() -> c_uint;
type FnNvmlShutdown = unsafe extern "C" fn() -> c_uint;
type FnDeviceGetCountV2 = unsafe extern "C" fn(*mut c_uint) -> c_uint;
type FnDeviceGetHandleByIndexV2 = unsafe extern "C" fn(c_uint, *mut NvmlDevice) -> c_uint;
type FnDeviceGetName = unsafe extern "C" fn(NvmlDevice, *mut c_char, c_uint) -> c_uint;
type FnDriverVersion = unsafe extern "C" fn(*mut c_char, c_uint) -> c_uint;
type FnDeviceGetTemperature = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> c_uint;
type FnDeviceGetUtilizationRates = unsafe extern "C" fn(NvmlDevice, *mut NvmlUtilization) -> c_uint;
type FnDeviceGetClockInfo = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> c_uint;
type FnDeviceGetPowerUsage = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> c_uint;
type FnDeviceGetFanSpeed = unsafe extern "C" fn(NvmlDevice, *mut c_uint) -> c_uint;
type FnDeviceGetFanSpeedV2 = unsafe extern "C" fn(NvmlDevice, c_uint, *mut c_uint) -> c_uint;
type FnDeviceGetFanSpeedRpm = unsafe extern "C" fn(NvmlDevice, *mut NvmlFanSpeedInfoV1) -> c_uint;
type FnDeviceGetMemoryInfo = unsafe extern "C" fn(NvmlDevice, *mut NvmlMemory) -> c_uint;

struct NvmlSymbols {
    shutdown: FnNvmlShutdown,
    device_get_count_v2: FnDeviceGetCountV2,
    device_get_handle_by_index_v2: FnDeviceGetHandleByIndexV2,
    device_get_name: Option<FnDeviceGetName>,
    device_uuid: Option<FnDeviceGetName>,
    driver_version: Option<FnDriverVersion>,
    device_get_temperature: Option<FnDeviceGetTemperature>,
    device_get_utilization_rates: Option<FnDeviceGetUtilizationRates>,
    device_get_clock_info: Option<FnDeviceGetClockInfo>,
    device_get_power_usage: Option<FnDeviceGetPowerUsage>,
    device_get_fan_speed: Option<FnDeviceGetFanSpeed>,
    device_get_fan_speed_v2: Option<FnDeviceGetFanSpeedV2>,
    device_get_fan_speed_rpm: Option<FnDeviceGetFanSpeedRpm>,
    device_get_memory_info: Option<FnDeviceGetMemoryInfo>,
}

/// Live NVML session backed by `System32\nvml.dll`.
pub struct NvmlSession {
    module: HMODULE,
    syms: NvmlSymbols,
}

// SAFETY: NVML APIs are documented by NVIDIA as thread-safe after `nvmlInit_v2`, and the loaded
// module handle + resolved function pointers remain valid until `Drop`.
unsafe impl Send for NvmlSession {}
// SAFETY: All NVML queries take `&self` without mutating Rust-side state and NVML is thread-safe.
unsafe impl Sync for NvmlSession {}

/// Raw NVML probe result for a single GPU index, useful for diagnostics & hardware verification.
#[derive(Clone, Debug)]
pub struct NvmlFanRpmProbe {
    pub symbol_present: bool,
    pub return_code: Option<u32>,
    pub rpm: Option<u32>,
}

impl NvmlSession {
    /// Load `nvml.dll` from `System32` and initialize NVML.
    pub fn open() -> Result<Self, Win32Error> {
        let wide = to_wide_str("nvml.dll");
        // SAFETY: `wide` is null-terminated UTF-16; `LOAD_LIBRARY_SEARCH_SYSTEM32` restricts
        // resolution strictly to System32.
        let module = unsafe {
            LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(
                |e| Win32Error::Api {
                    api: "LoadLibraryExW(nvml.dll)",
                    message: e.to_string(),
                },
            )?
        };

        let init: FnNvmlInitV2 = match resolve_required(module, c"nvmlInit_v2") {
            Ok(f) => f,
            Err(e) => {
                // SAFETY: `module` was returned by `LoadLibraryExW` and has not been freed yet.
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return Err(e);
            }
        };

        let syms = match resolve_all(module) {
            Ok(s) => s,
            Err(e) => {
                // SAFETY: `module` was returned by `LoadLibraryExW` and has not been freed yet.
                unsafe {
                    let _ = FreeLibrary(module);
                }
                return Err(e);
            }
        };

        // SAFETY: `init` was resolved from `nvml.dll` with exact C ABI signature `() -> nvmlReturn_t`.
        let rc = unsafe { init() };
        if rc != NVML_SUCCESS {
            // SAFETY: `module` is valid and `nvmlInit_v2` did not succeed.
            unsafe {
                let _ = FreeLibrary(module);
            }
            return Err(Win32Error::Api {
                api: "nvmlInit_v2",
                message: format!("NVML returned error code {rc}"),
            });
        }

        Ok(Self { module, syms })
    }

    /// Number of NVIDIA GPUs reported by NVML.
    pub fn device_count(&self) -> Result<u32, Win32Error> {
        let mut count: c_uint = 0;
        // SAFETY: `device_get_count_v2` is a valid NVML symbol and `count` is a valid out-pointer.
        let rc = unsafe { (self.syms.device_get_count_v2)(&mut count) };
        if rc != NVML_SUCCESS {
            return Err(Win32Error::Api {
                api: "nvmlDeviceGetCount_v2",
                message: format!("NVML returned error code {rc}"),
            });
        }
        Ok(count)
    }

    fn device_handle(&self, gpu_index: u32) -> Result<NvmlDevice, Win32Error> {
        let mut handle: NvmlDevice = std::ptr::null_mut();
        // SAFETY: `device_get_handle_by_index_v2` is a valid NVML symbol and `handle` is valid.
        let rc = unsafe { (self.syms.device_get_handle_by_index_v2)(gpu_index, &mut handle) };
        if rc != NVML_SUCCESS || handle.is_null() {
            return Err(Win32Error::Api {
                api: "nvmlDeviceGetHandleByIndex_v2",
                message: format!("index {gpu_index}: NVML returned error code {rc}"),
            });
        }
        Ok(handle)
    }

    /// Local comparison identity. The desktop hashes the UUID before persistence.
    pub fn benchmark_identity(&self, gpu_index: u32) -> Option<(String, String)> {
        let device = self.device_handle(gpu_index).ok()?;
        let (uuid, driver) = (self.syms.device_uuid?, self.syms.driver_version?);
        let mut id = [0u8; 80];
        let mut version = [0u8; 80];
        // SAFETY: the live session owns the handle and both NVML entry points.
        // Each writable buffer has the header-defined size including the terminator.
        unsafe {
            if uuid(device, id.as_mut_ptr().cast(), id.len() as c_uint) != NVML_SUCCESS
                || driver(version.as_mut_ptr().cast(), version.len() as c_uint) != NVML_SUCCESS
            {
                return None;
            }
        }
        let text = |buf: &[u8]| {
            let s = CStr::from_bytes_until_nul(buf).ok()?.to_str().ok()?.trim();
            (!s.is_empty()).then(|| s.to_owned())
        };
        Some((text(&id)?, text(&version)?))
    }

    /// Explicitly probe `nvmlDeviceGetFanSpeedRPM` for hardware verification.
    pub fn probe_fan_rpm(&self, gpu_index: u32) -> Result<NvmlFanRpmProbe, Win32Error> {
        let handle = self.device_handle(gpu_index)?;
        let Some(f) = self.syms.device_get_fan_speed_rpm else {
            return Ok(NvmlFanRpmProbe {
                symbol_present: false,
                return_code: None,
                rpm: None,
            });
        };
        let mut info = NvmlFanSpeedInfoV1::new(0);
        // SAFETY: `f` is `nvmlDeviceGetFanSpeedRPM`, `handle` is valid, and `info.version` is set
        // to `NVML_STRUCT_VERSION(FanSpeedInfo, 1)`.
        let rc = unsafe { f(handle, &mut info) };
        Ok(NvmlFanRpmProbe {
            symbol_present: true,
            return_code: Some(rc),
            rpm: if rc == NVML_SUCCESS {
                Some(info.speed)
            } else {
                None
            },
        })
    }

    /// Sample all supported NVML GPU sensors for `gpu_index`.
    /// Any unsupported/failing sensor returns `None` (never faked as `0`).
    pub fn read_gpu_stats(&self, gpu_index: u32) -> Result<GpuStats, Win32Error> {
        let handle = self.device_handle(gpu_index)?;

        let name = self
            .syms
            .device_get_name
            .and_then(|f| {
                let mut buf = [0u8; NVML_DEVICE_NAME_BUFFER_SIZE];
                // SAFETY: `buf` is a writable byte buffer of length `NVML_DEVICE_NAME_BUFFER_SIZE`.
                let rc = unsafe {
                    f(
                        handle,
                        buf.as_mut_ptr().cast::<c_char>(),
                        buf.len() as c_uint,
                    )
                };
                if rc == NVML_SUCCESS {
                    buf[NVML_DEVICE_NAME_BUFFER_SIZE - 1] = 0;
                    // SAFETY: We guaranteed a null terminator in `buf`.
                    let cstr = unsafe { CStr::from_ptr(buf.as_ptr().cast::<c_char>()) };
                    let s = cstr.to_string_lossy().trim().to_string();
                    if !s.is_empty() { Some(s) } else { None }
                } else {
                    None
                }
            })
            .unwrap_or_else(|| format!("NVIDIA GPU #{gpu_index}"));

        let temp_c = self.syms.device_get_temperature.and_then(|f| {
            let mut t: c_uint = 0;
            // SAFETY: `f` is `nvmlDeviceGetTemperature` and `t` is a valid out-pointer.
            let rc = unsafe { f(handle, NVML_TEMPERATURE_GPU, &mut t) };
            (rc == NVML_SUCCESS).then_some(t as f32)
        });

        let usage_pct = self.syms.device_get_utilization_rates.and_then(|f| {
            let mut util = NvmlUtilization::default();
            // SAFETY: `f` is `nvmlDeviceGetUtilizationRates` and `util` is a valid out-pointer.
            let rc = unsafe { f(handle, &mut util) };
            (rc == NVML_SUCCESS).then_some(util.gpu as f32)
        });

        let clock_mhz = self.syms.device_get_clock_info.and_then(|f| {
            let mut clk: c_uint = 0;
            // SAFETY: `f` is `nvmlDeviceGetClockInfo` and `clk` is a valid out-pointer.
            let rc = unsafe { f(handle, NVML_CLOCK_GRAPHICS, &mut clk) };
            (rc == NVML_SUCCESS).then_some(clk)
        });

        let power_w = self.syms.device_get_power_usage.and_then(|f| {
            let mut mw: c_uint = 0;
            // SAFETY: `f` is `nvmlDeviceGetPowerUsage` and `mw` is a valid out-pointer.
            let rc = unsafe { f(handle, &mut mw) };
            (rc == NVML_SUCCESS).then_some(mw as f32 / 1000.0)
        });

        let fan_pct = self
            .syms
            .device_get_fan_speed_v2
            .and_then(|f| {
                let mut pct: c_uint = 0;
                // SAFETY: `f` is `nvmlDeviceGetFanSpeed_v2` and `pct` is a valid out-pointer.
                let rc = unsafe { f(handle, 0, &mut pct) };
                (rc == NVML_SUCCESS).then_some(pct)
            })
            .or_else(|| {
                self.syms.device_get_fan_speed.and_then(|f| {
                    let mut pct: c_uint = 0;
                    // SAFETY: `f` is `nvmlDeviceGetFanSpeed` and `pct` is a valid out-pointer.
                    let rc = unsafe { f(handle, &mut pct) };
                    (rc == NVML_SUCCESS).then_some(pct)
                })
            });

        let fan_rpm = self.syms.device_get_fan_speed_rpm.and_then(|f| {
            let mut info = NvmlFanSpeedInfoV1::new(0);
            // SAFETY: `f` is `nvmlDeviceGetFanSpeedRPM` and `info.version` is initialized to V1.
            let rc = unsafe { f(handle, &mut info) };
            (rc == NVML_SUCCESS).then_some(info.speed)
        });

        let (vram_used_mb, vram_total_mb) = self
            .syms
            .device_get_memory_info
            .and_then(|f| {
                let mut mem = NvmlMemory::default();
                // SAFETY: `f` is `nvmlDeviceGetMemoryInfo` and `mem` is a valid out-pointer.
                let rc = unsafe { f(handle, &mut mem) };
                if rc == NVML_SUCCESS {
                    let used = u32::try_from(mem.used / (1024 * 1024)).ok();
                    let total = u32::try_from(mem.total / (1024 * 1024)).ok();
                    Some((used, total))
                } else {
                    None
                }
            })
            .unwrap_or((None, None));

        Ok(GpuStats {
            name,
            temp_c,
            usage_pct,
            clock_mhz,
            // Verified: NVML exposes no GPU effective-clock API; never fake with `clock_mhz`.
            effective_clock_mhz: None,
            power_w,
            fan_rpm,
            fan_pct,
            vram_used_mb,
            vram_total_mb,
        })
    }
}

impl Drop for NvmlSession {
    fn drop(&mut self) {
        // SAFETY: `nvmlInit_v2` succeeded during `open`, and we call `nvmlShutdown` once before
        // unloading `nvml.dll`.
        unsafe {
            let _ = (self.syms.shutdown)();
            let _ = FreeLibrary(self.module);
        }
    }
}

fn resolve_optional<T: Copy>(module: HMODULE, name: &CStr) -> Option<T> {
    // SAFETY: `module` is a live `HMODULE` and `name` is null-terminated ASCII.
    let proc = unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast::<u8>())) }?;
    // SAFETY: Caller supplies the exact C function pointer type `T` matching the NVML ABI.
    Some(unsafe { std::mem::transmute_copy(&proc) })
}

fn resolve_required<T: Copy>(module: HMODULE, name: &CStr) -> Result<T, Win32Error> {
    resolve_optional(module, name).ok_or_else(|| Win32Error::Api {
        api: "GetProcAddress(nvml.dll)",
        message: format!("missing required symbol {}", name.to_string_lossy()),
    })
}

fn resolve_all(module: HMODULE) -> Result<NvmlSymbols, Win32Error> {
    Ok(NvmlSymbols {
        shutdown: resolve_required(module, c"nvmlShutdown")?,
        device_get_count_v2: resolve_required(module, c"nvmlDeviceGetCount_v2")?,
        device_get_handle_by_index_v2: resolve_required(module, c"nvmlDeviceGetHandleByIndex_v2")?,
        device_get_name: resolve_optional(module, c"nvmlDeviceGetName"),
        device_uuid: resolve_optional(module, c"nvmlDeviceGetUUID"),
        driver_version: resolve_optional(module, c"nvmlSystemGetDriverVersion"),
        device_get_temperature: resolve_optional(module, c"nvmlDeviceGetTemperature"),
        device_get_utilization_rates: resolve_optional(module, c"nvmlDeviceGetUtilizationRates"),
        device_get_clock_info: resolve_optional(module, c"nvmlDeviceGetClockInfo"),
        device_get_power_usage: resolve_optional(module, c"nvmlDeviceGetPowerUsage"),
        device_get_fan_speed: resolve_optional(module, c"nvmlDeviceGetFanSpeed"),
        device_get_fan_speed_v2: resolve_optional(module, c"nvmlDeviceGetFanSpeed_v2"),
        device_get_fan_speed_rpm: resolve_optional(module, c"nvmlDeviceGetFanSpeedRPM"),
        device_get_memory_info: resolve_optional(module, c"nvmlDeviceGetMemoryInfo"),
    })
}
