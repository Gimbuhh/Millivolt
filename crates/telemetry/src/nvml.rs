//! NVML GPU telemetry reader with graceful fallback when `nvml.dll` is unavailable (AGENTS.md H9).

use millivolt_shared::GpuStats;
use millivolt_win32::nvml::{NvmlFanRpmProbe, NvmlSession};
use tracing::warn;

/// Abstraction over GPU telemetry polling so `TelemetryHub` is unit-testable without an NVIDIA GPU.
pub trait GpuTelemetryReader: Send + Sync {
    fn read_gpu(&self) -> GpuStats;
}

/// Live NVML GPU telemetry reader backed by `System32\nvml.dll`.
/// Never panics or fakes metrics when NVML or an individual sensor is unavailable (H9).
pub struct NvmlGpuReader {
    gpu_index: u32,
    session: Option<NvmlSession>,
    unavailable_reason: Option<String>,
}

impl NvmlGpuReader {
    /// Open NVML for `gpu_index` (default 0). If `nvml.dll` is absent or initialization fails,
    /// retains a degraded reader returning `None` for all numeric sensors.
    pub fn open(gpu_index: u32) -> Self {
        match NvmlSession::open() {
            Ok(session) => Self {
                gpu_index,
                session: Some(session),
                unavailable_reason: None,
            },
            Err(e) => {
                warn!(error = %e, "NVML unavailable; GPU telemetry sensors will report n/a");
                Self {
                    gpu_index,
                    session: None,
                    unavailable_reason: Some(e.to_string()),
                }
            }
        }
    }

    pub fn is_available(&self) -> bool {
        self.session.is_some()
    }

    pub fn unavailable_reason(&self) -> Option<&str> {
        self.unavailable_reason.as_deref()
    }

    /// Directly probe `nvmlDeviceGetFanSpeedRPM` for hardware verification (§9 V-9).
    pub fn probe_fan_rpm(&self) -> Option<NvmlFanRpmProbe> {
        self.session
            .as_ref()
            .and_then(|s| s.probe_fan_rpm(self.gpu_index).ok())
    }
}

impl GpuTelemetryReader for NvmlGpuReader {
    fn read_gpu(&self) -> GpuStats {
        let Some(ref session) = self.session else {
            return GpuStats {
                name: "NVIDIA GPU unavailable".into(),
                ..Default::default()
            };
        };

        match session.read_gpu_stats(self.gpu_index) {
            Ok(stats) => stats,
            Err(e) => {
                warn!(gpu = self.gpu_index, error = %e, "NVML poll failed");
                GpuStats {
                    name: format!("NVIDIA GPU #{} (read error)", self.gpu_index),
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

    /// Manual live hardware verification for AGENTS.md §9 V-9 & O-8.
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
