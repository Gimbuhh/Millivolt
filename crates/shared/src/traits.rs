//! Core traits with deterministic mock implementations.

use crate::components::{ComponentActivity, ComponentsOverview};
use crate::protocol::{ServiceError, ServiceRequest, ServiceResponse};
use crate::telemetry::{
    CpuSensorReading, CpuStats, FrameBatch, MemStats, PresentMonStatus, TelemetrySnapshot,
};
use crate::types::{
    ComponentId, GpuSelector, ReferenceCurveDocument, StorageHealth, TdrEvent, TunerApplyResult,
    TunerStatus, TuningProfile,
};

/// Monotonic/wall clock abstraction so all time-dependent logic can be unit-tested.
pub trait Clock: Send + Sync {
    /// Time spent awake since boot. Wall-only clocks cannot supply this.
    fn awake_ms(&self) -> Option<u64> {
        None
    }

    /// Current UNIX timestamp in whole seconds.
    fn now_unix_s(&self) -> u64;

    /// Current UNIX timestamp in milliseconds.
    fn now_unix_ms(&self) -> u64 {
        self.now_unix_s().saturating_mul(1_000)
    }

    /// Monotonic milliseconds for elapsed intervals, immune to wall-clock adjustments.
    fn monotonic_ms(&self) -> u64 {
        self.now_unix_ms()
    }
}

/// Real wall-clock implementation backed by `std::time::SystemTime`, with monotonic intervals
/// backed by `std::time::Instant`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix_s(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn now_unix_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }

    fn monotonic_ms(&self) -> u64 {
        static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = EPOCH.get_or_init(std::time::Instant::now);
        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// GPU tuner sidecar interface implemented by `crates/tuner` and `MockTuner`.
pub trait GpuTuner: Send + Sync {
    fn status(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError>;
    fn apply(&self, profile: &TuningProfile) -> Result<TunerApplyResult, ServiceError>;
    fn apply_adaptive(
        &self,
        _profile: &TuningProfile,
        _reference: &ReferenceCurveDocument,
    ) -> Result<TunerApplyResult, ServiceError> {
        Err(ServiceError::Validation {
            message: "Adaptive curves are unavailable.".into(),
        })
    }
    fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError>;
    fn capture_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError>;
    fn cleanup_legacy_logon_task(&self) -> Result<bool, ServiceError>;
}

/// Protected storage ACL verifier (`%ProgramData%\Millivolt\`).
pub trait StorageAclVerifier: Send + Sync {
    fn verify_storage_health(&self) -> StorageHealth;
}

/// Source of display-driver reset / TDR events.
pub trait TdrEventSource: Send + Sync {
    /// Drain any pending TDR events observed since the last call.
    fn drain_events(&self) -> Vec<TdrEvent>;

    /// `Some(reason)` when the Event Log subscription is unavailable or errored.
    /// Required, so a wrapper can't hide a failure by leaving it out.
    fn monitoring_error(&self) -> Option<String>;

    /// Attempt to re-establish Event Log monitoring after a failure.
    fn try_recover(&self) -> Result<(), String>;
}

/// Display-driver reloads of the NVIDIA card (a device restart or a driver update), which reset
/// the curve to stock. The live source counts arrivals of the NVIDIA display-adapter interface.
pub trait DisplayReloadSource: Send + Sync {
    /// Number of reloads seen since the last call.
    fn drain_reloads(&self) -> u32;
}

/// Client transport for communicating with `millivolt-hw-service`.
pub trait ServiceClient: Send + Sync {
    fn send(&mut self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError>;
}

/// Privileged CPU sensor reader owned by `hw-service` (PawnIO tier; mocked in unit tests).
pub trait PrivilegedCpuSensorReader: Send + Sync {
    fn read_sensors(&self) -> CpuSensorReading;
}

/// User-session CPU & system memory sensor provider (Tier 1 PawnIO via service + Tier 2 PDH fallback).
pub trait CpuSensorProvider: Send + Sync {
    fn read_cpu_stats(&self) -> CpuStats;
    fn read_mem_stats(&self) -> MemStats;
}

/// Top-level telemetry hub source producing slow snapshots and incremental per-frame batches.
pub trait TelemetrySource: Send {
    fn poll_snapshot(&mut self) -> TelemetrySnapshot;
    fn drain_frame_batches(&mut self) -> Vec<FrameBatch>;
    fn presentmon_status(&self) -> PresentMonStatus;
}

/// Vetted Component Manager owned by `hw-service`. Operations run on a worker
/// thread: `start_*` returns immediately and progress is visible through [`Self::activity`].
/// At most one operation runs at a time; a second request gets `ServiceError::ComponentBusy`.
pub trait ComponentManager: Send + Sync {
    fn overview(&self) -> ComponentsOverview;
    fn activity(&self) -> Option<ComponentActivity>;
    /// True when an installer reported that a reboot is required (e.g. exit code 3010).
    fn pending_reboot(&self) -> bool;
    fn start_install(&self, component: ComponentId) -> Result<(), ServiceError>;
    fn start_rollback(&self, component: ComponentId) -> Result<(), ServiceError>;
    /// Start uninstalling an optional component (`ComponentId::removable`).
    fn start_remove(&self, component: ComponentId) -> Result<(), ServiceError>;
    /// Start **Install PawnIO CPU sensors**: the PawnIO driver when it is missing or not working,
    /// then the PawnIO modules (`ComponentOperation::InstallCpuSensors`).
    fn start_install_cpu_sensors(&self) -> Result<(), ServiceError>;
    fn start_refresh_manifest(&self) -> Result<(), ServiceError>;
    /// Persist the auto-update setting (`ComponentsOverview::auto_update`).
    fn set_auto_update(&self, enabled: bool) -> Result<(), ServiceError>;
    /// Event-driven background check (service start, logon, resume): starts a manifest refresh
    /// when one is due (`ComponentsOverview::check_due`: automatic updates on, last success over
    /// an hour old) and nothing else is running. Returns whether a check was started.
    fn check_if_due(&self) -> bool;
    /// Event-driven, like [`Self::check_if_due`]: finishes a **Install PawnIO CPU sensors** that
    /// waited for a restart (`ComponentsOverview::cpu_sensors_after_restart`) once the PawnIO
    /// driver works. Runs whatever the automatic-updates switch says, because the user asked for
    /// it. Returns whether an operation was started.
    fn resume_pending_install(&self) -> bool;
    /// What happened to the saved update settings when they couldn't be read at start.
    fn settings_recovery(&self) -> Option<crate::state_file::FileRecovery> {
        None
    }
}
