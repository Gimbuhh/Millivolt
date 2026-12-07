//! Deterministic mocks for `cargo test --workspace` without GPU, driver, or service (AGENTS.md §6).

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::protocol::{ServiceError, ServiceRequest, ServiceResponse};
use crate::telemetry::{
    CpuSensorReading, CpuSensorTier, CpuStats, FrameBatch, FrameSample, FrameStats, GameInfo,
    GpuStats, GraphicsApi, MemStats, PresentMode, PresentMonStatus, TelemetrySnapshot,
    UndervoltIndicator,
};
use crate::traits::{
    Clock, CpuSensorProvider, GpuTuner, PrivilegedCpuSensorReader, ServiceClient,
    StorageAclVerifier, TdrEventSource, TelemetrySource,
};
use crate::types::{
    CurvePoint, CurveSpec, GpuSelector, MemorySpec, ReferenceCurveDocument, SafetyState,
    StockCurvePoint, StorageHealth, TdrEvent, TunerApplyResult, TunerStatus, TuningDocument,
    TuningProfile,
};

/// Controllable deterministic clock for unit tests.
#[derive(Debug)]
pub struct MockClock {
    now_ms: AtomicU64,
}

impl MockClock {
    pub fn new(initial_unix_s: u64) -> Self {
        Self {
            now_ms: AtomicU64::new(initial_unix_s.saturating_mul(1_000)),
        }
    }

    pub fn advance_secs(&self, delta: u64) {
        self.now_ms
            .fetch_add(delta.saturating_mul(1_000), Ordering::SeqCst);
    }

    pub fn advance_ms(&self, delta_ms: u64) {
        self.now_ms.fetch_add(delta_ms, Ordering::SeqCst);
    }

    pub fn set_unix_s(&self, ts: u64) {
        self.now_ms
            .store(ts.saturating_mul(1_000), Ordering::SeqCst);
    }

    pub fn set_unix_ms(&self, ts_ms: u64) {
        self.now_ms.store(ts_ms, Ordering::SeqCst);
    }
}

impl Clock for MockClock {
    fn now_unix_s(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst) / 1_000
    }

    fn now_unix_ms(&self) -> u64 {
        self.now_ms.load(Ordering::SeqCst)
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

/// Deterministic mock [`PrivilegedCpuSensorReader`] for `hw-service` unit tests.
#[derive(Debug)]
pub struct MockPrivilegedCpuReader {
    reading: Mutex<CpuSensorReading>,
}

impl Default for MockPrivilegedCpuReader {
    fn default() -> Self {
        Self::unavailable("mock PawnIO not configured")
    }
}

impl MockPrivilegedCpuReader {
    pub fn available(temp_c: f32, package_w: Option<f32>, clock_mhz: Option<u32>) -> Self {
        Self {
            reading: Mutex::new(CpuSensorReading {
                pawnio_active: true,
                status_detail: None,
                temp_c: Some(temp_c),
                package_w,
                clock_mhz,
            }),
        }
    }

    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            reading: Mutex::new(CpuSensorReading {
                pawnio_active: false,
                status_detail: Some(reason.into()),
                temp_c: None,
                package_w: None,
                clock_mhz: None,
            }),
        }
    }

    pub fn set_reading(&self, reading: CpuSensorReading) {
        *self.reading.lock().unwrap() = reading;
    }
}

impl PrivilegedCpuSensorReader for MockPrivilegedCpuReader {
    fn read_sensors(&self) -> CpuSensorReading {
        self.reading.lock().unwrap().clone()
    }
}

/// Deterministic mock [`CpuSensorProvider`] for `telemetry` and CLI unit tests (AGENTS.md §6).
#[derive(Debug)]
pub struct MockCpuSensors {
    cpu: Mutex<CpuStats>,
    mem: Mutex<MemStats>,
}

impl Default for MockCpuSensors {
    fn default() -> Self {
        Self {
            cpu: Mutex::new(CpuStats {
                name: "Mock AMD Ryzen 7 9800X3D".into(),
                temp_c: Some(58.5),
                usage_pct: Some(24.0),
                clock_mhz: Some(5225),
                package_w: Some(68.4),
                source: CpuSensorTier::Mock,
            }),
            mem: Mutex::new(MemStats {
                ram_used_mb: 14_336,
                ram_total_mb: 32_768,
            }),
        }
    }
}

impl MockCpuSensors {
    pub fn new(cpu: CpuStats, mem: MemStats) -> Self {
        Self {
            cpu: Mutex::new(cpu),
            mem: Mutex::new(mem),
        }
    }

    pub fn set_cpu(&self, cpu: CpuStats) {
        *self.cpu.lock().unwrap() = cpu;
    }

    pub fn set_mem(&self, mem: MemStats) {
        *self.mem.lock().unwrap() = mem;
    }
}

impl CpuSensorProvider for MockCpuSensors {
    fn read_cpu_stats(&self) -> CpuStats {
        self.cpu.lock().unwrap().clone()
    }

    fn read_mem_stats(&self) -> MemStats {
        *self.mem.lock().unwrap()
    }
}

/// Deterministic mock [`TelemetrySource`] for tests without GPU, PresentMon, or service (AGENTS.md §6).
#[derive(Debug)]
pub struct MockTelemetry {
    pub snapshot: TelemetrySnapshot,
    pub pending_batches: VecDeque<FrameBatch>,
    pub pm_status: PresentMonStatus,
}

impl Default for MockTelemetry {
    fn default() -> Self {
        Self {
            snapshot: TelemetrySnapshot {
                timestamp_ms: 1_700_000_000_000,
                gpu: GpuStats {
                    name: "Mock NVIDIA GeForce RTX 5070 Ti".into(),
                    temp_c: Some(61.0),
                    usage_pct: Some(96.0),
                    clock_mhz: Some(2745),
                    effective_clock_mhz: None,
                    power_w: Some(228.5),
                    fan_rpm: Some(1450),
                    fan_pct: Some(45),
                    vram_used_mb: Some(9_216),
                    vram_total_mb: Some(16_303),
                },
                cpu: CpuStats {
                    name: "Mock AMD Ryzen 7 9800X3D".into(),
                    temp_c: Some(62.0),
                    usage_pct: Some(38.5),
                    clock_mhz: Some(5225),
                    package_w: Some(74.2),
                    source: CpuSensorTier::Mock,
                },
                mem: MemStats {
                    ram_used_mb: 16_384,
                    ram_total_mb: 32_768,
                },
                game: Some(GameInfo {
                    pid: 4242,
                    exe_name: "MockGame.exe".into(),
                    graphics_api: GraphicsApi::D3d12,
                    present_mode: PresentMode::HardwareComposedIndependentFlip,
                }),
                frames: Some(FrameStats {
                    fps: 180.0,
                    frametime_ms: 5.55,
                    one_pct_low_fps: Some(142.0),
                }),
                active_profile: None,
                undervolt_indicator: Some(UndervoltIndicator::CappedMv { mv: 950 }),
                safety: SafetyState::Normal,
            },
            pending_batches: VecDeque::from([FrameBatch {
                pid: 4242,
                samples: vec![
                    FrameSample {
                        t_ms: 1000.0,
                        frametime_ms: 5.5,
                    },
                    FrameSample {
                        t_ms: 1005.5,
                        frametime_ms: 5.6,
                    },
                ],
            }]),
            pm_status: PresentMonStatus::Connected {
                api_version: "3.5.0".into(),
            },
        }
    }
}

impl TelemetrySource for MockTelemetry {
    fn poll_snapshot(&mut self) -> TelemetrySnapshot {
        self.snapshot.clone()
    }

    fn drain_frame_batches(&mut self) -> Vec<FrameBatch> {
        self.pending_batches.drain(..).collect()
    }

    fn presentmon_status(&self) -> PresentMonStatus {
        self.pm_status.clone()
    }
}
