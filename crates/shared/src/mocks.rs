//! Deterministic mocks for `cargo test --workspace` without GPU, driver, or service.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::components::{
    ComponentActivity, ComponentOperation, ComponentOutcome, ComponentState, ComponentStatus,
    ComponentsOverview, InstallPhase, ManifestSource, ManifestSummary, StagedAppInstaller,
};
use crate::protocol::{ServiceError, ServiceRequest, ServiceResponse};
use crate::telemetry::{
    CpuSensorReading, CpuSensorTier, CpuStats, FrameBatch, FrameSample, FrameStats, GameInfo,
    GpuStats, GraphicsApi, MemStats, PresentMode, PresentMonStatus, TelemetrySnapshot,
    UndervoltIndicator,
};
use crate::traits::{
    Clock, ComponentManager, CpuSensorProvider, DisplayReloadSource, GpuTuner,
    PrivilegedCpuSensorReader, ServiceClient, StorageAclVerifier, TdrEventSource, TelemetrySource,
};
use crate::types::{
    ComponentId, CurvePoint, CurveSpec, GpuSelector, MemorySpec, ReferenceCurveDocument,
    SafetyState, StockCurvePoint, StorageHealth, TdrEvent, TunerApplyResult, TunerStatus,
    TuningDocument, TuningProfile,
};

/// Controllable deterministic clock for unit tests.
#[derive(Debug)]
pub struct MockClock {
    now_ms: AtomicU64,
    awake_ms: AtomicU64,
}

impl MockClock {
    pub fn new(initial_unix_s: u64) -> Self {
        Self {
            awake_ms: AtomicU64::new(0),
            now_ms: AtomicU64::new(initial_unix_s.saturating_mul(1_000)),
        }
    }

    pub fn advance_secs(&self, delta: u64) {
        self.advance_ms(delta.saturating_mul(1_000));
    }

    pub fn advance_ms(&self, delta_ms: u64) {
        self.awake_ms.fetch_add(delta_ms, Ordering::SeqCst);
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
    fn awake_ms(&self) -> Option<u64> {
        Some(self.awake_ms.load(Ordering::SeqCst))
    }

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
    next_reset_leaves_tuned: bool,
    /// Status calls that fail before reads work again (a driver still starting).
    failing_status_calls: u32,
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
                next_reset_leaves_tuned: false,
                failing_status_calls: 0,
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

    /// The next reset exits cleanly, but the read-back still shows the tuned curve.
    pub fn set_next_reset_leaves_tuned(&self) {
        self.inner.lock().unwrap().next_reset_leaves_tuned = true;
    }

    /// The next `count` status calls fail.
    pub fn fail_next_status_calls(&self, count: u32) {
        self.inner.lock().unwrap().failing_status_calls = count;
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
        CurveSpec::AdaptiveV1 { max_mv, .. } | CurveSpec::Custom { max_mv, .. } => {
            (Some(*max_mv), MemorySpec::Stock)
        }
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
        if guard.failing_status_calls > 0 {
            guard.failing_status_calls -= 1;
            return Err(ServiceError::TunerFailed {
                message: "mock: the driver is not ready".into(),
            });
        }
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

    fn apply_adaptive(
        &self,
        profile: &TuningProfile,
        reference: &ReferenceCurveDocument,
    ) -> Result<TunerApplyResult, ServiceError> {
        let applied = crate::adaptive::generate(reference, profile).map_err(|e| {
            ServiceError::Validation {
                message: e.to_string(),
            }
        })?;
        let mut result = self.apply(profile)?;
        if result.readback_matched {
            self.inner.lock().unwrap().current_doc = applied.clone();
            result.verified_status = TunerStatus::from_document(profile.gpu, applied.clone());
        }
        result.applied_tuning = applied;
        Ok(result)
    }

    fn reset_to_stock(&self, gpu: GpuSelector) -> Result<TunerStatus, ServiceError> {
        let mut guard = self.inner.lock().unwrap();
        guard.calls.push(MockTunerCall::ResetToStock(gpu));
        if let Some(err) = guard.next_reset_error.take() {
            return Err(err);
        }
        if !std::mem::take(&mut guard.next_reset_leaves_tuned) {
            guard.current_doc = stock_doc();
        }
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
    monitoring_error: Mutex<Option<String>>,
    recover_ok: Mutex<bool>,
}

impl MockTdrEvents {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, event: TdrEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(event);
    }

    /// Script a driver-reset monitoring error (and whether `try_recover` should succeed).
    pub fn set_monitoring_error(&self, error: Option<String>, recover_ok: bool) {
        *self
            .monitoring_error
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = error;
        *self.recover_ok.lock().unwrap_or_else(|e| e.into_inner()) = recover_ok;
    }
}

impl TdrEventSource for MockTdrEvents {
    fn drain_events(&self) -> Vec<TdrEvent> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    fn monitoring_error(&self) -> Option<String> {
        self.monitoring_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn try_recover(&self) -> Result<(), String> {
        let ok = *self.recover_ok.lock().unwrap_or_else(|e| e.into_inner());
        let mut err = self
            .monitoring_error
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if ok {
            *err = None;
            Ok(())
        } else {
            Err(err
                .clone()
                .unwrap_or_else(|| "monitoring recovery failed".into()))
        }
    }
}

/// Scripted [`DisplayReloadSource`]: each [`MockDisplayReloads::push`] is one reload.
#[derive(Debug, Default)]
pub struct MockDisplayReloads {
    pending: Mutex<u32>,
}

impl MockDisplayReloads {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self) {
        *self.pending.lock().unwrap() += 1;
    }
}

impl DisplayReloadSource for MockDisplayReloads {
    fn drain_reloads(&self) -> u32 {
        std::mem::take(&mut *self.pending.lock().unwrap())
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

/// Deterministic mock [`CpuSensorProvider`] for `telemetry` and CLI unit tests.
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

/// Deterministic mock [`TelemetrySource`] for tests without GPU, PresentMon, or service.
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
                    virtual_display: false,
                }),
                frames: Some(FrameStats {
                    fps: 180.0,
                    frametime_ms: 5.55,
                    one_pct_low_fps: Some(142.0),
                }),
                active_profile: None,
                undervolt_indicator: Some(UndervoltIndicator::CappedMv { mv: 950 }),
                safety: SafetyState::Normal,
                capture: None,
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

// ---------------------------------------------------------------------------
// MockComponentManager
// ---------------------------------------------------------------------------

/// Recorded call made against [`MockComponentManager`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MockComponentCall {
    Install(ComponentId),
    Rollback(ComponentId),
    Remove(ComponentId),
    InstallCpuSensors,
    RefreshManifest,
    SetAutoUpdate(bool),
    CheckIfDue,
    ResumePendingInstall,
}

#[derive(Debug)]
struct MockComponentInner {
    overview: ComponentsOverview,
    remaining_phases: Vec<InstallPhase>,
    fail_next: Option<String>,
    reboot_on_next: bool,
    calls: Vec<MockComponentCall>,
    now_unix_s: u64,
}

/// Deterministic Component Manager mock. Operations advance one phase per [`Self::advance`]
/// call (the desktop mock bridge calls it on every `GetState`), or finish synchronously when
/// built with [`Self::instant`].
#[derive(Debug)]
pub struct MockComponentManager {
    inner: Mutex<MockComponentInner>,
    instant: bool,
}

impl Default for MockComponentManager {
    fn default() -> Self {
        Self::new()
    }
}

const MOCK_INSTALL_PHASES: [InstallPhase; 6] = [
    InstallPhase::Downloading,
    InstallPhase::Verifying,
    InstallPhase::StoppingDependants,
    InstallPhase::Installing,
    InstallPhase::SmokeTest,
    InstallPhase::Finalizing,
];

fn mock_status(
    id: ComponentId,
    installed: Option<&str>,
    vetted: Option<&str>,
    state: ComponentState,
    rollback: Option<&str>,
    bytes: Option<u64>,
) -> ComponentStatus {
    ComponentStatus {
        id,
        installed_version: installed.map(str::to_string),
        vetted_version: vetted.map(str::to_string),
        state,
        rollback_version: rollback.map(str::to_string),
        download_bytes: bytes,
    }
}

impl MockComponentManager {
    /// A representative machine: a Millivolt update and a PresentMon update waiting, tuner up to date, PawnIO
    /// not installed, Stream Deck plugin reserved for 1.1.0.
    pub fn new() -> Self {
        let components = vec![
            mock_status(
                ComponentId::MillivoltApp,
                Some("0.1.0"),
                Some("0.2.0"),
                ComponentState::UpdateAvailable,
                None,
                Some(14_200_000),
            ),
            mock_status(
                ComponentId::SimpleNvidiaUndervolt,
                Some("1.0.10"),
                Some("1.0.10"),
                ComponentState::UpToDate,
                None,
                Some(8_091_648),
            ),
            mock_status(
                ComponentId::PresentMonService,
                Some("2.6.0"),
                Some("2.6.1"),
                ComponentState::UpdateAvailable,
                None,
                Some(169_701_376),
            ),
            mock_status(
                ComponentId::PawnIoDriver,
                None,
                Some("2.2.0"),
                ComponentState::NotInstalled,
                None,
                Some(3_410_960),
            ),
            mock_status(
                ComponentId::PawnIoModules,
                None,
                Some("0.2.12"),
                ComponentState::NotInstalled,
                None,
                Some(83_556),
            ),
            mock_status(
                ComponentId::StreamDeckPlugin,
                None,
                None,
                ComponentState::ManagedByDesktop,
                None,
                None,
            ),
        ];
        Self {
            inner: Mutex::new(MockComponentInner {
                overview: ComponentsOverview {
                    service_version: "0.1.0-mock".into(),
                    manifest: Some(ManifestSummary {
                        manifest_version: 1,
                        published_at: "2026-12-10T00:00:00Z".into(),
                        source: ManifestSource::Bundled,
                        signing_key_is_dev: true,
                    }),
                    manifest_error: None,
                    components,
                    activity: None,
                    last_outcome: None,
                    pending_reboot: false,
                    staged_app_installer: None,
                    auto_update: true,
                    last_checked_unix_s: None,
                    cpu_sensors_after_restart: false,
                },
                remaining_phases: Vec::new(),
                fail_next: None,
                reboot_on_next: false,
                calls: Vec::new(),
                now_unix_s: 1_765_324_800,
            }),
            instant: false,
        }
    }

    /// Operations complete inside `start_*` (unit tests).
    pub fn instant() -> Self {
        Self {
            instant: true,
            ..Self::new()
        }
    }

    /// The next operation fails with `message` and leaves the component unchanged.
    pub fn fail_next(&self, message: impl Into<String>) {
        self.inner.lock().unwrap().fail_next = Some(message.into());
    }

    /// The next successful install reports that a reboot is required.
    pub fn reboot_on_next(&self) {
        self.inner.lock().unwrap().reboot_on_next = true;
    }

    /// Windows restarted: a requested reboot is no longer outstanding.
    pub fn simulate_restart(&self) {
        self.inner.lock().unwrap().overview.pending_reboot = false;
    }

    /// Set the status row of one component.
    pub fn set_status(&self, status: ComponentStatus) {
        let mut g = self.inner.lock().unwrap();
        if let Some(row) = g.overview.components.iter_mut().find(|c| c.id == status.id) {
            *row = status;
        }
    }

    pub fn calls(&self) -> Vec<MockComponentCall> {
        self.inner.lock().unwrap().calls.clone()
    }

    /// Advance the running operation by one phase; finishes it after the last phase.
    pub fn advance(&self) {
        let mut g = self.inner.lock().unwrap();
        Self::advance_locked(&mut g);
    }

    fn advance_locked(g: &mut MockComponentInner) {
        if g.overview.activity.is_none() {
            return;
        }
        g.now_unix_s += 1;
        if !g.remaining_phases.is_empty() {
            let phase = g.remaining_phases.remove(0);
            if let Some(a) = g.overview.activity.as_mut() {
                a.phase = phase;
                if let Some(total) = a.bytes_total {
                    a.bytes_done = if phase == InstallPhase::Downloading {
                        total / 2
                    } else {
                        total
                    };
                }
            }
            return;
        }
        let Some(activity) = g.overview.activity.take() else {
            return;
        };
        let failure = g.fail_next.take();
        let success = failure.is_none();
        let reboot = success && std::mem::take(&mut g.reboot_on_next);
        let message = match (&failure, activity.operation, activity.component) {
            (Some(msg), _, _) => msg.clone(),
            (None, ComponentOperation::RefreshManifest, _) => "Manifest is up to date".into(),
            (None, ComponentOperation::InstallCpuSensors, component) => {
                // The driver step runs only when it starts there (not when resuming after a
                // restart); a restart request leaves the modules waiting.
                let mut installed = Vec::new();
                let mut parts = if component == Some(ComponentId::PawnIoDriver) {
                    vec![ComponentId::PawnIoDriver]
                } else {
                    Vec::new()
                };
                if !reboot {
                    parts.push(ComponentId::PawnIoModules);
                }
                for id in parts {
                    if let Some(row) = g.overview.components.iter_mut().find(|c| c.id == id) {
                        row.installed_version = row.vetted_version.clone();
                        row.state = ComponentState::UpToDate;
                        installed.push(format!(
                            "Installed {} {}",
                            id.display_name(),
                            row.installed_version.clone().unwrap_or_default()
                        ));
                    }
                }
                g.overview.cpu_sensors_after_restart = reboot;
                if reboot {
                    installed.push("the CPU sensor modules install after the restart".into());
                }
                installed.join("; ")
            }
            (None, op, Some(id)) => {
                let row = g.overview.components.iter_mut().find(|c| c.id == id);
                let mut text = String::new();
                if let Some(row) = row {
                    match op {
                        ComponentOperation::Install if id == ComponentId::MillivoltApp => {
                            let version = row.vetted_version.clone().unwrap_or_default();
                            g.overview.staged_app_installer = Some(StagedAppInstaller {
                                version: version.clone(),
                                path: format!(
                                    r"C:\ProgramData\Millivolt\downloads\millivolt-app\{version}\Millivolt-Setup.exe"
                                ),
                                sha256: "0".repeat(64),
                                authenticode_publisher: None,
                            });
                            text = format!("Millivolt v{version} is ready to install");
                        }
                        ComponentOperation::Install => {
                            row.rollback_version = row.installed_version.clone();
                            row.installed_version = row.vetted_version.clone();
                            row.state = ComponentState::UpToDate;
                            text = format!(
                                "Installed {} {}",
                                id.display_name(),
                                row.installed_version.clone().unwrap_or_default()
                            );
                        }
                        ComponentOperation::Rollback => {
                            let previous = row.rollback_version.take();
                            row.installed_version = previous;
                            row.state = ComponentState::UpdateAvailable;
                            text = format!("Rolled back {}", id.display_name());
                        }
                        ComponentOperation::Remove => {
                            row.installed_version = None;
                            row.rollback_version = None;
                            row.state = ComponentState::NotInstalled;
                            text = format!("Removed {}", id.display_name());
                        }
                        ComponentOperation::RefreshManifest
                        | ComponentOperation::InstallCpuSensors => {}
                    }
                }
                text
            }
            (None, _, None) => String::new(),
        };
        if reboot {
            g.overview.pending_reboot = true;
        }
        if success && activity.operation == ComponentOperation::RefreshManifest {
            g.overview.last_checked_unix_s = Some(g.now_unix_s);
        }
        g.overview.last_outcome = Some(ComponentOutcome {
            operation: activity.operation,
            component: if activity.operation == ComponentOperation::InstallCpuSensors {
                Some(ComponentId::PawnIoModules)
            } else {
                activity.component
            },
            success,
            message,
            finished_at_unix_s: g.now_unix_s,
        });
    }

    fn start(
        &self,
        operation: ComponentOperation,
        component: Option<ComponentId>,
        call: MockComponentCall,
    ) -> Result<(), ServiceError> {
        let mut g = self.inner.lock().unwrap();
        g.calls.push(call);
        if g.overview.activity.is_some() {
            return Err(ServiceError::ComponentBusy);
        }
        if let Some(id) = component {
            if !id.service_managed() {
                return Err(ServiceError::ComponentNotServiceManaged { component: id });
            }
            let row = g.overview.components.iter().find(|c| c.id == id);
            if operation == ComponentOperation::Rollback
                && row.is_none_or(|r| r.rollback_version.is_none())
            {
                return Err(ServiceError::ComponentFailed {
                    message: format!("no previous {} version is kept", id.display_name()),
                });
            }
            if operation == ComponentOperation::Remove {
                if !id.removable() {
                    return Err(ServiceError::ComponentFailed {
                        message: format!("{} can't be removed", id.display_name()),
                    });
                }
                if row.is_none_or(|r| r.installed_version.is_none()) {
                    return Err(ServiceError::ComponentFailed {
                        message: format!("{} is not installed", id.display_name()),
                    });
                }
            }
        }
        let bytes_total = component.and_then(|id| {
            g.overview
                .components
                .iter()
                .find(|c| c.id == id)
                .and_then(|c| c.download_bytes)
        });
        let first = match operation {
            ComponentOperation::RefreshManifest => InstallPhase::FetchingManifest,
            ComponentOperation::Rollback => InstallPhase::RollingBack,
            ComponentOperation::Remove => InstallPhase::Removing,
            ComponentOperation::Install | ComponentOperation::InstallCpuSensors => {
                InstallPhase::Downloading
            }
        };
        g.remaining_phases = match operation {
            ComponentOperation::Install | ComponentOperation::InstallCpuSensors => {
                MOCK_INSTALL_PHASES[1..].to_vec()
            }
            _ => vec![InstallPhase::Finalizing],
        };
        g.overview.activity = Some(ComponentActivity {
            operation,
            component,
            phase: first,
            bytes_done: 0,
            bytes_total: if matches!(
                operation,
                ComponentOperation::Install | ComponentOperation::InstallCpuSensors
            ) {
                bytes_total
            } else {
                None
            },
            started_at_unix_s: g.now_unix_s,
        });
        if self.instant {
            while g.overview.activity.is_some() {
                Self::advance_locked(&mut g);
            }
        }
        Ok(())
    }
}

impl ComponentManager for MockComponentManager {
    fn overview(&self) -> ComponentsOverview {
        self.inner.lock().unwrap().overview.clone()
    }

    fn activity(&self) -> Option<ComponentActivity> {
        self.inner.lock().unwrap().overview.activity.clone()
    }

    fn pending_reboot(&self) -> bool {
        self.inner.lock().unwrap().overview.pending_reboot
    }

    fn start_install(&self, component: ComponentId) -> Result<(), ServiceError> {
        self.start(
            ComponentOperation::Install,
            Some(component),
            MockComponentCall::Install(component),
        )
    }

    fn start_rollback(&self, component: ComponentId) -> Result<(), ServiceError> {
        self.start(
            ComponentOperation::Rollback,
            Some(component),
            MockComponentCall::Rollback(component),
        )
    }

    fn start_remove(&self, component: ComponentId) -> Result<(), ServiceError> {
        self.start(
            ComponentOperation::Remove,
            Some(component),
            MockComponentCall::Remove(component),
        )
    }

    fn start_install_cpu_sensors(&self) -> Result<(), ServiceError> {
        self.start(
            ComponentOperation::InstallCpuSensors,
            Some(ComponentId::PawnIoDriver),
            MockComponentCall::InstallCpuSensors,
        )
    }

    fn start_refresh_manifest(&self) -> Result<(), ServiceError> {
        self.start(
            ComponentOperation::RefreshManifest,
            None,
            MockComponentCall::RefreshManifest,
        )
    }

    fn set_auto_update(&self, enabled: bool) -> Result<(), ServiceError> {
        let mut g = self.inner.lock().unwrap();
        g.calls.push(MockComponentCall::SetAutoUpdate(enabled));
        g.overview.auto_update = enabled;
        Ok(())
    }

    fn check_if_due(&self) -> bool {
        let due = {
            let mut g = self.inner.lock().unwrap();
            g.calls.push(MockComponentCall::CheckIfDue);
            g.overview.activity.is_none() && g.overview.check_due(g.now_unix_s)
        };
        due && self
            .start(
                ComponentOperation::RefreshManifest,
                None,
                MockComponentCall::RefreshManifest,
            )
            .is_ok()
    }

    /// A simulated restart is [`Self::simulate_restart`]; after it, the waiting modules install.
    fn resume_pending_install(&self) -> bool {
        let due = {
            let mut g = self.inner.lock().unwrap();
            g.calls.push(MockComponentCall::ResumePendingInstall);
            g.overview.activity.is_none()
                && g.overview.cpu_sensors_after_restart
                && !g.overview.pending_reboot
        };
        due && self
            .start(
                ComponentOperation::InstallCpuSensors,
                Some(ComponentId::PawnIoModules),
                MockComponentCall::InstallCpuSensors,
            )
            .is_ok()
    }
}
