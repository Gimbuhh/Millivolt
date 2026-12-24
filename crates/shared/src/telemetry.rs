//! Telemetry data contracts shared across `hw-service`, `telemetry`, `overlay`, `bench-engine`,
//! and `millivolt-cli`.

use serde::{Deserialize, Serialize};
use std::fmt;

use crate::types::{ProfileId, SafetyState};

/// Active CPU sensor backend tier.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CpuSensorTier {
    /// Privileged PawnIO kernel driver + signed module via `hw-service`.
    PawnIo,
    /// Unprivileged Win32 PDH fallback (`temp_c` and `package_w` are always `None`, never faked).
    #[default]
    PdhFallback,
    /// Deterministic mock provider for tests and CI.
    Mock,
}

impl fmt::Display for CpuSensorTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PawnIo => f.write_str("PawnIO"),
            Self::PdhFallback => f.write_str("PDH"),
            Self::Mock => f.write_str("Mock"),
        }
    }
}

/// Privileged CPU sensor reading returned by `hw-service` for `ServiceRequest::ReadCpuSensors`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuSensorReading {
    /// True when PawnIO + a vetted signed module produced this reading.
    pub pawnio_active: bool,
    /// Optional status/diagnostic message when `pawnio_active == false`.
    pub status_detail: Option<String>,
    /// CPU package temperature in °C (AMD Tctl/Tdie or Intel Package). `None` if unavailable.
    pub temp_c: Option<f32>,
    /// CPU package power in Watts from RAPL energy delta. `None` on first sample or if unavailable.
    pub package_w: Option<f32>,
    /// Optional core clock in MHz read from hardware MSRs if available.
    pub clock_mhz: Option<u32>,
}

/// GPU telemetry metrics sourced from NVML.
/// Every numeric sensor is `Option<_>` so unavailable sensors stay `None` rather than faking `0`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuStats {
    pub name: String,
    pub temp_c: Option<f32>,
    pub usage_pct: Option<f32>,
    pub clock_mhz: Option<u32>,
    /// Effective GPU clock in MHz. `None` on NVIDIA via NVML.
    pub effective_clock_mhz: Option<u32>,
    pub power_w: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub fan_pct: Option<u32>,
    pub vram_used_mb: Option<u32>,
    pub vram_total_mb: Option<u32>,
}

/// CPU telemetry metrics merged from `hw-service` (PawnIO) and user-session PDH.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CpuStats {
    pub name: String,
    pub temp_c: Option<f32>,
    pub usage_pct: Option<f32>,
    pub clock_mhz: Option<u32>,
    pub package_w: Option<f32>,
    pub source: CpuSensorTier,
}

/// A hardware name without vendor boilerplate, for compact displays:
/// `NVIDIA GeForce RTX 5070 Ti` → `RTX 5070 Ti`,
/// `AMD Ryzen 7 9800X3D 8-Core Processor` → `Ryzen 7 9800X3D`,
/// `13th Gen Intel(R) Core(TM) i7-13700K` → `Core i7-13700K`.
pub fn short_hardware_name(raw: &str) -> String {
    let cleaned = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("(tm)", "");
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        let lower = w.to_ascii_lowercase();
        let is_gen = i + 1 < words.len()
            && words[i + 1].eq_ignore_ascii_case("gen")
            && lower
                .trim_end_matches(char::is_alphabetic)
                .parse::<u32>()
                .is_ok();
        if is_gen {
            i += 2;
            continue;
        }
        if lower == "with" || lower == "@" {
            break; // "with Radeon Graphics", "@ 3.60GHz"
        }
        let core_count = lower
            .strip_suffix("-core")
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_alphanumeric()));
        let boilerplate = matches!(
            lower.as_str(),
            "nvidia" | "geforce" | "amd" | "intel" | "processor" | "cpu" | "graphics"
        );
        if !core_count && !boilerplate {
            out.push(w);
        }
        i += 1;
    }
    if out.is_empty() {
        raw.trim().to_string()
    } else {
        out.join(" ")
    }
}

/// System RAM telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemStats {
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
}

/// Graphics runtime reported by PresentMon ETW and optionally enriched via read-only module list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphicsApi {
    #[default]
    Unknown,
    Dxgi,
    D3d9,
    D3d11,
    D3d12,
    Vulkan,
    OpenGl,
}

impl fmt::Display for GraphicsApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown"),
            Self::Dxgi => f.write_str("DXGI"),
            Self::D3d9 => f.write_str("D3D9"),
            Self::D3d11 => f.write_str("D3D11"),
            Self::D3d12 => f.write_str("D3D12"),
            Self::Vulkan => f.write_str("Vulkan"),
            Self::OpenGl => f.write_str("OpenGL"),
        }
    }
}

/// DXGI/WDDM presentation mode reported by PresentMon (`PM_PRESENT_MODE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentMode {
    #[default]
    Unknown,
    HardwareLegacyFlip,
    HardwareLegacyCopyToFrontBuffer,
    HardwareIndependentFlip,
    ComposedFlip,
    ComposedCopyWithGpuGdi,
    ComposedCopyWithCpuGdi,
    HardwareComposedIndependentFlip,
}

impl PresentMode {
    /// Convert from PresentMon's `PM_PRESENT_MODE` C enum (`PresentMonAPI.h:169-179`).
    /// Note that value `7` is intentionally unassigned in PresentMon 2.6.1.
    pub fn from_pm_enum(raw: i32) -> Self {
        match raw {
            1 => Self::HardwareLegacyFlip,
            2 => Self::HardwareLegacyCopyToFrontBuffer,
            3 => Self::HardwareIndependentFlip,
            4 => Self::ComposedFlip,
            5 => Self::ComposedCopyWithGpuGdi,
            6 => Self::ComposedCopyWithCpuGdi,
            8 => Self::HardwareComposedIndependentFlip,
            _ => Self::Unknown,
        }
    }

    /// True when the game is bypassing DWM composition (the overlay's success criterion).
    pub fn is_independent_flip(&self) -> bool {
        matches!(
            self,
            Self::HardwareIndependentFlip | Self::HardwareComposedIndependentFlip
        )
    }
}

impl fmt::Display for PresentMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("Unknown"),
            Self::HardwareLegacyFlip => f.write_str("Hardware: Legacy Flip"),
            Self::HardwareLegacyCopyToFrontBuffer => {
                f.write_str("Hardware: Legacy Copy to Front Buffer")
            }
            Self::HardwareIndependentFlip => f.write_str("Hardware: Independent Flip"),
            Self::ComposedFlip => f.write_str("Composed: Flip"),
            Self::ComposedCopyWithGpuGdi => f.write_str("Composed: Copy with GPU GDI"),
            Self::ComposedCopyWithCpuGdi => f.write_str("Composed: Copy with CPU GDI"),
            Self::HardwareComposedIndependentFlip => {
                f.write_str("Hardware Composed: Independent Flip")
            }
        }
    }
}

/// Active tracked foreground/target game metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameInfo {
    pub pid: u32,
    pub exe_name: String,
    pub graphics_api: GraphicsApi,
    pub present_mode: PresentMode,
    /// The game is on a virtual display, where the PresentMon Service has no frames. Its frames
    /// come from the service's own capture ([`GameFrames`]) or not at all.
    #[serde(default)]
    pub virtual_display: bool,
}

/// Frame pacing of the tracked game: FPS and frame time over the last second, the 1 % low over
/// the last ten.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameStats {
    pub fps: f32,
    pub frametime_ms: f32,
    pub one_pct_low_fps: Option<f32>,
}

/// Active GPU undervolt state displayed by the overlay QoL indicator.
/// `None` on [`TelemetrySnapshot`] means tuning state is unknown (e.g. `hw-service` unreachable),
/// so the overlay shows `n/a` rather than falsely claiming `Stock`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UndervoltIndicator {
    Stock,
    CappedMv { mv: u32 },
    Profile { profile_id: ProfileId },
}

impl fmt::Display for UndervoltIndicator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stock => f.write_str("Stock"),
            Self::CappedMv { mv } => write!(f, "{mv} mV"),
            Self::Profile { profile_id } => f.write_str(profile_id.as_str()),
        }
    }
}

/// Slow-cadence (2–4 Hz) telemetry snapshot.
/// Never holds a growing per-frame `Vec` — per-frame samples flow via [`FrameBatch`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub timestamp_ms: u64,
    pub gpu: GpuStats,
    pub cpu: CpuStats,
    pub mem: MemStats,
    pub game: Option<GameInfo>,
    pub frames: Option<FrameStats>,
    pub active_profile: Option<ProfileId>,
    #[serde(default)]
    pub undervolt_indicator: Option<UndervoltIndicator>,
    pub safety: SafetyState,
    /// Mode A benchmark capture state for the overlay's REC chip; `None` otherwise.
    #[serde(default)]
    pub capture: Option<crate::bench::CaptureIndicator>,
}

impl TelemetrySnapshot {
    /// The tracked game has no frame data because it is on a virtual display.
    pub fn frames_unavailable(&self) -> bool {
        self.frames.is_none() && self.game.as_ref().is_some_and(|g| g.virtual_display)
    }
}

/// Single per-frame frametime sample from PresentMon frame query.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameSample {
    /// When the frame was presented, on its source's own clock.
    pub t_ms: f64,
    /// Time since the present before it.
    pub frametime_ms: f32,
}

/// Incremental batch of newly consumed per-frame samples for a target process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameBatch {
    pub pid: u32,
    pub samples: Vec<FrameSample>,
}

/// Most samples in one [`GameFrames`], so a response stays below the pipe's 64 KiB limit.
pub const MAX_GAME_FRAMES: usize = 512;

/// State of the service's frame capture for a game on a virtual display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameCaptureState {
    Starting,
    Running,
    /// PresentMon's console program is missing, not the vetted one, or ended.
    #[default]
    Unavailable,
}

/// Frames `hw-service` captured for `ServiceRequest::ReadGameFrames`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameFrames {
    pub state: FrameCaptureState,
    pub graphics_api: GraphicsApi,
    /// At most [`MAX_GAME_FRAMES`]; the next request returns the rest.
    pub samples: Vec<FrameSample>,
}

/// Connection health of the PresentMon Service client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PresentMonStatus {
    Connected { api_version: String },
    Reconnecting { reason: String },
    Unavailable { reason: String },
}

impl Default for PresentMonStatus {
    fn default() -> Self {
        Self::Unavailable {
            reason: "not initialized".into(),
        }
    }
}

impl fmt::Display for PresentMonStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connected { api_version } => write!(f, "Connected (API {api_version})"),
            Self::Reconnecting { reason } => write!(f, "Reconnecting ({reason})"),
            Self::Unavailable { reason } => write!(f, "Unavailable ({reason})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_names_lose_vendor_boilerplate() {
        assert_eq!(
            short_hardware_name("NVIDIA GeForce RTX 5070 Ti"),
            "RTX 5070 Ti"
        );
        assert_eq!(
            short_hardware_name("AMD Ryzen 7 9800X3D 8-Core Processor"),
            "Ryzen 7 9800X3D"
        );
        assert_eq!(
            short_hardware_name("13th Gen Intel(R) Core(TM) i7-13700K"),
            "Core i7-13700K"
        );
        assert_eq!(
            short_hardware_name("Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz"),
            "Core i7-8700"
        );
        assert_eq!(
            short_hardware_name("AMD Ryzen 7 7840HS w/ Radeon 780M Graphics"),
            "Ryzen 7 7840HS w/ Radeon 780M"
        );
        assert_eq!(short_hardware_name("AMD"), "AMD");
    }

    #[test]
    fn present_mode_enum_maps_all_presentmon_values_including_gap_at_7() {
        assert_eq!(PresentMode::from_pm_enum(0), PresentMode::Unknown);
        assert_eq!(
            PresentMode::from_pm_enum(1),
            PresentMode::HardwareLegacyFlip
        );
        assert_eq!(
            PresentMode::from_pm_enum(3),
            PresentMode::HardwareIndependentFlip
        );
        assert_eq!(PresentMode::from_pm_enum(4), PresentMode::ComposedFlip);
        assert_eq!(PresentMode::from_pm_enum(7), PresentMode::Unknown);
        assert_eq!(
            PresentMode::from_pm_enum(8),
            PresentMode::HardwareComposedIndependentFlip
        );
        assert!(PresentMode::HardwareIndependentFlip.is_independent_flip());
        assert!(PresentMode::HardwareComposedIndependentFlip.is_independent_flip());
        assert!(!PresentMode::ComposedFlip.is_independent_flip());
    }
}
