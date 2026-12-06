//! Core traits with deterministic mock implementations (AGENTS.md §6).

use crate::protocol::{ServiceError, ServiceRequest, ServiceResponse};
use crate::types::{
    GpuSelector, ReferenceCurveDocument, StorageHealth, TdrEvent, TunerApplyResult, TunerStatus,
    TuningProfile,
};

/// Monotonic/wall clock abstraction so all time-dependent logic can be unit-tested (AGENTS.md §10.B).
pub trait Clock: Send + Sync {
    /// Current UNIX timestamp in whole seconds.
    fn now_unix_s(&self) -> u64;
}

/// Real wall-clock implementation backed by `std::time::SystemTime`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix_s(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// GPU tuner sidecar interface implemented by `crates/tuner` and `MockTuner`.
pub trait GpuTuner: Send + Sync {
    fn status(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError>;
    fn apply(&self, profile: &TuningProfile) -> Result<TunerApplyResult, ServiceError>;
    fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError>;
    fn capture_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError>;
    fn cleanup_legacy_logon_task(&self) -> Result<bool, ServiceError>;
}

/// Protected storage ACL verifier (`%ProgramData%\Millivolt\`, AGENTS.md §4.C).
pub trait StorageAclVerifier: Send + Sync {
    fn verify_storage_health(&self) -> StorageHealth;
}

/// Source of display-driver reset / TDR events (§5.C, §9 O-5).
pub trait TdrEventSource: Send + Sync {
    /// Drain any pending TDR events observed since the last call.
    fn drain_events(&self) -> Vec<TdrEvent>;
}

/// Client transport for communicating with `millivolt-hw-service`.
pub trait ServiceClient: Send + Sync {
    fn send(&mut self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError>;
}
