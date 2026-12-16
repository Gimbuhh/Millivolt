//! NVML GPU telemetry reader with graceful fallback and automatic recovery after driver reloads.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use millivolt_shared::GpuStats;
use millivolt_win32::nvml::{NvmlFanRpmProbe, NvmlSession};
use tracing::{info, warn};

const NVML_REOPEN_COOLDOWN: Duration = Duration::from_secs(5);

/// Abstraction over GPU telemetry polling so `TelemetryHub` is unit-testable without an NVIDIA GPU.
pub trait GpuTelemetryReader: Send + Sync {
    fn read_gpu(&self) -> GpuStats;
}

struct NvmlState {
    session: Option<NvmlSession>,
    cached_name: Option<String>,
    unavailable_reason: Option<String>,
    last_reopen_attempt: Option<Instant>,
}

/// Live NVML GPU telemetry reader backed by `System32\nvml.dll`.
/// Never panics or fakes metrics when NVML or an individual sensor is unavailable, and attempts
/// rate-limited recovery if a graphics driver reload invalidates the open session.
pub struct NvmlGpuReader {
    gpu_index: u32,
    state: Mutex<NvmlState>,
}

impl NvmlGpuReader {
    /// Open NVML for `gpu_index` (default 0). If `nvml.dll` is absent or initialization fails,
    /// retains a degraded reader returning `None` for all numeric sensors and retries periodically.
    pub fn open(gpu_index: u32) -> Self {
        let initial = match NvmlSession::open() {
            Ok(session) => NvmlState {
                session: Some(session),
                cached_name: None,
                unavailable_reason: None,
                last_reopen_attempt: None,
            },
            Err(e) => {
                warn!(error = %e, "NVML unavailable; GPU telemetry sensors will report n/a");
                NvmlState {
                    session: None,
                    cached_name: None,
                    unavailable_reason: Some(e.to_string()),
                    last_reopen_attempt: Some(Instant::now()),
                }
            }
        };
        Self {
            gpu_index,
            state: Mutex::new(initial),
        }
    }

    pub fn is_available(&self) -> bool {
        self.state.lock().ok().is_some_and(|s| s.session.is_some())
    }

    pub fn unavailable_reason(&self) -> Option<String> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.unavailable_reason.clone())
    }

    /// Directly probe `nvmlDeviceGetFanSpeedRPM` for hardware verification.
    pub fn probe_fan_rpm(&self) -> Option<NvmlFanRpmProbe> {
        let guard = self.state.lock().ok()?;
        guard
            .session
            .as_ref()
            .and_then(|s| s.probe_fan_rpm(self.gpu_index).ok())
    }
}

impl GpuTelemetryReader for NvmlGpuReader {
    fn read_gpu(&self) -> GpuStats {
        let Ok(mut state) = self.state.lock() else {
            return GpuStats {
                name: "NVIDIA GPU unavailable".into(),
                ..Default::default()
            };
        };

        if state.session.is_none() {
            let can_retry = state
                .last_reopen_attempt
                .is_none_or(|t| t.elapsed() >= NVML_REOPEN_COOLDOWN);
            if can_retry {
                state.last_reopen_attempt = Some(Instant::now());
                match NvmlSession::open() {
                    Ok(session) => {
                        info!(gpu = self.gpu_index, "NVML session recovered");
                        state.session = Some(session);
                        state.cached_name = None;
                        state.unavailable_reason = None;
                    }
                    Err(e) => {
                        state.unavailable_reason = Some(e.to_string());
                    }
                }
            }
        }

        let Some(ref session) = state.session else {
            return GpuStats {
                name: state
                    .cached_name
                    .clone()
                    .unwrap_or_else(|| "NVIDIA GPU unavailable".into()),
                ..Default::default()
            };
        };

        match session.read_gpu_stats(self.gpu_index) {
            Ok(stats) => {
                if state.cached_name.as_deref() != Some(stats.name.as_str()) {
                    state.cached_name = Some(stats.name.clone());
                }
                stats
            }
            Err(e) => {
                warn!(gpu = self.gpu_index, error = %e, "NVML poll failed; will reopen session");
                state.session = None;
                state.unavailable_reason = Some(e.to_string());
                state.last_reopen_attempt = Some(Instant::now());
                GpuStats {
                    name: state
                        .cached_name
                        .clone()
                        .unwrap_or_else(|| format!("NVIDIA GPU #{} (read error)", self.gpu_index)),
                    ..Default::default()
                }
            }
        }
    }
}

/// Deterministic mock [`GpuTelemetryReader`] for unit tests.
#[derive(Clone, Debug)]
pub struct MockGpuReader {
    pub stats: GpuStats,
}

impl Default for MockGpuReader {
    fn default() -> Self {
        Self {
            stats: GpuStats {
                name: "Mock NVIDIA GeForce RTX 5070 Ti".into(),
                temp_c: Some(58.0),
                usage_pct: Some(85.0),
                clock_mhz: Some(2745),
                effective_clock_mhz: None,
                power_w: Some(210.0),
                fan_rpm: Some(1320),
                fan_pct: Some(42),
                vram_used_mb: Some(6_144),
                vram_total_mb: Some(16_303),
            },
        }
    }
}

impl GpuTelemetryReader for MockGpuReader {
    fn read_gpu(&self) -> GpuStats {
        self.stats.clone()
    }
}

#[cfg(test)]
mod hw_tests {
    use super::*;

    /// Manual live hardware verification (fan RPM, no effective-clock API).
    /// Run with: `cargo test -p millivolt-telemetry -- --ignored --nocapture`
    #[test]
    #[ignore = "requires live NVIDIA GPU and driver"]
    fn live_nvml_probe_fan_rpm_and_stats() {
        let reader = NvmlGpuReader::open(0);
        assert!(
            reader.is_available(),
            "NVML failed to open: {:?}",
            reader.unavailable_reason()
        );
        let probe = reader.probe_fan_rpm().expect("probe_fan_rpm returned None");
        let stats = reader.read_gpu();
        println!("LIVE NVML probe_fan_rpm: {probe:?}");
        println!("LIVE NVML GpuStats: {stats:#?}");
        assert_eq!(stats.effective_clock_mhz, None);
    }
}
