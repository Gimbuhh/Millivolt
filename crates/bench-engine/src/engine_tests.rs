//! Deterministic engine tests: a virtual clock drives mock telemetry, frames, the mock service
//! and the mock workload, so whole queues run in milliseconds without a GPU.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use millivolt_shared::{
    AutoApplySettings, CpuStats, FrameStats, GameInfo, GpuStats, GraphicsApi, MemStats,
    PresentMode, RegressionFlag, SafeModeReason, SessionStatus, StorageHealth, StressCycle,
    StressDefinition, StressFailure, StressLoad, StressStatus,
};

use super::*;

const BOOT: u64 = 1_796_000_000;
const GAME_PID: u32 = 777;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Src {
    External,
    Workload,
}

type Hook = Box<dyn FnMut(&BenchProgress, &mut World) + Send>;

struct World {
    now_ms: u64,
    boot_time: u64,
    scheduled: Vec<(u64, Src, BenchEvent)>,
    next_telemetry_ms: u64,
    game_running: bool,
    /// The game is still running but sends no frames (a hung graphics device).
    game_hung: bool,
    /// The game is on a virtual display, with frames from the service's own capture.
    virtual_display: bool,
    gpu_usage_idle: f32,
    state: ServiceState,
    applied: TuningProfile,
    /// Log of service calls: "apply:<id>:<mode>", "reset", "capture-ref", "verify".
    calls: Vec<String>,
    /// FPS per profile id (default 100).
    fps: HashMap<String, f64>,
    /// GPU W per profile id (default 250).
    power: HashMap<String, f32>,
    /// Bandwidth load GB/s gained per MHz of memory offset (Stock memory: 900 GB/s).
    bandwidth_per_mhz: f64,
    /// Workload Measure count per profile id.
    workload_measures: HashMap<String, u32>,
    /// (profile id, measure number) → what goes wrong.
    workload_script: HashMap<(String, u32), WorkloadFault>,
    /// Verify answers to pop (true = matched); empty = matched.
    verify_script: HashMap<String, Vec<bool>>,
    fail_next_state: bool,
    /// The next apply leaves the card unconfirmed, as a read-back mismatch does.
    mismatch_next_apply: bool,
    /// Driver reset during the Nth Mode A capture / workload measure of a profile.
    driver_reset_on: Option<(String, u32)>,
    crash_answer: bool,
    hooks: Vec<Hook>,
    published: Vec<BenchProgress>,
    workload_running: bool,
    legacy_workload: bool,
    /// The card warms 0.1 °C a second for this long after each workload start, reaching 60 °C.
    warm_up_ms: Option<u64>,
    workload_started_ms: u64,
    /// When `Some`, `check_driver_recovery_protection` fails with this reason (Decision 5).
    recovery_protection_error: Option<String>,
}

#[derive(Clone, Copy, Debug)]
enum WorkloadFault {
    DeviceLost,
    /// A frame ran past the workload's frame timeout (no device loss, no driver reset).
    Stalled,
    BadChecksum,
    EarlyFinish,
    Exit,
}

impl WorkloadFault {
    /// The workload's last event for a fault that ends it.
    fn event(self) -> Option<WorkloadEvent> {
        match self {
            Self::DeviceLost => Some(WorkloadEvent::DeviceLost {
                reason: "Lost".into(),
            }),
            Self::Stalled => Some(WorkloadEvent::Stalled {
                reason: "The GPU stopped responding for 5 s.".into(),
            }),
            _ => None,
        }
    }
}

impl World {
    fn new() -> Self {
        Self {
            now_ms: (BOOT + 3_600) * 1_000,
            boot_time: BOOT,
            scheduled: Vec::new(),
            next_telemetry_ms: 0,
            game_running: false,
            game_hung: false,
            virtual_display: false,
            gpu_usage_idle: 2.0,
            state: ServiceState {
                active_tuning: ActiveTuningState::Stock,
                daily_profile: None,
                auto_apply: AutoApplySettings::default(),
                safety: SafetyState::Normal,
                storage: StorageHealth::Healthy,
                unclean_stops_24h: 0,
                driver_resets_24h: 0,
                pending_reboot: false,
                component_activity: None,
                last_driver_reset_unix_s: None,
                previous_boot_clean: Some(true),
                reference_curve_stored: true,
                daily_incidents: None,
                session_profile: None,
                daily_paused: false,
                daily_paused_by_reset: false,
                file_recovery: Vec::new(),
                tuning_revision: 1,
                tdr_monitoring_error: None,
            },
            applied: stock_profile(),
            calls: Vec::new(),
            fps: HashMap::new(),
            power: HashMap::new(),
            bandwidth_per_mhz: 0.0,
            workload_measures: HashMap::new(),
            workload_script: HashMap::new(),
            verify_script: HashMap::new(),
            fail_next_state: false,
            mismatch_next_apply: false,
            driver_reset_on: None,
            crash_answer: false,
            hooks: Vec::new(),
            published: Vec::new(),
            workload_running: false,
            legacy_workload: false,
            warm_up_ms: None,
            workload_started_ms: 0,
            recovery_protection_error: None,
        }
    }

    fn temp_c(&self) -> f32 {
        let since = self.now_ms.saturating_sub(self.workload_started_ms);
        match self.warm_up_ms {
            Some(ms) if self.workload_running => 60.0 - ms.saturating_sub(since) as f32 / 10_000.0,
            _ => 60.0,
        }
    }

    fn fps_of(&self, id: &str) -> f64 {
        *self.fps.get(id).unwrap_or(&100.0)
    }

    fn schedule(&mut self, at: u64, src: Src, ev: BenchEvent) {
        self.scheduled.push((at, src, ev));
    }

    fn telemetry(&self) -> TelemetrySnapshot {
        let id = self.applied.id.as_str();
        let busy = self.game_running || self.workload_running;
        TelemetrySnapshot {
            timestamp_ms: self.now_ms,
            gpu: GpuStats {
                name: "Mock RTX".into(),
                temp_c: Some(self.temp_c()),
                usage_pct: Some(if busy { 97.0 } else { self.gpu_usage_idle }),
                clock_mhz: Some(2_700),
                effective_clock_mhz: None,
                power_w: Some(*self.power.get(id).unwrap_or(&250.0)),
                fan_rpm: Some(1_500),
                fan_pct: Some(45),
                vram_used_mb: None,
                vram_total_mb: None,
            },
            cpu: CpuStats::default(),
            mem: MemStats::default(),
            game: self.game_running.then(|| GameInfo {
                pid: GAME_PID,
                exe_name: "Game.exe".into(),
                graphics_api: GraphicsApi::D3d12,
                present_mode: PresentMode::HardwareIndependentFlip,
                virtual_display: self.virtual_display,
            }),
            frames: self.game_running.then(|| FrameStats {
                fps: self.fps_of(id) as f32,
                frametime_ms: (1_000.0 / self.fps_of(id)) as f32,
                one_pct_low_fps: None,
            }),
            active_profile: None,
            undervolt_indicator: None,
            safety: SafetyState::Normal,
            capture: None,
        }
    }

    fn frames_for(&self, ms: u64) -> Vec<FrameSample> {
        let ft = 1_000.0 / self.fps_of(self.applied.id.as_str());
        let n = (ms as f64 / ft).round() as usize;
        (0..n)
            .map(|i| FrameSample {
                t_ms: self.now_ms as f64 + i as f64 * ft,
                frametime_ms: ft as f32,
            })
            .collect()
    }
}

impl World {
    /// The mock workload's answer to `Stress`: the one-minute cycle with frames, a passing
    /// check every 5 s (unless scripted otherwise) and `Finished`.
    fn schedule_stress(&mut self, duration_ms: u64, bandwidth_ms: u64, cycle: StressCycle) {
        let id = self.applied.id.to_string();
        let n = {
            let c = self.workload_measures.entry(id.clone()).or_insert(0);
            *c += 1;
            *c
        };
        let fault = self.workload_script.get(&(id.clone(), n)).copied();
        if self.driver_reset_on == Some((id, n)) {
            self.state.last_driver_reset_unix_s = Some(self.now_ms / 1_000 + 2);
        }
        let t0 = self.now_ms;
        if matches!(fault, Some(WorkloadFault::EarlyFinish)) {
            self.schedule(
                t0 + 5000,
                Src::Workload,
                BenchEvent::Workload(WorkloadEvent::Checksum { phase: 1, ok: true }),
            );
            self.schedule(
                t0 + 5001,
                Src::Workload,
                BenchEvent::Workload(WorkloadEvent::Finished),
            );
            return;
        }
        let fault_at = t0 + duration_ms / 2;
        let mut t = 0u64;
        while t < duration_ms {
            let at = t0 + t;
            if fault.is_some() && at >= fault_at {
                break;
            }
            let (load, into) = cycle.at(t);
            let into = u64::from(into);
            if into == 0 {
                self.schedule(
                    at,
                    Src::Workload,
                    BenchEvent::Workload(WorkloadEvent::Phase {
                        phase: load.phase(),
                    }),
                );
            }
            let samples = self.frames_for(500);
            self.schedule(
                at + 500,
                Src::Workload,
                BenchEvent::Workload(WorkloadEvent::Frames {
                    phase: load.phase(),
                    samples,
                }),
            );
            if (t + 500).is_multiple_of(5_000) {
                self.schedule(
                    at + 500,
                    Src::Workload,
                    BenchEvent::Workload(WorkloadEvent::Checksum {
                        phase: load.phase(),
                        ok: true,
                    }),
                );
            }
            t += 500;
        }
        match fault {
            Some(f @ (WorkloadFault::DeviceLost | WorkloadFault::Stalled)) => {
                let event = f.event().expect("fault event");
                self.schedule(fault_at, Src::Workload, BenchEvent::Workload(event));
                self.schedule(fault_at + 10, Src::Workload, BenchEvent::WorkloadExited);
            }
            Some(WorkloadFault::BadChecksum) => self.schedule(
                fault_at,
                Src::Workload,
                BenchEvent::Workload(WorkloadEvent::Checksum {
                    phase: 2,
                    ok: false,
                }),
            ),
            Some(WorkloadFault::EarlyFinish) => unreachable!(),
            Some(WorkloadFault::Exit) => {
                self.schedule(fault_at, Src::Workload, BenchEvent::WorkloadExited);
            }
            None => {
                let end = t0 + duration_ms + bandwidth_ms;
                if bandwidth_ms > 0 {
                    let offset = match self.applied.memory {
                        MemorySpec::OffsetMhz(mhz) => f64::from(mhz),
                        _ => 0.0,
                    };
                    self.schedule(
                        end,
                        Src::Workload,
                        BenchEvent::Workload(WorkloadEvent::Bandwidth {
                            gbs: 900.0 + offset * self.bandwidth_per_mhz,
                            ok: true,
                        }),
                    );
                }
                self.schedule(
                    end + 1,
                    Src::Workload,
                    BenchEvent::Workload(WorkloadEvent::Finished),
                );
                self.schedule(end + 20, Src::Workload, BenchEvent::WorkloadExited);
            }
        }
    }
}

type Shared = Arc<Mutex<World>>;

struct MockEnv(Shared);
struct MockService(Shared);
struct MockWorkload(Shared);

impl BenchEnv for MockEnv {
    fn now_ms(&self) -> u64 {
        self.0.lock().unwrap().now_ms
    }

    fn boot_time_unix_s(&self) -> u64 {
        self.0.lock().unwrap().boot_time
    }

    fn next_event(&mut self, deadline_ms: u64) -> Option<BenchEvent> {
        let mut w = self.0.lock().unwrap();
        if w.next_telemetry_ms < w.now_ms {
            w.next_telemetry_ms = w.now_ms;
        }
        let sched = w
            .scheduled
            .iter()
            .enumerate()
            .min_by_key(|(_, (t, _, _))| *t)
            .map(|(i, (t, _, _))| (i, *t));
        let tel_at = w.next_telemetry_ms;
        match sched {
            Some((i, t)) if t <= tel_at && t <= deadline_ms => {
                let (t, _, ev) = w.scheduled.remove(i);
                w.now_ms = w.now_ms.max(t);
                Some(ev)
            }
            _ if tel_at <= deadline_ms => {
                w.now_ms = w.now_ms.max(tel_at);
                w.next_telemetry_ms = tel_at + 250;
                // Mode A frames arrive with every telemetry tick.
                if w.game_running && !w.game_hung {
                    let batch = FrameBatch {
                        pid: GAME_PID,
                        samples: w.frames_for(250),
                    };
                    let now = w.now_ms;
                    w.schedule(now, Src::External, BenchEvent::Frames(batch));
                }
                Some(BenchEvent::Telemetry(Box::new(w.telemetry())))
            }
            _ => {
                w.now_ms = w.now_ms.max(deadline_ms);
                None
            }
        }
    }

    fn publish(&mut self, progress: &BenchProgress) {
        let mut w = self.0.lock().unwrap();
        w.published.push(progress.clone());
        let mut hooks = std::mem::take(&mut w.hooks);
        for h in &mut hooks {
            h(progress, &mut w);
        }
        w.hooks = hooks;
        // Default user behaviour: start captures, answer the crash question.
        let now = w.now_ms;
        match progress.step {
            BenchStep::WaitingForCapture
                if !w
                    .scheduled
                    .iter()
                    .any(|(_, _, e)| *e == BenchEvent::CaptureStart) =>
            {
                w.schedule(now + 2_000, Src::External, BenchEvent::CaptureStart);
            }
            BenchStep::AskGameCrashed
                if !w
                    .scheduled
                    .iter()
                    .any(|(_, _, e)| matches!(e, BenchEvent::GameCrashAnswer { .. })) =>
            {
                let crashed = w.crash_answer;
                w.schedule(
                    now + 1_000,
                    Src::External,
                    BenchEvent::GameCrashAnswer { crashed },
                );
            }
            _ => {}
        }
    }

    fn check_driver_recovery_protection(&self) -> Result<(), String> {
        let w = self.0.lock().unwrap();
        if let Some(ref err) = w.recovery_protection_error {
            return Err(err.clone());
        }
        Ok(())
    }
}

impl BenchService for MockService {
    fn state(&self) -> Result<ServiceState, ServiceError> {
        let mut w = self.0.lock().unwrap();
        if std::mem::take(&mut w.fail_next_state) {
            return Err(ServiceError::Validation {
                message: "state unavailable".into(),
            });
        }
        Ok(w.state.clone())
    }

    fn apply(&self, profile: &TuningProfile, mode: ApplyMode) -> Result<u64, ServiceError> {
        let mut w = self.0.lock().unwrap();
        if matches!(w.state.safety, SafetyState::SafeMode { .. }) {
            return Err(ServiceError::SafeModeActive);
        }
        w.calls.push(format!("apply:{}:{mode:?}", profile.id));
        w.applied = profile.clone();
        if std::mem::take(&mut w.mismatch_next_apply) {
            w.state.session_profile = None;
            w.state.active_tuning = ActiveTuningState::ApplyMismatch {
                profile_id: profile.id.clone(),
                detail: "mismatch".into(),
            };
            w.state.tuning_revision += 1;
            return Err(ServiceError::ApplyMismatch {
                detail: "mismatch".into(),
            });
        }
        w.state.session_profile =
            (mode == ApplyMode::Session && !profile.is_stock()).then(|| profile.clone());
        w.state.active_tuning = if profile.is_stock() {
            ActiveTuningState::Stock
        } else if mode == ApplyMode::Daily {
            w.state.daily_paused = false;
            w.state.daily_profile = Some(profile.clone());
            ActiveTuningState::DailyActive {
                profile_id: profile.id.clone(),
            }
        } else {
            ActiveTuningState::SessionActive {
                profile_id: profile.id.clone(),
            }
        };
        w.state.tuning_revision = w.state.tuning_revision.saturating_add(1);
        Ok(w.state.tuning_revision)
    }

    fn apply_if_revision(
        &self,
        profile: &TuningProfile,
        mode: ApplyMode,
        expected_revision: u64,
    ) -> Result<u64, ServiceError> {
        {
            let w = self.0.lock().unwrap();
            if w.state.tuning_revision != expected_revision {
                return Err(ServiceError::StaleTuningRevision {
                    expected: expected_revision,
                    current: w.state.tuning_revision,
                });
            }
        }
        self.apply(profile, mode)
    }

    fn reset_to_stock(&self) -> Result<u64, ServiceError> {
        let mut w = self.0.lock().unwrap();
        w.calls.push("reset".into());
        w.applied = stock_profile();
        w.state.session_profile = None;
        w.state.active_tuning = ActiveTuningState::Stock;
        w.state.tuning_revision = w.state.tuning_revision.saturating_add(1);
        Ok(w.state.tuning_revision)
    }

    fn reset_to_stock_if_revision(&self, expected_revision: u64) -> Result<u64, ServiceError> {
        {
            let w = self.0.lock().unwrap();
            if w.state.tuning_revision != expected_revision {
                return Err(ServiceError::StaleTuningRevision {
                    expected: expected_revision,
                    current: w.state.tuning_revision,
                });
            }
        }
        self.reset_to_stock()
    }

    fn capture_reference_curve(&self) -> Result<(), ServiceError> {
        let mut w = self.0.lock().unwrap();
        if !w.applied.is_stock() {
            return Err(ServiceError::ReferenceCaptureRequiresStock);
        }
        w.calls.push("capture-ref".into());
        w.state.reference_curve_stored = true;
        Ok(())
    }

    fn verify(&self) -> Result<TuningCheck, ServiceError> {
        let mut w = self.0.lock().unwrap();
        w.calls.push("verify".into());
        let id = w.applied.id.to_string();
        let matched = w
            .verify_script
            .get_mut(&id)
            .and_then(|v| (!v.is_empty()).then(|| v.remove(0)))
            .unwrap_or(true);
        if !matched && !w.applied.is_stock() {
            // Like the service: a silent revert of the recorded tuning becomes ApplyMismatch.
            w.state.active_tuning = ActiveTuningState::ApplyMismatch {
                profile_id: w.applied.id.clone(),
                detail: "reverted to stock".into(),
            };
        }
        Ok(TuningCheck {
            matched,
            detail: (!matched).then(|| "reverted to stock".into()),
            active: w.state.active_tuning.clone(),
            tuning_revision: w.state.tuning_revision,
        })
    }
}

impl WorkloadHost for MockWorkload {
    fn start(&mut self, scene: millivolt_shared::WorkloadScene) -> Result<(), String> {
        let mut w = self.0.lock().unwrap();
        w.workload_running = true;
        w.workload_started_ms = w.now_ms;
        let scene = if w.legacy_workload {
            Default::default()
        } else {
            scene
        };
        let now = w.now_ms;
        w.schedule(
            now + 500,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Ready {
                revision: scene.revision(),
                scene,
                adapter: "Mock RTX".into(),
                backend: "Dx12".into(),
            }),
        );
        Ok(())
    }

    fn send(&mut self, cmd: &WorkloadCommand) -> Result<(), String> {
        let mut w = self.0.lock().unwrap();
        if let WorkloadCommand::Stress {
            duration_ms,
            bandwidth_ms,
            cycle,
        } = cmd
        {
            w.schedule_stress(u64::from(*duration_ms), u64::from(*bandwidth_ms), *cycle);
            return Ok(());
        }
        let WorkloadCommand::Measure {
            phase1_ms,
            phase2_ms,
        } = cmd
        else {
            return Ok(());
        };
        let id = w.applied.id.to_string();
        let n = {
            let c = w.workload_measures.entry(id.clone()).or_insert(0);
            *c += 1;
            *c
        };
        let fault = w.workload_script.get(&(id.clone(), n)).copied();
        if w.driver_reset_on == Some((id, n)) {
            w.state.last_driver_reset_unix_s = Some(w.now_ms / 1_000 + 2);
        }
        let t0 = w.now_ms;
        let (p1, p2) = (u64::from(*phase1_ms), u64::from(*phase2_ms));
        w.schedule(
            t0,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Phase { phase: 1 }),
        );
        match fault {
            Some(f @ (WorkloadFault::DeviceLost | WorkloadFault::Stalled)) => {
                let event = f.event().expect("fault event");
                w.schedule(t0 + p1 / 2, Src::Workload, BenchEvent::Workload(event));
                w.schedule(t0 + p1 / 2 + 10, Src::Workload, BenchEvent::WorkloadExited);
                return Ok(());
            }
            Some(WorkloadFault::Exit) => {
                w.schedule(t0 + p1 / 2, Src::Workload, BenchEvent::WorkloadExited);
                return Ok(());
            }
            _ => {}
        }
        w.schedule(
            t0 + p1,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Checksum {
                phase: 1,
                ok: !matches!(fault, Some(WorkloadFault::BadChecksum)),
            }),
        );
        w.schedule(
            t0 + p1,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Phase { phase: 2 }),
        );
        let mut t = t0 + p1;
        while t < t0 + p1 + p2 {
            let samples = w.frames_for(500);
            w.schedule(
                t + 500,
                Src::Workload,
                BenchEvent::Workload(WorkloadEvent::Frames { phase: 2, samples }),
            );
            t += 500;
        }
        w.schedule(
            t0 + p1 + p2,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Checksum { phase: 2, ok: true }),
        );
        w.schedule(
            t0 + p1 + p2 + 1,
            Src::Workload,
            BenchEvent::Workload(WorkloadEvent::Finished),
        );
        w.schedule(t0 + p1 + p2 + 20, Src::Workload, BenchEvent::WorkloadExited);
        Ok(())
    }

    fn kill(&mut self) {
        let mut w = self.0.lock().unwrap();
        w.workload_running = false;
        w.scheduled.retain(|(_, src, _)| *src != Src::Workload);
    }
}

struct Harness {
    world: Shared,
    store: BenchStore,
    dir: std::path::PathBuf,
}

impl Harness {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "mv-bench-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Self {
            world: Arc::new(Mutex::new(World::new())),
            store: BenchStore::new(&dir),
            dir,
        }
    }

    fn engine(&self) -> BenchEngine {
        BenchEngine::new(
            Box::new(MockService(Arc::clone(&self.world))),
            Box::new(MockEnv(Arc::clone(&self.world))),
            Box::new(MockWorkload(Arc::clone(&self.world))),
            self.store.clone(),
            EngineConfig::default(),
        )
    }

    fn w(&self) -> std::sync::MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    fn session(&self, outcome: &BenchOutcome) -> BenchSession {
        let id = match outcome {
            BenchOutcome::Completed { session_id }
            | BenchOutcome::Aborted { session_id }
            | BenchOutcome::Paused { session_id, .. } => session_id,
            BenchOutcome::Refused(msg) => panic!("refused: {msg}"),
        };
        self.store.load_session(id).unwrap()
    }

    fn result<'a>(&self, s: &'a BenchSession, id: &str) -> &'a ProfileResult {
        s.results
            .iter()
            .find(|r| r.profile.id.as_str() == id)
            .unwrap()
    }

    /// Simulates the app/PC going away mid-run: the next run's measurement never finishes.
    fn reboot_world(&self, boot_time: u64, clean: Option<bool>) {
        let mut w = self.w();
        w.boot_time = boot_time;
        w.now_ms = (boot_time + 120) * 1_000;
        w.state.previous_boot_clean = clean;
        w.scheduled.clear();
        w.hooks.clear();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn custom(id: &str, mv: u32, mem: i32) -> TuningProfile {
    TuningProfile {
        id: ProfileId::new(id).unwrap(),
        name: id.to_uppercase(),
        description: String::new(),
        gpu: GpuSelector::Index(0),
        curve: CurveSpec::Custom {
            max_mv: mv,
            mhz_at_max: Some(2_600),
        },
        memory: if mem == 0 {
            MemorySpec::Stock
        } else {
            MemorySpec::OffsetMhz(mem)
        },
    }
}

fn workload_def(runs: u32, profiles: Vec<TuningProfile>) -> BenchQueueDefinition {
    BenchQueueDefinition {
        mode: BenchMode::Workload,
        profiles,
        runs_per_profile: runs,
        capture_s: None,
        workload: WorkloadPreset::Quick,
        scene: Default::default(),
    }
}

fn daily_prior(h: &Harness) -> PriorTuning {
    let daily = custom("daily-900", 900, 0);
    let mut w = h.w();
    w.state.daily_profile = Some(daily.clone());
    w.state.active_tuning = ActiveTuningState::DailyActive {
        profile_id: daily.id.clone(),
    };
    w.state.tuning_revision = w.state.tuning_revision.saturating_add(1);
    w.applied = daily.clone();
    PriorTuning::Daily {
        profile_id: daily.id,
    }
}

fn session_applies_only(calls: &[String]) -> bool {
    calls
        .iter()
        .filter(|c| c.starts_with("apply:"))
        .all(|c| c.ends_with(":Session"))
}

#[test]
fn workload_queue_averages_runs_round_robin_and_restores_the_daily_profile() {
    let h = Harness::new("avg");
    let prior = daily_prior(&h);
    {
        let mut w = h.w();
        w.fps.insert("uv-a".into(), 98.0);
        w.fps.insert("uv-b".into(), 95.0);
        w.power.insert("uv-a".into(), 210.0);
        w.power.insert("uv-b".into(), 190.0);
    }
    let out = h.engine().start_queue(
        workload_def(2, vec![custom("uv-a", 925, 0), custom("uv-b", 875, 0)]),
        prior,
    );
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    let s = h.session(&out);
    assert_eq!(s.status, SessionStatus::Completed);
    // Stock first, then the profiles; two runs each.
    assert_eq!(s.results[0].profile.id.as_str(), "stock");
    for r in &s.results {
        assert_eq!(r.runs.len(), 2, "{}", r.profile.id);
        assert!(r.unstable.is_none());
    }
    let uv_a = h.result(&s, "uv-a").summary.clone().unwrap();
    assert!(
        (uv_a.mean.avg_fps - 98.0).abs() < 0.5,
        "{}",
        uv_a.mean.avg_fps
    );
    assert!((uv_a.perf_vs_stock_pct.unwrap() + 2.0).abs() < 0.5);
    assert!((uv_a.power_delta_w.unwrap() + 40.0).abs() < 0.01);
    assert!(
        s.results
            .iter()
            .all(|r| r.runs.iter().all(|run| run.thermally_settled))
    );

    let w = h.w();
    // Reverse the second round, then restore the everyday profile.
    let applies: Vec<&String> = w.calls.iter().filter(|c| c.starts_with("apply:")).collect();
    assert_eq!(
        applies,
        [
            "apply:stock:Session",
            "apply:uv-a:Session",
            "apply:uv-b:Session",
            "apply:uv-b:Session",
            "apply:uv-a:Session",
            "apply:stock:Session",
            "apply:daily-900:Daily",
        ]
    );
    assert!(
        !w.calls.contains(&"capture-ref".to_string()),
        "a stored curve is reused"
    );
    assert!(
        h.store.load_queue().unwrap().is_none(),
        "queue.json is removed"
    );
    // Raw data was written for every committed run.
    let run = &s.results[1].runs[0];
    let samples = h.store.load_run_samples(&s.id, &run.run_id).unwrap();
    assert!(!samples.frames.is_empty());
    assert!(samples.telemetry.iter().any(|t| t.phase == Some(1)));
}

#[test]
fn a_stalled_frame_marks_the_profile_unstable_at_once() {
    let h = Harness::new("stalled");
    let prior = daily_prior(&h);
    h.w()
        .workload_script
        .insert(("uv-b".into(), 2), WorkloadFault::Stalled);
    let out = h.engine().start_queue(
        workload_def(3, vec![custom("uv-a", 925, 0), custom("uv-b", 850, 0)]),
        prior,
    );
    let s = h.session(&out);
    assert_eq!(s.status, SessionStatus::Completed);
    assert_eq!(
        h.result(&s, "uv-b").unstable,
        Some(UnstableReason::GpuStalled)
    );
}

#[test]
fn device_lost_mid_queue_marks_unstable_keeps_completed_runs_and_continues() {
    let h = Harness::new("lost");
    let prior = daily_prior(&h);
    h.w()
        .workload_script
        .insert(("uv-b".into(), 2), WorkloadFault::DeviceLost);
    let out = h.engine().start_queue(
        workload_def(3, vec![custom("uv-a", 925, 0), custom("uv-b", 850, 0)]),
        prior,
    );
    let s = h.session(&out);
    assert_eq!(s.status, SessionStatus::Completed);
    let b = h.result(&s, "uv-b");
    assert_eq!(b.unstable, Some(UnstableReason::DeviceLost));
    assert_eq!(
        b.runs.len(),
        1,
        "the run before the crash is kept, later runs are skipped"
    );
    assert_eq!(h.result(&s, "uv-a").runs.len(), 3);
    assert_eq!(h.result(&s, "stock").runs.len(), 3);
    let w = h.w();
    assert_eq!(w.workload_measures.get("uv-b"), Some(&2));
    // Benchmarks never apply Daily while measuring (benchmark crashes never count toward safe mode); only the final restore does.
    let calls = &w.calls[..w.calls.len() - 1];
    assert!(session_applies_only(calls));
    assert_eq!(w.calls.last().unwrap(), "apply:daily-900:Daily");
}

#[test]
fn an_everyday_profile_marked_unstable_is_not_put_back() {
    // The queue tests a copy of the everyday profile's settings under another name.
    let h = Harness::new("unstable-daily");
    let prior = daily_prior(&h);
    h.w()
        .workload_script
        .insert(("same-as-daily".into(), 1), WorkloadFault::DeviceLost);
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("same-as-daily", 900, 0)]),
        prior,
    );
    let s = h.session(&out);
    assert_eq!(
        h.result(&s, "same-as-daily").unstable,
        Some(UnstableReason::DeviceLost)
    );
    let w = h.w();
    assert_eq!(w.calls.last().map(String::as_str), Some("reset"));
    assert_eq!(w.state.active_tuning, ActiveTuningState::Stock);
    let notice = w.published.last().unwrap().notice.clone().unwrap();
    assert!(notice.contains("left at stock"), "{notice}");
}

#[test]
fn driver_reset_during_a_run_marks_the_profile_unstable() {
    let h = Harness::new("tdr");
    h.w().driver_reset_on = Some(("uv-a".into(), 1));
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    let s = h.session(&out);
    let a = h.result(&s, "uv-a");
    assert_eq!(a.unstable, Some(UnstableReason::DriverReset));
    assert!(a.runs.is_empty(), "the run is discarded");
    assert_eq!(
        h.w().calls.last().unwrap(),
        "reset",
        "stock prior is restored"
    );
}

#[test]
fn wrong_calculation_marks_unstable_and_a_dying_workload_needs_two_strikes() {
    let h = Harness::new("checks");
    {
        let mut w = h.w();
        w.workload_script
            .insert(("uv-a".into(), 1), WorkloadFault::BadChecksum);
        w.workload_script
            .insert(("uv-b".into(), 1), WorkloadFault::Exit);
        w.workload_script
            .insert(("uv-c".into(), 1), WorkloadFault::Exit);
        w.workload_script
            .insert(("uv-c".into(), 2), WorkloadFault::Exit);
    }
    let out = h.engine().start_queue(
        workload_def(
            1,
            vec![
                custom("uv-a", 925, 0),
                custom("uv-b", 900, 0),
                custom("uv-c", 875, 0),
            ],
        ),
        PriorTuning::Stock,
    );
    let s = h.session(&out);
    assert_eq!(
        h.result(&s, "uv-a").unstable,
        Some(UnstableReason::CalculationErrors)
    );
    let b = h.result(&s, "uv-b");
    assert!(b.unstable.is_none());
    assert_eq!(
        (b.failed_attempts, b.runs.len()),
        (1, 1),
        "one failure is retried"
    );
    assert_eq!(
        h.result(&s, "uv-c").unstable,
        Some(UnstableReason::WorkloadFailed)
    );
}

#[test]
fn readback_mismatch_discards_the_run_retries_once_then_marks_unstable() {
    let h = Harness::new("revert");
    {
        let mut w = h.w();
        w.verify_script.insert("uv-a".into(), vec![false]);
        w.verify_script.insert("uv-b".into(), vec![false, false]);
    }
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0), custom("uv-b", 900, 0)]),
        PriorTuning::Stock,
    );
    let s = h.session(&out);
    let a = h.result(&s, "uv-a");
    assert!(a.unstable.is_none());
    assert_eq!(a.runs.len(), 1, "the discarded run is measured again");
    assert_eq!(h.w().workload_measures.get("uv-a"), Some(&2));
    let b = h.result(&s, "uv-b");
    assert_eq!(b.unstable, Some(UnstableReason::SettingsReverted));
    assert!(
        b.runs.is_empty(),
        "data recorded after a revert is never kept"
    );
}

/// Reset GPU to Stock from the jump list or CLI: the service records Stock behind the job's back.
fn reset_from_outside(w: &mut World) {
    w.calls.push("outside-reset".into());
    w.state.daily_paused = true;
    w.state.session_profile = None;
    w.applied = stock_profile();
    w.state.active_tuning = ActiveTuningState::Stock;
    w.state.tuning_revision = w.state.tuning_revision.saturating_add(1);
}

#[test]
fn a_reset_from_outside_during_a_run_pauses_without_overriding_it() {
    let h = Harness::new("outside-reset");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::Measuring { .. })
            && p.profile_name.as_deref() == Some("UV-A")
            && !w.calls.iter().any(|c| c == "outside-reset")
        {
            reset_from_outside(w);
        }
    }));
    let out = h
        .engine()
        .start_queue(workload_def(1, vec![custom("uv-a", 925, 0)]), prior);
    let BenchOutcome::Paused { reason, .. } = &out else {
        panic!("{out:?}");
    };
    assert_eq!(reason, CHANGED_ELSEWHERE);
    let s = h.session(&out);
    let a = h.result(&s, "uv-a");
    assert!(a.runs.is_empty(), "the run measured stock, not UV-A");
    assert!(a.unstable.is_none());
    let w = h.w();
    assert_eq!(
        w.calls.last().map(String::as_str),
        Some("verify"),
        "nothing is applied over the user's reset"
    );
    assert_eq!(w.state.active_tuning, ActiveTuningState::Stock);
    let calls = w.calls.len();
    drop(w);
    h.engine().discard_paused();
    assert_eq!(h.w().calls.len(), calls);
}

#[test]
fn reboot_recovery_leaves_sign_in_to_the_service() {
    let h = Harness::new("sign-in");
    interrupted_queue(&h, 1, 1);
    let mut q = h.store.load_queue().unwrap().unwrap();
    q.prior = daily_prior(&h);
    h.store.save_queue(&q).unwrap();
    h.reboot_world(BOOT + 86_400, Some(true));
    let state = {
        let mut w = h.w();
        w.state.active_tuning = ActiveTuningState::Stock;
        w.applied = stock_profile();
        w.state.safety = SafetyState::AutoApplyPending { seconds_left: 20 };
        w.calls.clear();
        w.state.clone()
    };
    recover_interrupted(&h.store, Some(&state), BOOT + 86_400).unwrap();
    h.engine().restore_paused();
    assert!(h.w().calls.is_empty());
    assert_eq!(h.w().state, state);
}

#[test]
fn paused_queue_respects_reset_on_recovery_finish_and_resume() {
    for resume in [false, true] {
        let h = Harness::new("paused-reset");
        interrupted_queue(&h, 1, 1);
        h.w().hooks.clear();
        let mut q = h.store.load_queue().unwrap().unwrap();
        q.prior = daily_prior(&h);
        h.store.save_queue(&q).unwrap();
        reset_from_outside(&mut h.w());
        let state = h.w().state.clone();
        recover_interrupted(&h.store, Some(&state), BOOT).unwrap();
        h.w().calls.clear();
        h.engine().restore_paused();
        assert!(h.w().state.daily_paused);
        if resume {
            assert!(matches!(
                h.engine().resume(),
                BenchOutcome::Completed { .. }
            ));
        } else {
            assert!(matches!(
                h.engine().discard_paused(),
                BenchOutcome::Aborted { .. }
            ));
        }
        let w = h.w();
        assert!(w.state.daily_paused);
        assert!(w.applied.is_stock());
        assert!(session_applies_only(&w.calls));
    }
}

#[test]
fn finish_keeps_a_new_daily_profile_and_resume_uses_it() {
    for resume in [false, true] {
        let h = Harness::new("paused-daily");
        interrupted_queue(&h, 1, 1);
        h.w().hooks.clear();
        let state = h.w().state.clone();
        recover_interrupted(&h.store, Some(&state), BOOT).unwrap();
        daily_prior(&h);
        if resume {
            assert!(matches!(
                h.engine().resume(),
                BenchOutcome::Completed { .. }
            ));
        } else {
            h.engine().discard_paused();
        }
        assert!(matches!(
            h.w().state.active_tuning,
            ActiveTuningState::DailyActive { .. }
        ));
    }
}

#[test]
fn a_restore_that_leaves_the_card_unconfirmed_ends_at_stock() {
    let h = Harness::new("restore-mismatch");
    let prior = daily_prior(&h);
    let tested = h.w().applied.clone();
    MockService(h.world.clone()).reset_to_stock().unwrap();
    h.w().mismatch_next_apply = true;
    let rev = h.w().state.tuning_revision;
    let (notice, _, status, _) =
        h.engine()
            .restore_owned(&prior, BOOT, Some(rev), false, &[], "failed");
    assert!(notice.is_some_and(|n| n.contains("set to stock")));
    assert_eq!(status, RestoreStatus::Confirmed);
    assert_ne!(h.w().applied, tested);
    assert_eq!(h.w().state.active_tuning, ActiveTuningState::Stock);
}

#[test]
fn failed_state_read_never_reapplies_failed_settings() {
    let h = Harness::new("restore-read");
    let prior = daily_prior(&h);
    let failed = h.w().applied.clone();
    h.w().state.active_tuning = ActiveTuningState::Stock;
    h.w().fail_next_state = true;
    let rev = h.w().state.tuning_revision;
    let (notice, _, status, _) =
        h.engine()
            .restore_owned(&prior, BOOT, Some(rev), false, &[&failed], "failed");
    assert!(notice.is_some());
    assert_eq!(status, RestoreStatus::Pending);
    assert!(h.w().calls.is_empty());
}

#[test]
fn a_reset_from_outside_during_a_stress_test_gives_no_result_and_no_restore() {
    let h = Harness::new("stress-outside-reset");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(
            p.step,
            BenchStep::Stressing {
                elapsed_s: 30..,
                ..
            }
        ) && !w.calls.iter().any(|c| c == "outside-reset")
        {
            reset_from_outside(w);
        }
    }));
    let outcome = h
        .engine()
        .start_stress(stress_def(custom("uv-875", 875, 0), 10), prior);
    let r = stress_record(&h, &outcome);
    assert!(
        matches!(r.status, StressStatus::Interrupted { .. }),
        "{:?}",
        r.status
    );
    let w = h.w();
    assert_eq!(w.calls.last().map(String::as_str), Some("verify"));
    assert_eq!(w.state.active_tuning, ActiveTuningState::Stock);
}

#[test]
fn abort_restores_the_previous_daily_profile_and_keeps_completed_results() {
    let h = Harness::new("abort");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::Measuring { .. })
            && p.profile_name.as_deref() == Some("UV-A")
            && p.run_number == 2
            && !w.scheduled.iter().any(|(_, _, e)| *e == BenchEvent::Abort)
        {
            let now = w.now_ms;
            w.schedule(now + 100, Src::External, BenchEvent::Abort);
        }
    }));
    let out = h
        .engine()
        .start_queue(workload_def(3, vec![custom("uv-a", 925, 0)]), prior);
    assert!(matches!(out, BenchOutcome::Aborted { .. }), "{out:?}");
    let s = h.session(&out);
    assert_eq!(s.status, SessionStatus::Aborted);
    assert_eq!(h.result(&s, "stock").runs.len(), 1);
    assert_eq!(
        h.result(&s, "uv-a").runs.len(),
        1,
        "the partial run is discarded"
    );
    let w = h.w();
    assert_eq!(w.calls.last().unwrap(), "apply:daily-900:Daily");
    assert!(!w.workload_running, "the workload is killed");
    drop(w);
    assert!(h.store.load_queue().unwrap().is_none());
}

#[test]
fn abort_restores_a_try_until_restart_profile_and_skips_restore_in_safe_mode() {
    let h = Harness::new("abort-session");
    let trial = custom("trial-950", 950, 0);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::WarmingUp { .. })
            && !w.scheduled.iter().any(|(_, _, e)| *e == BenchEvent::Abort)
        {
            let now = w.now_ms;
            w.schedule(now + 100, Src::External, BenchEvent::Abort);
        }
    }));
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Session { profile: trial },
    );
    assert!(matches!(out, BenchOutcome::Aborted { .. }));
    assert_eq!(h.w().calls.last().unwrap(), "apply:trial-950:Session");

    // Safe mode turned on mid-queue: the card stays at stock, nothing is re-applied.
    let h = Harness::new("abort-safe");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::WarmingUp { .. })
            && !matches!(w.state.safety, SafetyState::SafeMode { .. })
        {
            w.state.safety = SafetyState::SafeMode {
                reason: SafeModeReason::Manual,
                profile: None,
            };
            let now = w.now_ms;
            w.schedule(now + 100, Src::External, BenchEvent::Abort);
        }
    }));
    let out = h
        .engine()
        .start_queue(workload_def(1, vec![custom("uv-a", 925, 0)]), prior);
    assert!(matches!(out, BenchOutcome::Aborted { .. }));
    assert!(!h.w().calls.iter().any(|c| c.ends_with(":Daily")));
}

/// Leaves a queue as an interruption would: the in-flight marker for run `plan_index` set.
fn interrupted_queue(h: &Harness, runs: u32, interrupt_at: usize) -> String {
    // Run the queue but abort at the planned entry; then rewrite the files as if the process
    // had died instead (in-flight marker present, session still Running).
    let target = Arc::new(Mutex::new(None::<String>));
    let t2 = Arc::clone(&target);
    h.w().hooks.push(Box::new(move |p, w| {
        if matches!(p.step, BenchStep::Measuring { .. })
            && p.completed_runs == interrupt_at
            && !w.scheduled.iter().any(|(_, _, e)| *e == BenchEvent::Abort)
        {
            *t2.lock().unwrap() = p.session_id.clone();
            let now = w.now_ms;
            w.schedule(now + 100, Src::External, BenchEvent::Abort);
        }
    }));
    let def = workload_def(runs, vec![custom("uv-a", 925, 0), custom("uv-b", 900, 0)]);
    let out = h.engine().start_queue(def, PriorTuning::Stock);
    let session_id = match out {
        BenchOutcome::Aborted { session_id } => session_id,
        other => panic!("{other:?}"),
    };
    let mut session = h.store.load_session(&session_id).unwrap();
    session.status = SessionStatus::Running;
    h.store.save_session(&session).unwrap();
    let plan: Vec<PlannedRun> = (1..=runs)
        .flat_map(|run_number| {
            (0..3).map(move |profile_index| PlannedRun {
                profile_index,
                run_number,
            })
        })
        .collect();
    let mut w = h.w();
    let tested = session.results[plan[interrupt_at].profile_index]
        .profile
        .clone();
    w.applied = tested.clone();
    w.state.session_profile = (!tested.is_stock()).then(|| tested.clone());
    w.state.active_tuning = if tested.is_stock() {
        ActiveTuningState::Stock
    } else {
        ActiveTuningState::SessionActive {
            profile_id: tested.id.clone(),
        }
    };
    h.store
        .save_queue(&QueueFile {
            schema_version: BENCH_SCHEMA_VERSION,
            session_id: session_id.clone(),
            plan,
            cursor: interrupt_at,
            prior: PriorTuning::Stock,
            prior_boot_time_unix_s: w.boot_time,
            in_flight: Some(InFlightRun {
                plan_index: interrupt_at,
                run_id: "p1-r1-1".into(),
                started_unix_s: w.now_ms / 1_000 - 30,
                boot_time_unix_s: w.boot_time,
                baseline_driver_reset_unix_s: None,
            }),
            prior_revision: Some(w.state.tuning_revision),
            last_owned_revision: Some(w.state.tuning_revision),
            ownership_lost: false,
            restore_status: RestoreStatus::None,
        })
        .unwrap();
    drop(w);
    assert!(target.lock().unwrap().is_some());
    session_id
}

#[test]
fn unexpected_reboot_mid_run_marks_unstable_and_resume_finishes_the_queue() {
    let h = Harness::new("reboot");
    // Plan: stock, uv-a, uv-b ×2 — interrupted while measuring uv-a run 1 (entry 1).
    let id = interrupted_queue(&h, 2, 1);
    h.reboot_world(BOOT + 86_400, Some(false));
    let state = h.w().state.clone();
    let recovered = recover_interrupted(&h.store, Some(&state), BOOT + 86_400)
        .unwrap()
        .unwrap();
    let reason = recovered.reason.clone();
    assert!(reason.contains("unexpectedly"), "{reason}");
    assert!(recovered.needs_restore);
    let s = h.store.load_session(&id).unwrap();
    assert!(matches!(s.status, SessionStatus::Paused { .. }));
    assert_eq!(
        h.result(&s, "uv-a").unstable,
        Some(UnstableReason::UnexpectedRestart)
    );
    let q = h.store.load_queue().unwrap().unwrap();
    assert_eq!(q.cursor, 2);
    assert!(q.in_flight.is_none());
    // Recovering again is idempotent and doesn't ask for another restore (the user may have
    // changed the tuning since).
    assert_eq!(
        recover_interrupted(&h.store, Some(&state), BOOT + 86_400).unwrap(),
        Some(RecoveredQueue {
            reason,
            needs_restore: false
        })
    );

    let out = h.engine().resume();
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    let s = h.session(&out);
    assert_eq!(h.result(&s, "stock").runs.len(), 2);
    assert_eq!(h.result(&s, "uv-b").runs.len(), 2);
    assert!(
        h.result(&s, "uv-a").runs.is_empty(),
        "an Unstable profile is skipped"
    );
}

#[test]
fn a_run_saved_just_before_a_crash_is_kept_once() {
    // The app died after saving uv-a's run but before the queue moved on.
    let h = Harness::new("commit-crash");
    let id = interrupted_queue(&h, 1, 1);
    let mut session = h.store.load_session(&id).unwrap();
    let mut done = session.results[0].runs[0].clone();
    done.run_id = "p1-r1-1".into();
    session.results[1].runs.push(done);
    h.store.save_session(&session).unwrap();

    let state = h.w().state.clone();
    let boot = h.w().boot_time;
    let recovered = recover_interrupted(&h.store, Some(&state), boot + 1)
        .unwrap()
        .unwrap();
    assert!(
        recovered.reason.contains("its result was kept"),
        "{}",
        recovered.reason
    );
    let s = h.store.load_session(&id).unwrap();
    assert!(h.result(&s, "uv-a").unstable.is_none());
    assert_eq!(h.store.load_queue().unwrap().unwrap().cursor, 2);

    let out = h.engine().resume();
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    let s = h.session(&out);
    assert_eq!(h.result(&s, "uv-a").runs.len(), 1, "counted exactly once");
    assert_eq!(h.result(&s, "uv-b").runs.len(), 1);
}

#[test]
fn clean_reboot_or_app_restart_discards_the_run_without_blaming_the_profile() {
    // Clean Windows restart.
    let h = Harness::new("clean-reboot");
    let id = interrupted_queue(&h, 1, 1);
    h.reboot_world(BOOT + 86_400, Some(true));
    let state = h.w().state.clone();
    let reason = recover_interrupted(&h.store, Some(&state), BOOT + 86_400)
        .unwrap()
        .unwrap()
        .reason;
    assert!(
        reason.contains("Windows restarted during a run"),
        "{reason}"
    );
    let s = h.store.load_session(&id).unwrap();
    assert!(h.result(&s, "uv-a").unstable.is_none());
    assert_eq!(
        h.store.load_queue().unwrap().unwrap().cursor,
        1,
        "the run will repeat"
    );
    let out = h.engine().resume();
    let s = h.session(&out);
    assert_eq!(h.result(&s, "uv-a").runs.len(), 1);

    // Same boot, app closed, but the driver reset during the run.
    let h = Harness::new("app-tdr");
    let id = interrupted_queue(&h, 1, 1);
    let mut state = h.w().state.clone();
    state.last_driver_reset_unix_s = Some(h.w().now_ms / 1_000);
    let boot = h.w().boot_time;
    recover_interrupted(&h.store, Some(&state), boot + 1).unwrap();
    let s = h.store.load_session(&id).unwrap();
    assert_eq!(
        h.result(&s, "uv-a").unstable,
        Some(UnstableReason::DriverReset)
    );

    // The tested profile doesn't stay on the card while the queue waits: the prior tuning is
    // put back and the queue stays paused.
    let calls_before = h.w().calls.len();
    let out = h.engine().restore_paused();
    assert!(matches!(out, BenchOutcome::Paused { .. }), "{out:?}");
    assert_eq!(h.w().calls[calls_before..], ["reset".to_string()]);
    let q = h.store.load_queue().unwrap().unwrap();
    assert_eq!(
        q.cursor, 2,
        "Unstable profile's run skipped; queue still waits"
    );
    assert!(matches!(
        h.store.load_session(&id).unwrap().status,
        SessionStatus::Paused { .. }
    ));

    // Discarding a paused queue restores the prior tuning and keeps the results.
    let out = h.engine().discard_paused();
    assert!(matches!(out, BenchOutcome::Aborted { .. }));
    assert!(h.store.load_queue().unwrap().is_none());
    assert_eq!(h.w().calls.last().unwrap(), "reset");
}

#[test]
fn game_capture_queue_records_frames_and_asks_after_a_game_crash() {
    let h = Harness::new("capture");
    {
        let mut w = h.w();
        w.game_running = true;
        w.fps.insert("uv-a".into(), 140.0);
        w.fps.insert("stock".into(), 150.0);
        w.crash_answer = true;
    }
    // The game "crashes" 5 s into the uv-b capture.
    h.w().hooks.push(Box::new(|p, w| {
        if let BenchStep::Capturing { elapsed_s, .. } = p.step
            && p.profile_name.as_deref() == Some("UV-B")
            && elapsed_s >= 5
        {
            w.game_running = false;
        }
        if matches!(p.step, BenchStep::Applying) {
            w.game_running = true;
        }
    }));
    let def = BenchQueueDefinition {
        mode: BenchMode::GameCapture,
        profiles: vec![custom("uv-a", 925, 0), custom("uv-b", 875, 0)],
        runs_per_profile: 1,
        capture_s: Some(30),
        workload: WorkloadPreset::Standard,
        scene: Default::default(),
    };
    let out = h.engine().start_queue(def, PriorTuning::Stock);
    let s = h.session(&out);
    let a = h.result(&s, "uv-a");
    assert_eq!(a.runs.len(), 1);
    assert_eq!(a.runs[0].game_exe.as_deref(), Some("Game.exe"));
    assert!((a.runs[0].metrics.duration_s - 30.0).abs() < 1.0);
    let perf = a.summary.as_ref().unwrap().perf_vs_stock_pct.unwrap();
    assert!((perf - (140.0 / 150.0 - 1.0) * 100.0).abs() < 0.5, "{perf}");
    assert_eq!(
        h.result(&s, "uv-b").unstable,
        Some(UnstableReason::GameCrashed)
    );
    assert!(
        h.w()
            .published
            .iter()
            .any(|p| p.step == BenchStep::AskGameCrashed)
    );
    assert!(h.w().published.iter().any(|p| p.capturing()));
}

#[test]
fn a_driver_reset_that_hangs_the_game_marks_the_profile_unstable() {
    // Seen live: the undervolt reset the driver as the capture started, the game stayed open
    // with an error dialog, no frames arrived, and the run was discarded and tried again.
    let h = Harness::new("hung");
    h.w().game_running = true;
    h.w().hooks.push(Box::new(|p, w| {
        if let BenchStep::Capturing { .. } = p.step
            && p.profile_name.as_deref() == Some("UV-B")
            && !w.game_hung
        {
            w.game_hung = true;
            w.state.last_driver_reset_unix_s = Some(w.now_ms / 1_000);
        }
        // The user restarts the game before the next profile.
        if matches!(p.step, BenchStep::Applying) {
            w.game_hung = false;
        }
    }));
    let def = BenchQueueDefinition {
        mode: BenchMode::GameCapture,
        profiles: vec![custom("uv-a", 925, 0), custom("uv-b", 875, 0)],
        runs_per_profile: 2,
        capture_s: Some(30),
        workload: WorkloadPreset::Standard,
        scene: Default::default(),
    };
    let out = h.engine().start_queue(def, PriorTuning::Stock);
    let s = h.session(&out);
    let b = h.result(&s, "uv-b");
    assert_eq!(b.unstable, Some(UnstableReason::DriverReset));
    assert!(b.runs.is_empty());
    // The hung profile is applied once, never retried.
    let b_applies = h
        .w()
        .calls
        .iter()
        .filter(|c| c.starts_with("apply:uv-b"))
        .count();
    assert_eq!(b_applies, 1);
    assert_eq!(h.result(&s, "uv-a").runs.len(), 2);
}

#[test]
fn a_game_on_a_virtual_display_says_why_it_cannot_be_captured() {
    for (virtual_display, expected) in [
        (
            true,
            "Game.exe runs on a virtual display. In-game benchmarks need a real monitor.",
        ),
        (false, "otherwise"),
    ] {
        let h = Harness::new("virtual-display");
        h.w().game_running = true;
        h.w().virtual_display = virtual_display;
        let mut engine = h.engine();
        let first_tick = h.w().now_ms + 300;
        let _ = engine.next(first_tick);
        assert_eq!(engine.tracked_game().is_none(), virtual_display);
        assert_eq!(engine.no_game_reason("otherwise"), expected);
    }
}

#[test]
fn five_seconds_of_silence_discard_a_minute_capture() {
    let h = Harness::new("silent-tail");
    h.w().game_running = true;
    h.w().hooks.push(Box::new(|p, w| {
        if let BenchStep::Capturing { elapsed_s, .. } = p.step {
            if elapsed_s >= 55 {
                w.game_hung = true;
            }
            if elapsed_s == 60 {
                w.schedule(w.now_ms, Src::External, BenchEvent::CaptureStop);
            }
        }
    }));
    let mut engine = h.engine();
    let first_tick = h.w().now_ms + 300;
    let _ = engine.next(first_tick);
    let result = engine.measure_capture(Some(60), None, 0, None, true);
    assert!(matches!(result,Ok(Measure::Discard(msg)) if msg.contains("stopped sending frames")));
}

#[test]
fn quick_capture_saves_a_single_run_until_stopped() {
    let h = Harness::new("quick");
    daily_prior(&h);
    h.w().game_running = true;
    h.w().hooks.push(Box::new(|p, w| {
        if let BenchStep::Capturing { elapsed_s, .. } = p.step
            && elapsed_s >= 20
            && !w
                .scheduled
                .iter()
                .any(|(_, _, e)| *e == BenchEvent::CaptureStop)
        {
            let now = w.now_ms;
            w.schedule(now + 10, Src::External, BenchEvent::CaptureStop);
        }
    }));
    // Feed one telemetry tick first, as the hub does before a trigger arrives.
    let mut engine = h.engine();
    let first_tick = h.w().now_ms + 300;
    let _ = engine.next(first_tick);
    let out = engine.quick_capture();
    let s = h.session(&out);
    assert_eq!(s.kind, SessionKind::QuickCapture);
    assert_eq!(s.results[0].runs.len(), 1);
    assert!(s.results[0].runs[0].metrics.duration_s >= 20.0);
    assert!(
        h.w().calls.iter().all(|c| !c.starts_with("apply")),
        "nothing is applied"
    );
}

#[test]
fn preflight_refuses_safe_mode_pending_auto_apply_and_a_busy_gpu() {
    let h = Harness::new("refuse");
    h.w().state.safety = SafetyState::SafeMode {
        reason: SafeModeReason::Manual,
        profile: None,
    };
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    assert!(matches!(out, BenchOutcome::Refused(ref m) if m.contains("Safe mode")));

    h.w().state.safety = SafetyState::AutoApplyPending { seconds_left: 12 };
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    assert!(matches!(out, BenchOutcome::Refused(ref m) if m.contains("everyday profile")));

    h.w().state.safety = SafetyState::Normal;
    h.w().gpu_usage_idle = 80.0;
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    assert!(matches!(out, BenchOutcome::Refused(ref m) if m.contains("busy")));
    assert!(h.w().calls.is_empty(), "nothing was applied");

    // Invalid definitions never reach the service.
    let out = h.engine().start_queue(
        workload_def(9, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    assert!(matches!(out, BenchOutcome::Refused(_)));
}

fn component_activity(
    operation: millivolt_shared::ComponentOperation,
) -> millivolt_shared::ComponentActivity {
    millivolt_shared::ComponentActivity {
        operation,
        component: None,
        phase: millivolt_shared::InstallPhase::FetchingManifest,
        bytes_done: 0,
        bytes_total: None,
        started_at_unix_s: 0,
    }
}

#[test]
fn a_component_list_check_never_holds_up_a_benchmark() {
    use millivolt_shared::ComponentOperation;
    let h = Harness::new("components");
    let prior = daily_prior(&h);
    h.w().state.component_activity = Some(component_activity(ComponentOperation::Install));
    let out = h
        .engine()
        .start_queue(workload_def(1, vec![custom("uv-a", 925, 0)]), prior.clone());
    assert!(matches!(out, BenchOutcome::Refused(ref m) if m.contains("component update")));
    h.w().state.component_activity = Some(component_activity(ComponentOperation::RefreshManifest));
    let out = h
        .engine()
        .start_queue(workload_def(1, vec![custom("uv-a", 925, 0)]), prior);
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
}

#[test]
fn reference_curve_is_captured_once_at_stock_idle_and_cool_when_missing() {
    let h = Harness::new("refcurve");
    let prior = daily_prior(&h);
    h.w().state.reference_curve_stored = false;
    let out = h
        .engine()
        .start_queue(workload_def(1, vec![custom("uv-a", 925, 0)]), prior);
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    let w = h.w();
    let reset = w.calls.iter().position(|c| c == "reset").unwrap();
    let capture = w.calls.iter().position(|c| c == "capture-ref").unwrap();
    let first_apply = w
        .calls
        .iter()
        .position(|c| c.starts_with("apply:"))
        .unwrap();
    assert!(reset < capture && capture < first_apply);
    assert_eq!(w.calls.iter().filter(|c| *c == "capture-ref").count(), 1);
}

fn reference_waits(h: &Harness) -> Vec<(u32, ReferenceWait)> {
    h.w()
        .published
        .iter()
        .filter_map(|p| match p.step {
            BenchStep::ReferenceCurve {
                waited_s,
                waiting_for,
            } => Some((waited_s, waiting_for)),
            _ => None,
        })
        .collect()
}

#[test]
fn reference_curve_ignores_brief_usage_spikes_and_is_quick_when_idle() {
    let h = Harness::new("refcurve-spiky");
    h.w().state.reference_curve_stored = false;
    // A desktop app redrawing now and then: every third reading spikes to 40 %.
    let mut tick = 0u32;
    h.w().hooks.push(Box::new(move |p, w| {
        if matches!(p.step, BenchStep::ReferenceCurve { .. }) {
            tick += 1;
            w.gpu_usage_idle = if tick.is_multiple_of(3) { 40.0 } else { 2.0 };
        } else {
            w.gpu_usage_idle = 2.0;
        }
    }));
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    assert!(h.w().calls.iter().any(|c| c == "capture-ref"));
    // 60 °C counts as cool, so only the 10 s idle window is needed.
    let longest = reference_waits(&h).iter().map(|(s, _)| *s).max().unwrap();
    assert!(longest <= 11, "waited {longest} s");
}

#[test]
fn reference_curve_pauses_when_the_card_stays_busy() {
    let h = Harness::new("refcurve-busy");
    h.w().state.reference_curve_stored = false;
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::ReferenceCurve { .. }) {
            w.gpu_usage_idle = 40.0;
        }
    }));
    let out = h.engine().start_queue(
        workload_def(1, vec![custom("uv-a", 925, 0)]),
        PriorTuning::Stock,
    );
    let BenchOutcome::Paused { reason, .. } = &out else {
        panic!("{out:?}");
    };
    assert!(reason.contains("busy"), "{reason}");
    assert!(!h.w().calls.iter().any(|c| c == "capture-ref"));
    let waits = reference_waits(&h);
    assert!(waits.iter().any(|(_, w)| *w == ReferenceWait::Busy));
    let longest = waits.iter().map(|(s, _)| *s).max().unwrap();
    assert!((175..=181).contains(&longest), "waited {longest} s");
}

#[test]
fn regression_flags_reach_the_saved_session() {
    let h = Harness::new("regress");
    {
        let mut w = h.w();
        w.fps.insert("mem-500".into(), 104.0);
        w.fps.insert("mem-1500".into(), 97.0);
    }
    let out = h.engine().start_queue(
        workload_def(
            2,
            vec![custom("mem-500", 900, 500), custom("mem-1500", 900, 1500)],
        ),
        PriorTuning::Stock,
    );
    let s = h.session(&out);
    assert!(s.analysis.memory_check_evaluated);
    assert!(
        h.result(&s, "mem-1500")
            .flags
            .iter()
            .any(|f| matches!(f, RegressionFlag::PossibleMemoryErrorCorrection { .. }))
    );
    assert!(h.result(&s, "mem-500").flags.is_empty());
}

// ---------------------------------------------------------------------------------------------
// Stress test
// ---------------------------------------------------------------------------------------------

fn stress_def(profile: TuningProfile, minutes: u32) -> StressDefinition {
    StressDefinition {
        profile,
        minutes,
        scene: Default::default(),
    }
}

fn stress_record(h: &Harness, outcome: &BenchOutcome) -> millivolt_shared::StressRecord {
    let id = match outcome {
        BenchOutcome::Completed { session_id } | BenchOutcome::Aborted { session_id } => session_id,
        other => panic!("unexpected outcome: {other:?}"),
    };
    h.store.load_stress(id).unwrap()
}

#[test]
fn switching_off_during_a_stock_stress_test_keeps_daily_paused() {
    let h = Harness::new("stock-reset");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(
            p.step,
            BenchStep::Stressing {
                elapsed_s: 30..,
                ..
            }
        ) && !w.state.daily_paused
        {
            reset_from_outside(w);
        }
    }));
    h.engine()
        .start_stress(stress_def(stock_profile(), 10), prior);
    let w = h.w();
    assert!(w.state.daily_paused);
    assert!(w.applied.is_stock());
    assert!(session_applies_only(&w.calls));
}

#[test]
fn stock_stress_test_uses_factory_settings_then_restores_daily() {
    let h = Harness::new("stress-stock");
    let prior = daily_prior(&h);
    let mut def = stress_def(stock_profile(), 10);
    def.scene = millivolt_shared::WorkloadScene::ColdCurrentVisible;
    let outcome = h.engine().start_stress(def, prior);
    let record = stress_record(&h, &outcome);
    assert!(record.profile.is_stock());
    assert_eq!(record.status, StressStatus::Passed);
    assert_eq!(
        record.app_version.as_deref(),
        Some(millivolt_shared::APP_VERSION)
    );
    // Records from before versions were stored still load and read as older.
    let mut json = serde_json::to_value(&record).unwrap();
    json.as_object_mut().unwrap().remove("app_version");
    let old: millivolt_shared::StressRecord = serde_json::from_value(json).unwrap();
    assert_eq!(
        millivolt_shared::app_version_label(old.app_version.as_deref()),
        "Before v1.2.0"
    );
    assert_eq!(
        millivolt_shared::app_version_label(record.app_version.as_deref()),
        format!("v{}", millivolt_shared::APP_VERSION)
    );
    let w = h.w();
    assert!(w.calls.contains(&"apply:stock:Session".to_string()));
    assert!(w.calls.contains(&"verify".to_string()));
    assert_eq!(
        w.calls.last().map(String::as_str),
        Some("apply:daily-900:Daily")
    );
}

#[test]
fn one_check_and_early_finish_is_interrupted() {
    let h = Harness::new("stress-short");
    h.w()
        .workload_script
        .insert(("uv-875".into(), 1), WorkloadFault::EarlyFinish);
    let outcome = h
        .engine()
        .start_stress(stress_def(custom("uv-875", 875, 0), 10), PriorTuning::Stock);
    let r = stress_record(&h, &outcome);
    assert!(matches!(r.status, StressStatus::Interrupted { .. }));
    assert_eq!(r.elapsed_s, 5);
    assert_eq!(r.checks_passed, 1);
}

#[test]
fn stress_test_passes_logs_every_minute_and_restores_the_daily_profile() {
    let h = Harness::new("stress-pass");
    let prior = daily_prior(&h);
    let p = custom("uv-875", 875, 0);
    let outcome = h.engine().start_stress(stress_def(p, 10), prior);
    let r = stress_record(&h, &outcome);
    assert_eq!(r.status, StressStatus::Passed, "{r:?}");
    assert_eq!(r.minutes_log.len(), 10);
    assert_eq!(r.elapsed_s, 600);
    assert!(r.checks_passed >= 100, "{}", r.checks_passed);
    assert!(r.minutes_log.iter().all(|m| m.sustained_fps.is_some()));
    assert!((r.fps_consistency_pct().unwrap() - 100.0).abs() < 1.0);
    assert_eq!(r.workload_adapter.as_deref(), Some("Mock RTX (Dx12)"));
    let w = h.w();
    assert!(w.calls.contains(&"apply:uv-875:Session".to_string()));
    assert!(w.calls.contains(&"verify".to_string()));
    assert_eq!(
        w.calls.last().map(String::as_str),
        Some("apply:daily-900:Daily")
    );
    let last = w.published.last().unwrap();
    assert!(!last.running);
    assert!(!last.notice_warning);
    assert!(
        last.notice
            .as_deref()
            .unwrap()
            .contains("passed a 10-minute stress test")
    );
    // Progress showed every part of the load mix.
    for load in [
        StressLoad::Sustained,
        StressLoad::Steps,
        StressLoad::LightBoost,
        StressLoad::GameLike,
    ] {
        assert!(
            w.published
                .iter()
                .any(|p| matches!(p.step, BenchStep::Stressing { load: l, .. } if l == load)),
            "{load:?}"
        );
    }
}

#[test]
fn stress_test_fails_on_each_instability_signal() {
    let cases = [
        (
            Some(WorkloadFault::DeviceLost),
            false,
            StressFailure::DeviceLost,
        ),
        (
            Some(WorkloadFault::BadChecksum),
            false,
            StressFailure::CalculationErrors,
        ),
        (
            Some(WorkloadFault::Exit),
            false,
            StressFailure::WorkloadCrashed,
        ),
        (
            Some(WorkloadFault::Stalled),
            false,
            StressFailure::WorkloadCrashed,
        ),
        (None, true, StressFailure::DriverReset),
    ];
    for (fault, reset, expected) in cases {
        let h = Harness::new("stress-fail");
        let p = custom("uv-800", 800, 0);
        {
            let mut w = h.w();
            if let Some(f) = fault {
                w.workload_script.insert(("uv-800".into(), 1), f);
            }
            if reset {
                w.driver_reset_on = Some(("uv-800".into(), 1));
            }
        }
        let outcome = h
            .engine()
            .start_stress(stress_def(p, 10), PriorTuning::Stock);
        let r = stress_record(&h, &outcome);
        match &r.status {
            StressStatus::Failed { reason, .. } => assert_eq!(*reason, expected),
            other => panic!("{expected:?}: {other:?}"),
        }
        let w = h.w();
        assert_eq!(
            w.calls.last().map(String::as_str),
            Some("reset"),
            "{expected:?}"
        );
        assert!(!w.workload_running);
        assert!(w.published.last().unwrap().notice_warning);
        if reset {
            // Found at the first minute boundary, not after the full length.
            assert!(r.elapsed_s <= 61, "{}", r.elapsed_s);
        }
    }
}

#[test]
fn a_failed_everyday_profile_is_not_put_back() {
    // The everyday profile itself fails: the card stays at stock and the notice says why.
    let h = Harness::new("stress-fail-daily");
    let prior = daily_prior(&h);
    let daily = h.w().state.daily_profile.clone().unwrap();
    h.w().driver_reset_on = Some(("daily-900".into(), 1));
    let outcome = h.engine().start_stress(stress_def(daily, 10), prior);
    let r = stress_record(&h, &outcome);
    assert!(matches!(
        r.status,
        StressStatus::Failed {
            reason: StressFailure::DriverReset,
            ..
        }
    ));
    let w = h.w();
    assert_eq!(w.calls.last().map(String::as_str), Some("reset"));
    assert!(
        !w.calls.iter().any(|c| c.ends_with(":Daily")),
        "{:?}",
        w.calls
    );
    let last = w.published.last().unwrap();
    assert!(last.notice_warning);
    assert!(
        last.notice
            .as_deref()
            .unwrap()
            .contains("It's your everyday profile, so the card was left at stock."),
        "{:?}",
        last.notice
    );
}

#[test]
fn a_failed_test_of_other_settings_still_restores_the_everyday_profile() {
    let h = Harness::new("stress-fail-other");
    let prior = daily_prior(&h);
    h.w().driver_reset_on = Some(("uv-800".into(), 1));
    let outcome = h
        .engine()
        .start_stress(stress_def(custom("uv-800", 800, 0), 10), prior);
    let r = stress_record(&h, &outcome);
    assert!(matches!(r.status, StressStatus::Failed { .. }));
    let w = h.w();
    assert_eq!(
        w.calls.last().map(String::as_str),
        Some("apply:daily-900:Daily")
    );
    let notice = w.published.last().unwrap().notice.clone().unwrap();
    assert!(!notice.contains("left at stock"), "{notice}");
}

#[test]
fn an_interrupted_failed_test_of_the_everyday_profile_leaves_the_card_at_stock() {
    let h = Harness::new("stress-recover-daily");
    let prior = daily_prior(&h);
    let daily = h.w().state.daily_profile.clone().unwrap();
    let started = h.w().now_ms / 1_000;
    let rev = h.w().state.tuning_revision;
    let rec = millivolt_shared::StressRecord {
        app_version: None,
        context: None,
        workload_revision: None,
        scene: Default::default(),
        schema_version: BENCH_SCHEMA_VERSION,
        id: "stress-y".into(),
        created_unix_s: started,
        finished_unix_s: None,
        profile: daily.clone(),
        minutes: 30,
        status: StressStatus::Running,
        elapsed_s: 20,
        checks_passed: 4,
        gpu_name: None,
        workload_adapter: None,
        minutes_log: Vec::new(),
        prior,
        boot_time_unix_s: BOOT,
        started_unix_s: started,
        prior_revision: Some(rev),
        last_owned_revision: Some(rev),
        ownership_lost: false,
        restore_status: RestoreStatus::None,
        baseline_driver_reset_unix_s: None,
    };
    h.store.save_stress(&rec).unwrap();
    {
        let mut w = h.w();
        w.state.active_tuning = ActiveTuningState::SessionActive {
            profile_id: daily.id,
        };
        w.state.last_driver_reset_unix_s = Some(started + 5);
    }
    let outcome = h.engine().recover_stress();
    let r = stress_record(&h, &outcome);
    assert!(matches!(
        r.status,
        StressStatus::Failed {
            reason: StressFailure::DriverReset,
            ..
        }
    ));
    let w = h.w();
    assert_eq!(w.calls.last().map(String::as_str), Some("reset"));
    assert!(
        w.published
            .last()
            .unwrap()
            .notice
            .as_deref()
            .unwrap()
            .contains("left at stock")
    );
}

#[test]
fn stress_test_fails_when_the_settings_are_gone_afterwards() {
    let h = Harness::new("stress-revert");
    let p = custom("uv-850", 850, 0);
    h.w().verify_script.insert("uv-850".into(), vec![false]);
    let outcome = h
        .engine()
        .start_stress(stress_def(p, 10), PriorTuning::Stock);
    let r = stress_record(&h, &outcome);
    assert!(matches!(
        r.status,
        StressStatus::Failed {
            reason: StressFailure::SettingsReverted,
            ..
        }
    ));
}

#[test]
fn stopping_a_stress_test_keeps_it_as_stopped_and_restores() {
    let h = Harness::new("stress-stop");
    let prior = daily_prior(&h);
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(
            p.step,
            BenchStep::Stressing {
                elapsed_s: 90..,
                ..
            }
        ) && !w.scheduled.iter().any(|(_, _, e)| *e == BenchEvent::Abort)
        {
            let now = w.now_ms;
            w.schedule(now, Src::External, BenchEvent::Abort);
        }
    }));
    let outcome = h
        .engine()
        .start_stress(stress_def(custom("uv-875", 875, 0), 30), prior);
    assert!(matches!(outcome, BenchOutcome::Aborted { .. }));
    let r = stress_record(&h, &outcome);
    assert_eq!(r.status, StressStatus::Stopped);
    assert!((90..=95).contains(&r.elapsed_s), "{}", r.elapsed_s);
    let w = h.w();
    assert!(!w.workload_running);
    assert_eq!(
        w.calls.last().map(String::as_str),
        Some("apply:daily-900:Daily")
    );
}

#[test]
fn stress_test_is_refused_in_safe_mode_without_leaving_a_record() {
    let h = Harness::new("stress-safe");
    h.w().state.safety = SafetyState::SafeMode {
        reason: SafeModeReason::Manual,
        profile: None,
    };
    let outcome = h
        .engine()
        .start_stress(stress_def(custom("uv-875", 875, 0), 10), PriorTuning::Stock);
    assert!(matches!(outcome, BenchOutcome::Refused(_)));
    assert!(h.store.list_stress().is_empty());
}

#[test]
fn interrupted_stress_test_is_closed_by_the_same_rules_as_a_benchmark_run() {
    // (boot changed, previous boot clean, driver reset since start) → expected status
    let cases = [
        (false, Some(true), false, None),
        (false, Some(true), true, Some(StressFailure::DriverReset)),
        (true, Some(true), false, None),
        (
            true,
            Some(false),
            false,
            Some(StressFailure::UnexpectedRestart),
        ),
        (true, None, false, Some(StressFailure::UnexpectedRestart)),
    ];
    for (rebooted, clean, reset, expected) in cases {
        let h = Harness::new("stress-recover");
        let prior = daily_prior(&h);
        // A test the app never finished, as `start_stress` leaves it on disk.
        let p = custom("uv-875", 875, 0);
        let started = h.w().now_ms / 1_000;
        let rev = h.w().state.tuning_revision;
        let mut rec = millivolt_shared::StressRecord {
            app_version: None,
            context: None,
            workload_revision: None,
            scene: Default::default(),
            schema_version: BENCH_SCHEMA_VERSION,
            id: "stress-x".into(),
            created_unix_s: started,
            finished_unix_s: None,
            profile: p.clone(),
            minutes: 30,
            status: StressStatus::Running,
            elapsed_s: 120,
            checks_passed: 24,
            gpu_name: None,
            workload_adapter: None,
            minutes_log: Vec::new(),
            prior,
            boot_time_unix_s: BOOT,
            started_unix_s: started,
            prior_revision: Some(rev),
            last_owned_revision: Some(rev),
            ownership_lost: false,
            restore_status: RestoreStatus::None,
            baseline_driver_reset_unix_s: None,
        };
        h.store.save_stress(&rec).unwrap();
        {
            // Same boot: the profile under test is still on the card. After a reboot the
            // curve is gone.
            let mut w = h.w();
            w.applied = if rebooted { stock_profile() } else { p.clone() };
            w.state.active_tuning = if rebooted {
                ActiveTuningState::Stock
            } else {
                ActiveTuningState::SessionActive { profile_id: p.id }
            };
        }
        if rebooted {
            h.reboot_world(BOOT + 50_000, clean);
        } else if reset {
            h.w().state.last_driver_reset_unix_s = Some(started + 60);
        }
        let outcome = h.engine().recover_stress();
        rec = stress_record(&h, &outcome);
        match (expected, &rec.status) {
            (None, StressStatus::Interrupted { .. }) => {}
            (Some(e), StressStatus::Failed { reason, .. }) => assert_eq!(*reason, e),
            (e, s) => panic!("{rebooted} {clean:?} {reset}: expected {e:?}, got {s:?}"),
        }
        assert!(h.store.running_stress().is_none());
        if rebooted {
            assert!(h.w().calls.is_empty(), "sign-in belongs to the service");
        } else {
            assert_eq!(
                h.w().calls.last().map(String::as_str),
                Some("apply:daily-900:Daily")
            );
        }
    }
}

#[test]
fn a_capture_counts_only_when_its_frames_cover_it() {
    let even = |n: usize, ms: f32| {
        (0..n)
            .map(|i| FrameSample {
                t_ms: i as f64 * f64::from(ms),
                frametime_ms: ms,
            })
            .collect::<Vec<_>>()
    };
    // 30 s at 4 ms per frame.
    assert!(frames_cover_capture(&even(7_500, 4.0), 30_000.0));
    // Frames stopped after 10 s (a hung game whose stats went stale).
    assert!(!frames_cover_capture(&even(2_500, 4.0), 30_000.0));
    let mut duplicate = even(7500, 4.);
    duplicate[1] = duplicate[0];
    assert!(!frames_cover_capture(&duplicate, 30000.));
    // A 5 s hole in the middle.
    let mut gap = even(6_250, 4.0);
    gap[3_000].frametime_ms = 5_000.0;
    assert!(!frames_cover_capture(&gap, 30_000.0));
}

#[test]
fn older_workload_cannot_mix_classic_results_into_a_cold_current_queue() {
    use millivolt_shared::WorkloadScene;
    let h = Harness::new("scene-mismatch");
    let mut def = workload_def(1, vec![custom("uv", 875, 0)]);
    def.scene = WorkloadScene::ColdCurrent;
    h.w().legacy_workload = true;
    let out = h.engine().start_queue(def, PriorTuning::Stock);
    assert!(
        matches!(&out,BenchOutcome::Paused{reason,..} if reason.contains("Classic")),
        "{out:?}"
    );
    assert!(h.w().workload_measures.is_empty());
    assert_eq!(h.session(&out).definition.scene, WorkloadScene::ColdCurrent);
    h.w().legacy_workload = false;
    let out = h.engine().resume();
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    let session = h.session(&out);
    assert_eq!(session.definition.scene, WorkloadScene::ColdCurrent);
    assert!(
        crate::session_to_csv(&session)
            .lines()
            .next()
            .unwrap()
            .contains("Cold Current")
    );
}

#[test]
fn older_results_and_ready_messages_mean_classic() {
    use millivolt_shared::WorkloadScene;
    let mut old = serde_json::to_value(workload_def(1, vec![custom("uv", 875, 0)])).unwrap();
    old.as_object_mut().unwrap().remove("scene");
    let def: BenchQueueDefinition = serde_json::from_value(old).unwrap();
    assert_eq!(def.scene, WorkloadScene::Classic);
    let ready: WorkloadEvent =
        serde_json::from_str(r#"{"event":"ready","adapter":"gpu","backend":"Dx12"}"#).unwrap();
    assert!(matches!(
        ready,
        WorkloadEvent::Ready {
            scene: WorkloadScene::Classic,
            ..
        }
    ));
    let h = Harness::new("stress-scene");
    let mut def = stress_def(custom("uv", 875, 0), 10);
    def.scene = WorkloadScene::ColdCurrent;
    let out = h.engine().start_stress(def, PriorTuning::Stock);
    let record = stress_record(&h, &out);
    assert_eq!(record.scene, WorkloadScene::ColdCurrent);
    let mut old = serde_json::to_value(record).unwrap();
    old.as_object_mut().unwrap().remove("scene");
    let record: millivolt_shared::StressRecord = serde_json::from_value(old).unwrap();
    assert_eq!(record.scene, WorkloadScene::Classic);
}

#[test]
fn manual_reset_to_identical_settings_supersedes_restore_and_finish_keeps_results() {
    let h = Harness::new("m2-manual-reset-identical");
    let prior = daily_prior(&h);
    let daily = h.w().state.daily_profile.clone().unwrap();
    // During run 1 (Stock), simulate a manual Reset to Stock from outside the benchmark:
    // settings stay Stock, but tuning_revision advances.
    let reset_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reset_flag = Arc::clone(&reset_done);
    h.w().hooks.push(Box::new(move |p, w| {
        if matches!(p.step, BenchStep::Measuring { phase: 2, .. })
            && !reset_flag.swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            w.state.active_tuning = ActiveTuningState::Stock;
            w.state.session_profile = None;
            w.state.tuning_revision = w.state.tuning_revision.saturating_add(1);
        }
    }));
    let def = workload_def(1, vec![custom("uv", 875, 0)]);
    let out = h.engine().start_queue(def, prior);
    assert!(matches!(out, BenchOutcome::Paused { .. }), "{out:?}");
    let q = h.store.load_queue().unwrap().unwrap();
    assert!(q.ownership_lost, "manual reset must mark ownership_lost");
    assert_eq!(q.restore_status, RestoreStatus::Superseded);
    assert_eq!(h.w().state.active_tuning, ActiveTuningState::Stock);

    // Finish here must keep results and must NOT re-apply the prior Daily profile.
    h.w().calls.clear();
    let fin = h.engine().discard_paused();
    assert!(matches!(fin, BenchOutcome::Aborted { .. }), "{fin:?}");
    assert!(
        h.w().calls.is_empty(),
        "Finish here after lost ownership must not touch the GPU, got: {:?}",
        h.w().calls
    );
    assert_eq!(h.w().state.active_tuning, ActiveTuningState::Stock);
    assert!(h.store.load_queue().unwrap().is_none());
    assert_ne!(h.w().applied.id, daily.id);
}

#[test]
fn legacy_queue_without_ownership_revision_is_never_auto_restored() {
    let h = Harness::new("m2-legacy-queue");
    let prior = daily_prior(&h);
    let id = interrupted_queue(&h, 1, 0);
    let mut q = h.store.load_queue().unwrap().unwrap();
    q.prior = prior;
    q.last_owned_revision = None;
    q.prior_revision = None;
    h.store.save_queue(&q).unwrap();

    h.w().state.active_tuning = ActiveTuningState::Stock;
    h.w().calls.clear();
    let state = h.w().state.clone();
    let rec = recover_interrupted(&h.store, Some(&state), BOOT)
        .unwrap()
        .unwrap();
    assert!(
        !rec.needs_restore,
        "legacy queue without ownership revision must never auto-restore"
    );
    let q2 = h.store.load_queue().unwrap().unwrap();
    assert_eq!(q2.restore_status, RestoreStatus::Unnecessary);
    let _ = h.engine().restore_paused();
    assert!(
        h.w().calls.is_empty(),
        "restore_paused must not apply anything for legacy queue"
    );
    assert!(h.store.load_session(&id).is_ok());
}

#[test]
fn invalid_saved_queue_is_quarantined_without_losing_completed_results() {
    let h = Harness::new("m2-invalid-queue");
    let id = interrupted_queue(&h, 1, 0);
    let mut q = h.store.load_queue().unwrap().unwrap();
    q.cursor = q.plan.len() + 5;
    h.store.save_queue(&q).unwrap();

    let state = h.w().state.clone();
    let rec = recover_interrupted(&h.store, Some(&state), BOOT).unwrap();
    assert!(rec.is_none(), "invalid queue must not be recovered");
    assert!(
        h.store.load_queue().unwrap().is_none(),
        "invalid queue.json must be moved aside"
    );
    assert!(
        h.store.root().join("queue.json.corrupt").exists(),
        "damaged queue.json must be preserved as queue.json.corrupt"
    );
    assert!(
        h.store.load_session(&id).is_ok(),
        "completed session results must remain intact"
    );
}

#[test]
fn pending_restore_retries_after_service_outage_and_clears_queue() {
    let h = Harness::new("m2-pending-restore");
    let prior = daily_prior(&h);
    let daily = h.w().state.daily_profile.clone().unwrap();
    // Simulate service outage right when the queue attempts to restore at the end.
    h.w().hooks.push(Box::new(|p, w| {
        if matches!(p.step, BenchStep::Restoring) {
            w.fail_next_state = true;
        }
    }));
    let def = workload_def(1, vec![custom("uv", 875, 0)]);
    let out = h.engine().start_queue(def, prior);
    assert!(matches!(out, BenchOutcome::Completed { .. }), "{out:?}");
    // Queue must stay on disk with RestoreStatus::Pending because the service was unreachable.
    let q = h
        .store
        .load_queue()
        .unwrap()
        .expect("queue must remain pending when restore could not reach service");
    assert_eq!(q.restore_status, RestoreStatus::Pending);

    // Service comes back: startup recovery sees the pending restore, and restore_paused completes it.
    h.w().hooks.clear();
    h.w().fail_next_state = false;
    let state = h.w().state.clone();
    let rec = recover_interrupted(&h.store, Some(&state), BOOT)
        .unwrap()
        .unwrap();
    assert!(rec.needs_restore);
    let _ = h.engine().restore_paused();
    assert_eq!(
        h.w().state.active_tuning,
        ActiveTuningState::DailyActive {
            profile_id: daily.id
        }
    );
    assert!(
        h.store.load_queue().unwrap().is_none(),
        "queue.json must be cleared once pending restore confirms"
    );
}

#[path = "auto_tune/recovery_tests.rs"]
mod auto_tune_recovery;
