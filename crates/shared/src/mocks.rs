//! Deterministic mocks for `cargo test --workspace` without GPU, driver, or service (AGENTS.md §6).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::protocol::{ServiceError, ServiceRequest, ServiceResponse};
use crate::traits::{Clock, GpuTuner, ServiceClient, StorageAclVerifier, TdrEventSource};
use crate::types::{
    CurvePoint, CurveSpec, GpuSelector, MemorySpec, ReferenceCurveDocument, StockCurvePoint,
    StorageHealth, TdrEvent, TunerApplyResult, TunerStatus, TuningDocument, TuningProfile,
};

/// Controllable deterministic clock for unit tests.
#[derive(Debug)]
pub struct MockClock {
    now_s: AtomicU64,
}

impl MockClock {
    pub fn new(initial_unix_s: u64) -> Self {
        Self {
            now_s: AtomicU64::new(initial_unix_s),
        }
    }

    pub fn advance_secs(&self, delta: u64) {
        self.now_s.fetch_add(delta, Ordering::SeqCst);
    }

    pub fn set_unix_s(&self, ts: u64) {
        self.now_s.store(ts, Ordering::SeqCst);
    }
}

impl Clock for MockClock {
    fn now_unix_s(&self) -> u64 {
        self.now_s.load(Ordering::SeqCst)
    }
}

/// Recorded call made against [`MockTuner`].
#[derive(Clone, Debug, PartialEq)]
pub enum MockTunerCall {
    Status(GpuSelector),
    Apply(TuningProfile),
    ResetToStock(GpuSelector),
    CaptureReferenceCurve(GpuSelector),
    CleanupLegacyLogonTask,
}

#[derive(Debug)]
struct MockTunerInner {
    calls: Vec<MockTunerCall>,
    current_doc: TuningDocument,
    next_apply_error: Option<ServiceError>,
    next_apply_mismatch: Option<String>,
    next_reset_error: Option<ServiceError>,
    legacy_task_present: bool,
}

/// Deterministic mock GPU tuner for testing state machines and CLI without an NVIDIA GPU.
#[derive(Debug)]
pub struct MockTuner {
    inner: Mutex<MockTunerInner>,
}

impl Default for MockTuner {
    fn default() -> Self {
        Self::new()
    }
}

impl MockTuner {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MockTunerInner {
                calls: Vec::new(),
                current_doc: stock_doc(),
                next_apply_error: None,
                next_apply_mismatch: None,
                next_reset_error: None,
                legacy_task_present: false,
            }),
        }
    }

    pub fn set_next_apply_error(&self, err: ServiceError) {
        self.inner.lock().unwrap().next_apply_error = Some(err);
    }

    pub fn set_next_apply_mismatch(&self, detail: impl Into<String>) {
        self.inner.lock().unwrap().next_apply_mismatch = Some(detail.into());
    }

    pub fn set_next_reset_error(&self, err: ServiceError) {
        self.inner.lock().unwrap().next_reset_error = Some(err);
    }

    pub fn set_legacy_task_present(&self, present: bool) {
        self.inner.lock().unwrap().legacy_task_present = present;
    }

    pub fn calls(&self) -> Vec<MockTunerCall> {
        self.inner.lock().unwrap().calls.clone()
    }

    pub fn clear_calls(&self) {
        self.inner.lock().unwrap().calls.clear();
    }
}

fn stock_doc() -> TuningDocument {
    TuningDocument {
        doc_type: Some("tuning".into()),
        format_version: Some(1),
        app_version: Some("1.0.10-mock".into()),
        saved_at: Some("2026-12-06 00:00".into()),
        gpu_name: Some("Mock NVIDIA GeForce RTX 5070 Ti".into()),
        gpu_pci_ids: Some("2C0510DE-00000000-000000A1-00002C05".into()),
        memory_offset: 0,
        curve: Vec::new(),
    }
}

fn doc_for_profile(profile: &TuningProfile) -> TuningDocument {
    let mut doc = stock_doc();
    let (mv_opt, preset_mem) = match &profile.curve {
        CurveSpec::Stock => (None, MemorySpec::Stock),
        CurveSpec::Preset { preset_id } => {
            let def = preset_id.definition();
            (Some(def.max_mv), def.memory)
        }
        CurveSpec::Custom { max_mv, .. } => (Some(*max_mv), MemorySpec::Stock),
    };
    if let Some(mv) = mv_opt {
        doc.curve.push(CurvePoint {
            mv,
            offset: -15,
            mhz: Some(2650),
        });
    }
    let effective_mem = match profile.memory {
        MemorySpec::Stock => preset_mem,
        other => other,
    };
    doc.memory_offset = match effective_mem {
        MemorySpec::Stock => 0,
        MemorySpec::OffsetMhz(delta) => delta,
        MemorySpec::OffsetPct(pct) => (14_000.0 * pct / 100.0).round() as i32,
    };
    doc
}

impl GpuTuner for MockTuner {
    fn status(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::Status(gpu));
        Ok(TunerStatus::from_document(gpu, guard.current_doc.clone()))
    }

    fn apply(&self, profile: &TuningProfile) -> Result<TunerApplyResult, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::Apply(profile.clone()));
        if let Some(err) = guard.next_apply_error.take() {
            return Err(err);
        }
        let applied = doc_for_profile(profile);
        if let Some(detail) = guard.next_apply_mismatch.take() {
            let verified_status = TunerStatus::from_document(profile.gpu, stock_doc());
            return Ok(TunerApplyResult {
                applied_tuning: applied,
                verified_status,
                readback_matched: false,
                mismatch_detail: Some(detail),
            });
        }
        guard.current_doc = applied.clone();
        let verified_status = TunerStatus::from_document(profile.gpu, applied.clone());
        Ok(TunerApplyResult {
            applied_tuning: applied,
            verified_status,
            readback_matched: true,
            mismatch_detail: None,
        })
    }

    fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::ResetToStock(gpu));
        if let Some(err) = guard.next_reset_error.take() {
            return Err(err);
        }
        guard.current_doc = stock_doc();
        Ok(TunerStatus::from_document(gpu, guard.current_doc.clone()))
    }

    fn capture_reference_curve(
        &self,
        gpu: GpuSelector,
    ) -> Result<ReferenceCurveDocument, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::CaptureReferenceCurve(gpu));
        Ok(ReferenceCurveDocument {
            doc_type: Some("referenceCurve".into()),
            format_version: Some(1),
            app_version: Some("1.0.10-mock".into()),
            saved_at: Some("2026-12-06 00:00".into()),
            gpu_name: Some("Mock NVIDIA GeForce RTX 5070 Ti".into()),
            gpu_pci_ids: Some("2C0510DE-00000000-000000A1-00002C05".into()),
            temp_c: Some(32),
            curve: vec![
                StockCurvePoint { mv: 800, mhz: 1875 },
                StockCurvePoint { mv: 925, mhz: 2550 },
                StockCurvePoint { mv: 950, mhz: 2640 },
                StockCurvePoint {
                    mv: 1150,
                    mhz: 2950,
                },
            ],
        })
    }

    fn cleanup_legacy_logon_task(&self) -> Result<bool, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::CleanupLegacyLogonTask);
        let was_present = guard.legacy_task_present;
        guard.legacy_task_present = false;
        Ok(was_present)
    }
}

/// Deterministic mock ACL verifier.
#[derive(Debug)]
pub struct MockAclVerifier {
    health: Mutex<StorageHealth>,
}

impl Default for MockAclVerifier {
    fn default() -> Self {
        Self::healthy()
    }
}

impl MockAclVerifier {
    pub fn healthy() -> Self {
        Self {
            health: Mutex::new(StorageHealth::Healthy),
        }
    }

    pub fn insecure(reason: impl Into<String>) -> Self {
        Self {
            health: Mutex::new(StorageHealth::Insecure {
                reason: reason.into(),
            }),
        }
    }

    pub fn set(&self, health: StorageHealth) {
        *self.health.lock().unwrap() = health;
    }
}

impl StorageAclVerifier for MockAclVerifier {
    fn verify_storage_health(&self) -> StorageHealth {
        self.health.lock().unwrap().clone()
    }
}

/// Deterministic mock TDR event queue.
#[derive(Debug, Default)]
pub struct MockTdrEvents {
    events: Mutex<VecDeque<TdrEvent>>,
}

impl MockTdrEvents {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, event: TdrEvent) {
        self.events.lock().unwrap().push_back(event);
    }
}

impl TdrEventSource for MockTdrEvents {
    fn drain_events(&self) -> Vec<TdrEvent> {
        self.events.lock().unwrap().drain(..).collect()
    }
}

/// Deterministic scripted [`ServiceClient`] for CLI unit tests.
#[derive(Debug, Default)]
pub struct MockServiceClient {
    pub sent: Vec<ServiceRequest>,
    pub responses: VecDeque<Result<ServiceResponse, ServiceError>>,
}

impl MockServiceClient {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_response(&mut self, resp: Result<ServiceResponse, ServiceError>) {
        self.responses.push_back(resp);
    }
}

impl ServiceClient for MockServiceClient {
    fn send(&mut self, request: ServiceRequest) -> Result<ServiceResponse, ServiceError> {
        self.sent.push(request);
        self.responses.pop_front().unwrap_or_else(|| {
            Err(ServiceError::Internal {
                message: "MockServiceClient had no scripted response".into(),
            })
        })
    }
}
