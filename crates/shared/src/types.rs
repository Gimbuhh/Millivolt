use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

use crate::presets::PresetId;

/// Validated profile identifier: `[a-z0-9-]{1,48}`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ProfileId(String);

impl ProfileId {
    pub const MAX_LEN: usize = 48;

    pub fn new(raw: impl Into<String>) -> Result<Self, ValidationError> {
        let s = raw.into();
        if s.is_empty() || s.len() > Self::MAX_LEN {
            return Err(ValidationError::InvalidProfileId(s));
        }
        if !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(ValidationError::InvalidProfileId(s));
        }
        Ok(Self(s))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProfileId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

/// GPU selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum GpuSelector {
    Index(u32),
}

impl Default for GpuSelector {
    fn default() -> Self {
        Self::Index(0)
    }
}

/// Core V/F curve specification (maps to upstream `--mv` / `--mhz`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CurveSpec {
    /// Explicit opt-in. The service derives all offsets from its own reference.
    AdaptiveV1 {
        max_mv: u32,
        mhz_at_max: u32,
        reference_hash: [u8; 32],
    },
    Stock,
    Preset {
        preset_id: PresetId,
    },
    Custom {
        max_mv: u32,
        mhz_at_max: Option<u32>,
    },
}

/// Memory clock specification (maps to upstream `--mem-offset` / `--mem-pct`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum MemorySpec {
    #[default]
    Stock,
    /// Maps to upstream `--mem-offset <n>` (MHz delta from base).
    OffsetMhz(i32),
    /// Maps to upstream `--mem-pct <n>` (% of base).
    OffsetPct(f32),
}

/// Complete typed GPU tuning profile.
/// `name` and `description` are display-only and never passed to any subprocess.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuningProfile {
    pub id: ProfileId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub gpu: GpuSelector,
    pub curve: CurveSpec,
    #[serde(default)]
    pub memory: MemorySpec,
}

impl TuningProfile {
    /// Returns true if this profile represents stock settings (no curve or memory tuning).
    pub fn is_stock(&self) -> bool {
        matches!(self.curve, CurveSpec::Stock) && matches!(self.memory, MemorySpec::Stock)
    }
}

/// Apply persistence mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    /// Applied now, never re-applied by Millivolt. Does not feed Daily safety counters.
    Session,
    /// Applied now, stored in `state\daily.json`, and re-applied by `hw-service`.
    Daily,
}

/// Startup and resume auto-apply preferences.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoApplySettings {
    pub enabled: bool,
    pub logon_delay_s: u32,
    pub on_resume: bool,
}

impl Default for AutoApplySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            logon_delay_s: 20,
            on_resume: true,
        }
    }
}

/// Client kind sent in `ServiceRequest::Hello`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    DesktopApp,
    Cli,
}

/// Managed external component identifiers . `MillivoltApp` is the app's
/// own installer, which `hw-service` stages and the desktop app launches through UAC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentId {
    SimpleNvidiaUndervolt,
    PawnIoDriver,
    PawnIoModules,
    PresentMonService,
    StreamDeckPlugin,
    MillivoltApp,
}

/// Why Safe Mode was entered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SafeModeReason {
    Manual,
    CrashThresholdExceeded {
        unclean_stops: u32,
        driver_resets: u32,
    },
}

/// Current safety state reported by `hw-service`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SafetyState {
    Normal,
    AutoApplyPending {
        seconds_left: u32,
    },
    SafeMode {
        reason: SafeModeReason,
        profile: Option<ProfileId>,
    },
}

/// Health of protected storage `%ProgramData%\Millivolt\`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum StorageHealth {
    Healthy,
    Insecure { reason: String },
}

/// Current active tuning mode in `hw-service`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ActiveTuningState {
    Stock,
    SessionActive {
        profile_id: ProfileId,
    },
    DailyActive {
        profile_id: ProfileId,
    },
    ApplyMismatch {
        profile_id: ProfileId,
        detail: String,
    },
}

/// Summary snapshot returned by `ServiceRequest::GetState`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceState {
    pub active_tuning: ActiveTuningState,
    pub daily_profile: Option<TuningProfile>,
    pub auto_apply: AutoApplySettings,
    pub safety: SafetyState,
    pub storage: StorageHealth,
    pub unclean_stops_24h: u32,
    pub driver_resets_24h: u32,
    pub pending_reboot: bool,
    /// Component Manager operation in progress (M5), carried on the ~1 Hz `GetState` poll so the
    /// UI needs no extra timer.
    #[serde(default)]
    pub component_activity: Option<crate::components::ComponentActivity>,
    /// Event Log time of the last display-driver reset seen in **any** tuning mode,
    /// persisted across service restarts. The benchmark engine marks a profile Unstable when a
    /// reset happened during its run; it never feeds the Daily safety counters by itself.
    #[serde(default)]
    pub last_driver_reset_unix_s: Option<u64>,
    /// Whether Windows shut down cleanly before this boot (`SERVICE_CONTROL_PRESHUTDOWN` /
    /// `SHUTDOWN` reached the service). `None` when unknown (first install, missing record).
    #[serde(default)]
    pub previous_boot_clean: Option<bool>,
    /// A reference curve for GPU 0 is stored in `state\`. The benchmark captures one
    /// before its queue only when none is stored.
    #[serde(default)]
    pub reference_curve_stored: bool,
    /// Crashes seen while the current Daily profile was active, since it became the Daily
    /// profile with these exact settings (track record). `None` when there is
    /// no Daily profile or no record for it yet.
    #[serde(default)]
    pub daily_incidents: Option<DailyIncidentTotals>,
    /// The exact profile behind `ActiveTuningState::SessionActive` (curve, memory, GPU), so a
    /// benchmark restores and labels what is really applied even if the saved profile with that
    /// id was edited, deleted or never existed in the app (a CLI apply).
    #[serde(default)]
    pub session_profile: Option<TuningProfile>,
    /// True after `ResetToStock` (including switching Undervolt off) while `daily_profile` is
    /// still remembered; keeps the GPU at Stock across reboots until a Daily profile is applied
    /// again, without changing `auto_apply`.
    #[serde(default)]
    pub daily_paused: bool,
    /// `daily_paused` is on because the display driver reset while the Daily profile was active,
    /// not because the user chose Stock.
    #[serde(default)]
    pub daily_paused_by_reset: bool,
    /// State files that were restored from their copy or lost, until the user dismisses it.
    #[serde(default)]
    pub file_recovery: Vec<crate::state_file::FileRecovery>,
    /// Monotonic counter advanced on every accepted tuning change (and across service restarts)
    /// so automated restores can detect intervening user actions atomically.
    #[serde(default)]
    pub tuning_revision: u64,
    /// `Some(reason)` when Windows Event Log driver-reset monitoring is unavailable.
    #[serde(default)]
    pub tdr_monitoring_error: Option<String>,
}

impl ServiceState {
    /// The service snapshot owns the applied settings, even after a saved profile is edited.
    pub fn applied_profile(&self) -> Option<&TuningProfile> {
        let (id, profile) = match &self.active_tuning {
            ActiveTuningState::SessionActive { profile_id } => {
                (profile_id, self.session_profile.as_ref()?)
            }
            ActiveTuningState::DailyActive { profile_id } => {
                (profile_id, self.daily_profile.as_ref()?)
            }
            ActiveTuningState::Stock | ActiveTuningState::ApplyMismatch { .. } => return None,
        };
        (&profile.id == id).then_some(profile)
    }
}

impl TuningProfile {
    pub fn same_tuning(&self, other: &Self) -> bool {
        self.gpu == other.gpu && self.curve == other.curve && self.memory == other.memory
    }
}

/// Running totals of what the safety system saw while one Daily profile was active.
/// Unlike the 24 h counters behind Safe Mode, these are never reset by time or by leaving Safe
/// Mode; they start again only when the profile's settings change (see [`tuning_fingerprint`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyIncidentTotals {
    pub profile_id: ProfileId,
    /// When this profile, with these settings, first became the Daily profile.
    pub since_unix_s: u64,
    pub unclean_stops: u32,
    pub driver_resets: u32,
    #[serde(default)]
    pub last_incident_unix_s: Option<u64>,
}

/// Identifies a profile's actual settings (curve + memory), so a custom profile edited under
/// the same id starts a fresh track record instead of inheriting the old one.
pub fn tuning_fingerprint(profile: &TuningProfile) -> String {
    serde_json::to_string(&(&profile.curve, &profile.memory)).unwrap_or_default()
}

/// Single tuned anchor in upstream `simple-nvidia-undervolt` tuning JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub mv: u32,
    pub offset: i32,
    #[serde(default)]
    pub mhz: Option<u32>,
}

/// Single stock anchor in upstream `simple-nvidia-undervolt` reference-curve JSON.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockCurvePoint {
    pub mv: u32,
    pub mhz: u32,
}

/// Upstream `simple-nvidia-undervolt` tuning JSON (`--out-tuning-file`, `CURVE-FILES.md:59-77`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TuningDocument {
    #[serde(rename = "type", default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub format_version: Option<u32>,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub saved_at: Option<String>,
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub gpu_pci_ids: Option<String>,
    #[serde(default)]
    pub memory_offset: i32,
    #[serde(default)]
    pub curve: Vec<CurvePoint>,
}

impl TuningDocument {
    /// True if no core curve offsets and no memory offset are applied.
    pub fn is_stock(&self) -> bool {
        self.memory_offset == 0 && self.curve.iter().all(|p| p.offset == 0)
    }

    /// Returns the approximate operating point (voltage cap and clock) from the tuned curve, if any.
    pub fn operating_point(&self) -> Option<(u32, Option<u32>)> {
        // The cap is the lowest voltage anchor where the curve transitions into flattening
        // (or the highest-clock anchor in the tuned band).
        self.curve
            .iter()
            .max_by_key(|p| (p.mhz.unwrap_or(0), std::cmp::Reverse(p.mv)))
            .map(|p| (p.mv, p.mhz))
    }
}

/// Upstream `simple-nvidia-undervolt` reference-curve JSON (`--out-curve-file`, `CURVE-FILES.md:30-46`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceCurveDocument {
    #[serde(rename = "type", default)]
    pub doc_type: Option<String>,
    #[serde(default)]
    pub format_version: Option<u32>,
    #[serde(default)]
    pub app_version: Option<String>,
    #[serde(default)]
    pub saved_at: Option<String>,
    #[serde(default)]
    pub gpu_name: Option<String>,
    #[serde(default)]
    pub gpu_pci_ids: Option<String>,
    #[serde(default)]
    pub temp_c: Option<i32>,
    #[serde(default)]
    pub curve: Vec<StockCurvePoint>,
}

impl ReferenceCurveDocument {
    /// Minimum and maximum voltage anchor supported by this GPU's stock curve (`TuneRequest.cs:291-301`).
    pub fn voltage_bounds_mv(&self) -> Option<(u32, u32)> {
        let min = self.curve.iter().map(|p| p.mv).min()?;
        let max = self.curve.iter().map(|p| p.mv).max()?;
        Some((min, max))
    }
}

/// Parsed tuner status combining the `status --out-tuning-file` JSON read-back with optional metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunerStatus {
    pub gpu: GpuSelector,
    pub gpu_name: Option<String>,
    pub gpu_pci_ids: Option<String>,
    pub is_stock: bool,
    pub memory_offset_mhz: i32,
    pub tuned_anchor_count: usize,
    pub min_core_offset_mhz: Option<i32>,
    pub max_core_offset_mhz: Option<i32>,
    pub tuning: TuningDocument,
}

impl TunerStatus {
    pub fn from_document(gpu: GpuSelector, doc: TuningDocument) -> Self {
        let is_stock = doc.is_stock();
        let min_core_offset_mhz = doc.curve.iter().map(|p| p.offset).min();
        let max_core_offset_mhz = doc.curve.iter().map(|p| p.offset).max();
        Self {
            gpu,
            gpu_name: doc.gpu_name.clone(),
            gpu_pci_ids: doc.gpu_pci_ids.clone(),
            is_stock,
            memory_offset_mhz: doc.memory_offset,
            tuned_anchor_count: doc.curve.len(),
            min_core_offset_mhz,
            max_core_offset_mhz,
            tuning: doc,
        }
    }
}

/// Result of applying a profile via `GpuTuner::apply`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunerApplyResult {
    pub applied_tuning: TuningDocument,
    pub verified_status: TunerStatus,
    pub readback_matched: bool,
    pub mismatch_detail: Option<String>,
}

/// Display-driver reset / TDR event observed from the Windows System Event Log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TdrEventKind {
    Display4101,
    Nvlddmkm13,
    Nvlddmkm14,
    Nvlddmkm153,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TdrEvent {
    pub timestamp_unix_s: u64,
    pub kind: TdrEventKind,
}

/// Validation errors for typed contracts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    #[error("invalid adaptive curve: {0}")]
    Adaptive(&'static str),
    #[error("invalid profile id '{0}': must match [a-z0-9-]{{1,48}}")]
    InvalidProfileId(String),
    #[error("unknown vetted preset id '{0}'")]
    UnknownPresetId(String),
    #[error("gpu index {0} exceeds maximum supported index {1}")]
    GpuIndexOutOfBounds(u32, u32),
    #[error("cap voltage {value} mV outside allowed range {min}..={max} mV")]
    VoltageOutOfBounds { value: u32, min: u32, max: u32 },
    #[error("cap voltage {value} mV outside GPU reference curve range {min}..={max} mV")]
    VoltageOutsideReferenceCurve { value: u32, min: u32, max: u32 },
    #[error("core clock {value} MHz outside allowed range {min}..={max} MHz")]
    CoreClockOutOfBounds { value: u32, min: u32, max: u32 },
    #[error("memory offset {value} MHz outside allowed range {min}..={max} MHz")]
    MemoryOffsetMhzOutOfBounds { value: i32, min: i32, max: i32 },
    #[error("memory offset {value}% outside allowed range {min}..={max}% (or non-finite)")]
    MemoryOffsetPctOutOfBounds { value: String, min: i32, max: i32 },
    #[error("logon delay {value}s outside allowed range {min}..={max}s")]
    LogonDelayOutOfBounds { value: u32, min: u32, max: u32 },
    #[error("profile name must not be empty or exceed 128 characters")]
    InvalidProfileName,
}
