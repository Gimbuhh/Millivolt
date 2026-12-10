//! Isolated C FFI shim for Intel PresentMon 2.x (`PresentMonAPI2.dll`, API `>= 3.5` / v2.6.1+,
//! verified against `_reference/PresentMon/IntelPresentMon/PresentMonAPI2/PresentMonAPI.h`).
//!
//! Per AGENTS.md §10.B, this is the sole file in `crates/telemetry` permitted to contain `unsafe`
//! code, and every `unsafe` block carries an explicit `// SAFETY:` comment.

use std::ffi::{CStr, c_char, c_double, c_void};
use std::path::{Path, PathBuf};

use millivolt_shared::{FrameSample, FrameStats, GraphicsApi, PresentMode};
use millivolt_win32::pdh::read_hklm_string;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR};

use super::{DynamicPollSample, PresentMonBackend, PresentMonError};

/// Official PresentMon Service registry location for `PresentMonAPI2.dll`
/// (`_reference/PresentMon/IntelPresentMon/PresentMonService/GlobalIdentifiers.h:7-8`).
pub const PRESENTMON_REG_SUBKEY: &str = r"SOFTWARE\INTEL\PresentMon\Service";
pub const PRESENTMON_REG_MIDDLEWARE_VALUE: &str = "sharedMiddlewarePath";

/// Minimum required PresentMon API version corresponding to pinned PresentMon `v2.6.1` MSI (V-7).
/// Verified against `C:\Program Files\Intel\PresentMon\SDK\PresentMonAPI.h` (`v2.6.1` ships API `3.4`).
pub const MIN_PM_API_MAJOR: u16 = 3;
pub const MIN_PM_API_MINOR: u16 = 4;

/// Dynamic query sliding window & offset (ms), matching PresentMon's standard HUD cadence.
const DYNAMIC_WINDOW_MS: f64 = 1_000.0;
const DYNAMIC_METRIC_OFFSET_MS: f64 = 100.0;

/// ETW flush period (ms) requested for lowest-latency frametime graph updates (`PM_ETW_FLUSH_PERIOD_MIN=8`).
const ETW_FLUSH_PERIOD_MS: u32 = 8;

/// Maximum swapchains polled per process in `pmPollDynamicQuery`.
const MAX_SWAPCHAINS: usize = 8;

/// Maximum per-frame blobs drained per `pmConsumeFrames` call.
const MAX_FRAMES_PER_CONSUME: usize = 256;

// Verified PM_STATUS discriminants (`PresentMonAPI.h:23-49`).
const PM_STATUS_SUCCESS: i32 = 0;
const PM_STATUS_SERVICE_ERROR: i32 = 4;
const PM_STATUS_INVALID_PID: i32 = 6;
const PM_STATUS_ALREADY_TRACKING_PROCESS: i32 = 7;
const PM_STATUS_PIPE_ERROR: i32 = 12;
const PM_STATUS_SESSION_NOT_OPEN: i32 = 13;

// Verified PM_METRIC discriminants (`PresentMonAPI.h:51-151`).
const PM_METRIC_SWAP_CHAIN_ADDRESS: i32 = 1;
const PM_METRIC_PRESENTED_FPS: i32 = 12;
const PM_METRIC_PRESENT_MODE: i32 = 20;
const PM_METRIC_PRESENT_RUNTIME: i32 = 21;
const PM_METRIC_PRESENT_START_TIME: i32 = 76;
const PM_METRIC_BETWEEN_PRESENTS: i32 = 78;
const PM_METRIC_PRESENTED_FRAME_TIME: i32 = 87;

// Verified PM_STAT discriminants (`PresentMonAPI.h:216-234`).
const PM_STAT_NONE: i32 = 0;
const PM_STAT_AVG: i32 = 1;
const PM_STAT_PERCENTILE_01: i32 = 5;
const PM_STAT_NEWEST_POINT: i32 = 12;

// Verified PM_GRAPHICS_RUNTIME discriminants (`PresentMonAPI.h:248-253`).
const PM_GRAPHICS_RUNTIME_DXGI: i32 = 1;
const PM_GRAPHICS_RUNTIME_D3D9: i32 = 2;

type PmSessionHandle = *mut c_void;
type PmDynamicQueryHandle = *mut c_void;
type PmFrameQueryHandle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct PmQueryElement {
    metric: i32,
    stat: i32,
    device_id: u32,
    array_index: u32,
    data_offset: u64,
    data_size: u64,
}

impl PmQueryElement {
    const fn new(metric: i32, stat: i32) -> Self {
        Self {
            metric,
            stat,
            device_id: 0,
            array_index: 0,
            data_offset: 0,
            data_size: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PmVersion {
    major: u16,
    minor: u16,
    patch: u16,
    tag: [c_char; 22],
    hash: [c_char; 8],
    config: [c_char; 4],
}

type FnGetApiVersion = unsafe extern "C" fn(*mut PmVersion) -> i32;
type FnOpenSession = unsafe extern "C" fn(*mut PmSessionHandle) -> i32;
type FnCloseSession = unsafe extern "C" fn(PmSessionHandle) -> i32;
type FnStartTrackingProcess = unsafe extern "C" fn(PmSessionHandle, u32) -> i32;
type FnStopTrackingProcess = unsafe extern "C" fn(PmSessionHandle, u32) -> i32;
type FnSetEtwFlushPeriod = unsafe extern "C" fn(PmSessionHandle, u32) -> i32;
type FnRegisterDynamicQuery = unsafe extern "C" fn(
    PmSessionHandle,
    *mut PmDynamicQueryHandle,
    *mut PmQueryElement,
    u64,
    c_double,
    c_double,
) -> i32;
type FnFreeDynamicQuery = unsafe extern "C" fn(PmDynamicQueryHandle) -> i32;
type FnPollDynamicQuery = unsafe extern "C" fn(PmDynamicQueryHandle, u32, *mut u8, *mut u32) -> i32;
type FnRegisterFrameQuery = unsafe extern "C" fn(
    PmSessionHandle,
    *mut PmFrameQueryHandle,
    *mut PmQueryElement,
    u64,
    *mut u32,
) -> i32;
type FnConsumeFrames = unsafe extern "C" fn(PmFrameQueryHandle, u32, *mut u8, *mut u32) -> i32;
type FnFreeFrameQuery = unsafe extern "C" fn(PmFrameQueryHandle) -> i32;

struct PmSymbols {
    open_session: FnOpenSession,
    close_session: FnCloseSession,
    start_tracking_process: FnStartTrackingProcess,
    stop_tracking_process: FnStopTrackingProcess,
    set_etw_flush_period: FnSetEtwFlushPeriod,
    register_dynamic_query: FnRegisterDynamicQuery,
    free_dynamic_query: FnFreeDynamicQuery,
    poll_dynamic_query: FnPollDynamicQuery,
    register_frame_query: FnRegisterFrameQuery,
    consume_frames: FnConsumeFrames,
    free_frame_query: FnFreeFrameQuery,
}

struct ActiveSession {
    handle: PmSessionHandle,
    dynamic_query: PmDynamicQueryHandle,
    dynamic_elements: [PmQueryElement; 6],
    dynamic_blob_stride: usize,
    dynamic_buf: Vec<u8>,
    frame_query: PmFrameQueryHandle,
    frame_elements: [PmQueryElement; 3],
    frame_blob_size: usize,
    frame_buf: Vec<u8>,
}

/// Real PresentMon 2.x FFI backend dynamically loading `PresentMonAPI2.dll`.
pub struct NativePresentMonBackend {
    dll_override: Option<PathBuf>,
    module: Option<HMODULE>,
    syms: Option<PmSymbols>,
    api_version: Option<String>,
    session: Option<ActiveSession>,
}

// SAFETY: `NativePresentMonBackend` is exclusively owned and accessed through `&mut self`.
// All PresentMon handles belong to this instance and are released on `disconnect` / `Drop`.
unsafe impl Send for NativePresentMonBackend {}

impl Default for NativePresentMonBackend {
    fn default() -> Self {
        Self::new(None)
    }
}

impl NativePresentMonBackend {
    pub fn new(dll_override: Option<PathBuf>) -> Self {
        Self {
            dll_override,
            module: None,
            syms: None,
            api_version: None,
            session: None,
        }
    }

    fn resolve_dll_path(&self) -> Result<PathBuf, PresentMonError> {
        if let Some(ref p) = self.dll_override {
            return Ok(p.clone());
        }
        let reg_val = read_hklm_string(PRESENTMON_REG_SUBKEY, PRESENTMON_REG_MIDDLEWARE_VALUE)
            .ok_or_else(|| {
                PresentMonError::Unavailable(
                    "PresentMon Service not installed (missing HKLM\\SOFTWARE\\INTEL\\PresentMon\\Service\\sharedMiddlewarePath)"
                        .into(),
                )
            })?;
        let path = PathBuf::from(reg_val.trim());
        if !path.is_file() {
            return Err(PresentMonError::Unavailable(format!(
                "PresentMon middleware DLL not found at '{}'",
                path.display()
            )));
        }
        Ok(path)
    }

    fn ensure_loaded(&mut self) -> Result<&PmSymbols, PresentMonError> {
        if self.syms.is_none() {
            let path = self.resolve_dll_path()?;
            let (module, syms, version_str) = load_middleware_dll(&path)?;
            self.module = Some(module);
            self.syms = Some(syms);
            self.api_version = Some(version_str);
        }
        Ok(self
            .syms
            .as_ref()
            .expect("symbols initialized immediately above"))
    }
}

impl PresentMonBackend for NativePresentMonBackend {
    fn connect(&mut self) -> Result<String, PresentMonError> {
        self.disconnect();
        let _ = self.ensure_loaded()?;
        let syms = self.syms.as_ref().expect("ensure_loaded populated syms");

        let mut handle: PmSessionHandle = std::ptr::null_mut();
        // SAFETY: `open_session` is a resolved C symbol from `PresentMonAPI2.dll` and `handle` is
        // a valid out-pointer.
        let rc = unsafe { (syms.open_session)(&mut handle) };
        if rc != PM_STATUS_SUCCESS || handle.is_null() {
            return Err(classify_pm_status("pmOpenSession", rc));
        }

        // Request lowest-latency ETW flush period (8 ms) for the frametime graph (best-effort).
        // SAFETY: `handle` was opened by `pmOpenSession`.
        let flush_rc = unsafe { (syms.set_etw_flush_period)(handle, ETW_FLUSH_PERIOD_MS) };
        if flush_rc != PM_STATUS_SUCCESS {
            tracing::warn!(
                rc = flush_rc,
                period_ms = ETW_FLUSH_PERIOD_MS,
                "pmSetEtwFlushPeriod returned non-success"
            );
        }

        // Register dynamic query: swapchain addr, presented FPS avg, 1% low FPS, presented frametime avg,
        // present mode, present runtime.
        let mut dynamic_elements = [
            PmQueryElement::new(PM_METRIC_SWAP_CHAIN_ADDRESS, PM_STAT_NEWEST_POINT),
            PmQueryElement::new(PM_METRIC_PRESENTED_FPS, PM_STAT_AVG),
            PmQueryElement::new(PM_METRIC_PRESENTED_FPS, PM_STAT_PERCENTILE_01),
            PmQueryElement::new(PM_METRIC_PRESENTED_FRAME_TIME, PM_STAT_AVG),
            PmQueryElement::new(PM_METRIC_PRESENT_MODE, PM_STAT_NEWEST_POINT),
            PmQueryElement::new(PM_METRIC_PRESENT_RUNTIME, PM_STAT_NEWEST_POINT),
        ];
        let mut dynamic_query: PmDynamicQueryHandle = std::ptr::null_mut();
        // SAFETY: `handle` is valid; `dynamic_elements` is a valid mutable slice of 6 elements.
        let rc = unsafe {
            (syms.register_dynamic_query)(
                handle,
                &mut dynamic_query,
                dynamic_elements.as_mut_ptr(),
                dynamic_elements.len() as u64,
                DYNAMIC_WINDOW_MS,
                DYNAMIC_METRIC_OFFSET_MS,
            )
        };
        if rc != PM_STATUS_SUCCESS || dynamic_query.is_null() {
            // SAFETY: Clean up `handle` on registration failure.
            unsafe {
                let _ = (syms.close_session)(handle);
            }
            return Err(classify_pm_status("pmRegisterDynamicQuery", rc));
        }

        // Verified in `DynamicQuery.cpp:209`: PresentMon pads each swapchain blob to a 16-byte multiple.
        let raw_dyn_size = dynamic_elements
            .iter()
            .map(|e| (e.data_offset + e.data_size) as usize)
            .max()
            .unwrap_or(0);
        let dynamic_blob_stride = pad_to_16(raw_dyn_size);

        // Register per-frame query for incremental `FrameBatch` capture.
        // Verified against `MetricList.h:88,90,98`: `PM_METRIC_BETWEEN_PRESENTS` (78) is
        // `PM_METRIC_TYPE_FRAME_EVENT` (`msBetweenPresents`), whereas `PM_METRIC_PRESENTED_FRAME_TIME`
        // (87) is dynamic-only.
        let mut frame_elements = [
            PmQueryElement::new(PM_METRIC_SWAP_CHAIN_ADDRESS, PM_STAT_NONE),
            PmQueryElement::new(PM_METRIC_PRESENT_START_TIME, PM_STAT_NONE),
            PmQueryElement::new(PM_METRIC_BETWEEN_PRESENTS, PM_STAT_NONE),
        ];
        let mut frame_query: PmFrameQueryHandle = std::ptr::null_mut();
        let mut frame_blob_size_u32 = 0u32;
        // SAFETY: `handle` is valid; `frame_elements` is a valid mutable slice of 3 elements.
        let rc = unsafe {
            (syms.register_frame_query)(
                handle,
                &mut frame_query,
                frame_elements.as_mut_ptr(),
                frame_elements.len() as u64,
                &mut frame_blob_size_u32,
            )
        };
        if rc != PM_STATUS_SUCCESS || frame_query.is_null() || frame_blob_size_u32 == 0 {
            // SAFETY: Clean up both `dynamic_query` and `handle` on failure.
            unsafe {
                let _ = (syms.free_dynamic_query)(dynamic_query);
                let _ = (syms.close_session)(handle);
            }
            return Err(classify_pm_status("pmRegisterFrameQuery", rc));
        }
        let frame_blob_size = frame_blob_size_u32 as usize;

        self.session = Some(ActiveSession {
            handle,
            dynamic_query,
            dynamic_elements,
            dynamic_blob_stride,
            dynamic_buf: vec![0u8; dynamic_blob_stride * MAX_SWAPCHAINS],
            frame_query,
            frame_elements,
            frame_blob_size,
            frame_buf: vec![0u8; frame_blob_size * MAX_FRAMES_PER_CONSUME],
        });

        Ok(self
            .api_version
            .clone()
            .unwrap_or_else(|| format!("{MIN_PM_API_MAJOR}.{MIN_PM_API_MINOR}.0")))
    }

    fn disconnect(&mut self) {
        if let (Some(sess), Some(syms)) = (self.session.take(), self.syms.as_ref()) {
            // SAFETY: All three handles belong to `sess` and are freed in dependency order.
            unsafe {
                let _ = (syms.free_frame_query)(sess.frame_query);
                let _ = (syms.free_dynamic_query)(sess.dynamic_query);
                let _ = (syms.close_session)(sess.handle);
            }
        }
    }

    fn unload(&mut self) {
        self.disconnect();
        self.syms = None;
        self.api_version = None;
        if let Some(module) = self.module.take() {
            // SAFETY: `disconnect()` above closed every session and query handle, and `syms`
            // (the only copies of the DLL's function pointers) was dropped before unloading.
            unsafe {
                let _ = FreeLibrary(module);
            }
        }
    }

    fn start_tracking(&mut self, pid: u32) -> Result<(), PresentMonError> {
        let Some(ref syms) = self.syms else {
            return Err(PresentMonError::SessionDropped("not loaded".into()));
        };
        let Some(ref sess) = self.session else {
            return Err(PresentMonError::SessionDropped("session closed".into()));
        };
        // SAFETY: `sess.handle` is a live PresentMon session.
        let rc = unsafe { (syms.start_tracking_process)(sess.handle, pid) };
        if rc == PM_STATUS_SUCCESS || rc == PM_STATUS_ALREADY_TRACKING_PROCESS {
            // Re-assert 8 ms ETW flush period once tracking is active so PresentMonService's
            // active flush loop picks it up immediately.
            // SAFETY: `sess.handle` is a live PresentMon session.
            let _ = unsafe { (syms.set_etw_flush_period)(sess.handle, ETW_FLUSH_PERIOD_MS) };
            Ok(())
        } else {
            Err(classify_pm_status("pmStartTrackingProcess", rc))
        }
    }

    fn stop_tracking(&mut self, pid: u32) -> Result<(), PresentMonError> {
        let Some(ref syms) = self.syms else {
            return Ok(());
        };
        let Some(ref sess) = self.session else {
            return Ok(());
        };
        // SAFETY: `sess.handle` is a live PresentMon session.
        let rc = unsafe { (syms.stop_tracking_process)(sess.handle, pid) };
        if rc == PM_STATUS_SUCCESS || rc == PM_STATUS_INVALID_PID {
            Ok(())
        } else {
            Err(classify_pm_status("pmStopTrackingProcess", rc))
        }
    }

    fn poll_dynamic(&mut self, pid: u32) -> Result<Option<DynamicPollSample>, PresentMonError> {
        let Some(ref syms) = self.syms else {
            return Err(PresentMonError::SessionDropped("not loaded".into()));
        };
        let Some(ref mut sess) = self.session else {
            return Err(PresentMonError::SessionDropped("session closed".into()));
        };
        if sess.dynamic_blob_stride == 0 {
            return Ok(None);
        }

        sess.dynamic_buf.fill(0);
        let mut num_swapchains = MAX_SWAPCHAINS as u32;
        // SAFETY: `dynamic_buf` has capacity `dynamic_blob_stride * MAX_SWAPCHAINS`, matching
        // `num_swapchains` input count.
        let rc = unsafe {
            (syms.poll_dynamic_query)(
                sess.dynamic_query,
                pid,
                sess.dynamic_buf.as_mut_ptr(),
                &mut num_swapchains,
            )
        };
        if rc != PM_STATUS_SUCCESS {
            return Err(classify_pm_status("pmPollDynamicQuery", rc));
        }

        let count = (num_swapchains as usize).min(MAX_SWAPCHAINS);
        let mut best: Option<DynamicPollSample> = None;

        for idx in 0..count {
            let base = idx * sess.dynamic_blob_stride;
            let blob = &sess.dynamic_buf[base..base + sess.dynamic_blob_stride];

            let swapchain = read_u64(blob, sess.dynamic_elements[0]).unwrap_or(0);
            let fps = read_f64(blob, sess.dynamic_elements[1]).unwrap_or(0.0);
            let one_pct_low = read_f64(blob, sess.dynamic_elements[2]).unwrap_or(0.0);
            let frametime_ms = read_f64(blob, sess.dynamic_elements[3]).unwrap_or(0.0);
            let mode_raw = read_i32(blob, sess.dynamic_elements[4]).unwrap_or(0);
            let runtime_raw = read_i32(blob, sess.dynamic_elements[5]).unwrap_or(0);

            if !fps.is_finite() || fps <= 0.0 || !frametime_ms.is_finite() || frametime_ms <= 0.0 {
                continue;
            }

            let candidate = DynamicPollSample {
                swapchain_address: swapchain,
                frames: FrameStats {
                    fps: fps as f32,
                    frametime_ms: frametime_ms as f32,
                    one_pct_low_fps: (one_pct_low.is_finite() && one_pct_low > 0.0)
                        .then_some(one_pct_low as f32),
                },
                present_mode: PresentMode::from_pm_enum(mode_raw),
                graphics_api: map_pm_runtime(runtime_raw),
            };

            let replace = match &best {
                None => true,
                Some(prev) => candidate.frames.fps > prev.frames.fps,
            };
            if replace {
                best = Some(candidate);
            }
        }

        Ok(best)
    }

    fn consume_frames(
        &mut self,
        pid: u32,
        preferred_swapchain: Option<u64>,
    ) -> Result<Vec<FrameSample>, PresentMonError> {
        let Some(ref syms) = self.syms else {
            return Err(PresentMonError::SessionDropped("not loaded".into()));
        };
        let Some(ref mut sess) = self.session else {
            return Err(PresentMonError::SessionDropped("session closed".into()));
        };
        if sess.frame_blob_size == 0 {
            return Ok(Vec::new());
        }

        let mut samples = Vec::new();
        // Drain up to 8 batches (2048 frames) so high-FPS games (360-500+ FPS) never back up
        // PresentMon's per-frame ring buffer even after transient ETW bursts.
        for _ in 0..8 {
            let mut num_frames = MAX_FRAMES_PER_CONSUME as u32;
            // SAFETY: `frame_buf` has size `frame_blob_size * MAX_FRAMES_PER_CONSUME`, matching
            // `num_frames` input capacity.
            let rc = unsafe {
                (syms.consume_frames)(
                    sess.frame_query,
                    pid,
                    sess.frame_buf.as_mut_ptr(),
                    &mut num_frames,
                )
            };
            if rc != PM_STATUS_SUCCESS {
                return Err(classify_pm_status("pmConsumeFrames", rc));
            }

            let count = (num_frames as usize).min(MAX_FRAMES_PER_CONSUME);
            let mut dropped_swapchain = 0usize;
            samples.reserve(count);
            for idx in 0..count {
                let base = idx * sess.frame_blob_size;
                let blob = &sess.frame_buf[base..base + sess.frame_blob_size];

                let swapchain = read_u64(blob, sess.frame_elements[0]).unwrap_or(0);
                if let Some(pref) = preferred_swapchain
                    && pref != 0
                    && swapchain != 0
                    && swapchain != pref
                {
                    dropped_swapchain += 1;
                    continue;
                }
                let t_ms = read_f64(blob, sess.frame_elements[1]).unwrap_or(0.0);
                let ft_ms = read_f64(blob, sess.frame_elements[2]).unwrap_or(0.0);
                if t_ms.is_finite() && ft_ms.is_finite() && ft_ms > 0.0 && ft_ms < 10_000.0 {
                    samples.push(FrameSample {
                        t_ms,
                        frametime_ms: ft_ms as f32,
                    });
                }
            }
            if dropped_swapchain > 0 && samples.is_empty() {
                tracing::warn!(
                    pid,
                    dropped_swapchain,
                    preferred_swapchain,
                    "consume_frames dropped all frames due to swapchain mismatch"
                );
            }
            if count < MAX_FRAMES_PER_CONSUME {
                break;
            }
        }
        Ok(samples)
    }
}

impl Drop for NativePresentMonBackend {
    fn drop(&mut self) {
        self.disconnect();
        if let Some(module) = self.module.take() {
            // SAFETY: All session & query handles were closed in `disconnect()` above before
            // unloading `PresentMonAPI2.dll`.
            unsafe {
                let _ = FreeLibrary(module);
            }
        }
    }
}

fn load_middleware_dll(path: &Path) -> Result<(HMODULE, PmSymbols, String), PresentMonError> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` is null-terminated UTF-16 path to the installed `PresentMonAPI2.dll`.
    let module = unsafe {
        LoadLibraryW(PCWSTR(wide.as_ptr())).map_err(|e| {
            PresentMonError::Unavailable(format!("LoadLibraryW('{}') failed: {e}", path.display()))
        })?
    };

    let get_api_version: FnGetApiVersion = match resolve_symbol(module, c"pmGetApiVersion") {
        Ok(f) => f,
        Err(e) => {
            // SAFETY: `module` was loaded above and has not been freed yet.
            unsafe {
                let _ = FreeLibrary(module);
            }
            return Err(e);
        }
    };

    let mut ver = PmVersion::default();
    // SAFETY: `get_api_version` matches `PM_STATUS pmGetApiVersion(PM_VERSION*)`.
    let rc = unsafe { get_api_version(&mut ver) };
    if rc != PM_STATUS_SUCCESS {
        // SAFETY: `module` is valid and unloaded on error.
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err(PresentMonError::Unavailable(format!(
            "pmGetApiVersion failed with status {rc}"
        )));
    }

    if ver.major != MIN_PM_API_MAJOR || ver.minor < MIN_PM_API_MINOR {
        // SAFETY: `module` is valid and unloaded on version incompatibility.
        unsafe {
            let _ = FreeLibrary(module);
        }
        return Err(PresentMonError::Unavailable(format!(
            "PresentMon API version {}.{}.{} is incompatible (requires {}.{}..<{}.0; install PresentMon >= 2.6.1)",
            ver.major,
            ver.minor,
            ver.patch,
            MIN_PM_API_MAJOR,
            MIN_PM_API_MINOR,
            MIN_PM_API_MAJOR + 1
        )));
    }

    let syms = (|| -> Result<PmSymbols, PresentMonError> {
        Ok(PmSymbols {
            open_session: resolve_symbol(module, c"pmOpenSession")?,
            close_session: resolve_symbol(module, c"pmCloseSession")?,
            start_tracking_process: resolve_symbol(module, c"pmStartTrackingProcess")?,
            stop_tracking_process: resolve_symbol(module, c"pmStopTrackingProcess")?,
            set_etw_flush_period: resolve_symbol(module, c"pmSetEtwFlushPeriod")?,
            register_dynamic_query: resolve_symbol(module, c"pmRegisterDynamicQuery")?,
            free_dynamic_query: resolve_symbol(module, c"pmFreeDynamicQuery")?,
            poll_dynamic_query: resolve_symbol(module, c"pmPollDynamicQuery")?,
            register_frame_query: resolve_symbol(module, c"pmRegisterFrameQuery")?,
            consume_frames: resolve_symbol(module, c"pmConsumeFrames")?,
            free_frame_query: resolve_symbol(module, c"pmFreeFrameQuery")?,
        })
    })();

    match syms {
        Ok(s) => Ok((
            module,
            s,
            format!("{}.{}.{}", ver.major, ver.minor, ver.patch),
        )),
        Err(e) => {
            // SAFETY: `module` is unloaded when symbol resolution fails.
            unsafe {
                let _ = FreeLibrary(module);
            }
            Err(e)
        }
    }
}

fn resolve_symbol<T: Copy>(module: HMODULE, name: &CStr) -> Result<T, PresentMonError> {
    // SAFETY: `module` is a live `HMODULE` and `name` is null-terminated ASCII.
    let proc =
        unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast::<u8>())) }.ok_or_else(|| {
            PresentMonError::Unavailable(format!(
                "PresentMonAPI2.dll missing required export '{}'",
                name.to_string_lossy()
            ))
        })?;
    // SAFETY: Caller provides the exact `extern "C"` function pointer type matching `PresentMonAPI.h`.
    Ok(unsafe { std::mem::transmute_copy(&proc) })
}

fn classify_pm_status(api: &'static str, code: i32) -> PresentMonError {
    match code {
        PM_STATUS_SESSION_NOT_OPEN | PM_STATUS_PIPE_ERROR | PM_STATUS_SERVICE_ERROR => {
            PresentMonError::SessionDropped(format!("{api} returned PM_STATUS={code}"))
        }
        PM_STATUS_INVALID_PID => PresentMonError::InvalidPid,
        other => PresentMonError::ApiFailure(format!("{api} returned PM_STATUS={other}")),
    }
}

fn map_pm_runtime(raw: i32) -> GraphicsApi {
    match raw {
        PM_GRAPHICS_RUNTIME_DXGI => GraphicsApi::Dxgi,
        PM_GRAPHICS_RUNTIME_D3D9 => GraphicsApi::D3d9,
        _ => GraphicsApi::Unknown,
    }
}

const fn pad_to_16(size: usize) -> usize {
    (size + 15) & !15
}

fn read_u64(blob: &[u8], el: PmQueryElement) -> Option<u64> {
    let start = el.data_offset as usize;
    let slice = blob.get(start..start + 8)?;
    Some(u64::from_le_bytes(slice.try_into().ok()?))
}

fn read_f64(blob: &[u8], el: PmQueryElement) -> Option<f64> {
    let start = el.data_offset as usize;
    let slice = blob.get(start..start + 8)?;
    Some(f64::from_le_bytes(slice.try_into().ok()?))
}

fn read_i32(blob: &[u8], el: PmQueryElement) -> Option<i32> {
    let start = el.data_offset as usize;
    let slice = blob.get(start..start + 4)?;
    Some(i32::from_le_bytes(slice.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_struct_sizes_match_presentmon_abi() {
        assert_eq!(std::mem::size_of::<PmQueryElement>(), 32);
        assert_eq!(std::mem::size_of::<PmVersion>(), 40);
        assert_eq!(pad_to_16(0), 0);
        assert_eq!(pad_to_16(1), 16);
        assert_eq!(pad_to_16(32), 32);
        assert_eq!(pad_to_16(40), 48);
    }
}
