//! Benchmark jobs on [`AppCore`].
//!
//! The orchestrator lives in `millivolt-bench-engine`; this module drives it from the desktop
//! backend. Every apply goes through `hw-service` as `Session`, the telemetry hub feeds the
//! engine's event channel, and the Mode B workload runs as a separate unelevated process
//! (`millivolt-bench.exe`, unelevated) over inherited anonymous pipes. One job runs at a time.

use std::io::BufWriter;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use millivolt_bench_engine::{
    BenchEngine, BenchEnv, BenchEvent, BenchOutcome, BenchService, BenchStore, EngineConfig,
    TuningCheck, WorkloadHost, recover_interrupted, session_to_csv, session_to_json,
};
use millivolt_shared::{
    ActiveTuningState, ApplyMode, BenchMode, BenchProgress, BenchQueueDefinition, BenchSession,
    BenchStep, CaptureIndicator, FrameSample, GpuSelector, HudVoltageCap, PriorTuning, RunSamples,
    ServiceError, ServiceRequest, ServiceResponse, ServiceState, SessionKind, SessionStatus,
    StressDefinition, StressLoad, StressRecord, StressStatus, TuningProfile, WorkloadCommand,
    WorkloadEvent, WorkloadHud, WorkloadWindow, read_frame, write_frame,
};
use millivolt_win32::job::KillOnCloseJob;
use tracing::{info, warn};

use super::{AppCore, CoreEvent};
mod tune;
pub use tune::*;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BENCH_EXE: &str = "millivolt-bench.exe";
/// How long "Reset GPU to Stock" or quitting waits for a running benchmark to restore.
const ABORT_WAIT: Duration = Duration::from_secs(45);
/// Mode B warm-up cap in mock mode (the animated mock temperature never settles).
const MOCK_WARMUP_MAX_MS: u64 = 35_000;

/// Export file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchExportFormat {
    Json,
    Csv,
}

impl BenchExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}

/// Benchmark state owned by [`AppCore`].
pub(super) struct BenchController {
    pub(super) store: BenchStore,
    job: Mutex<Option<Sender<BenchEvent>>>,
    idle: Condvar,
    /// Mirrors `job.is_some()` without the lock (state summaries are built while it is held).
    active: AtomicBool,
    progress: RwLock<BenchProgress>,
    /// The running workload's command pipe and the Cold Current window's state.
    workload: Arc<WorkloadLink>,
    recovered: AtomicBool,
    /// A stress test was still `Running` at startup; closed (and the prior tuning restored) as
    /// soon as the service is reachable.
    stress_recovery: AtomicBool,
    /// A queue was interrupted mid-run (app crash, Windows restart): the tuning from before it
    /// is put back as soon as the job slot is free, and the queue stays paused.
    queue_restore: AtomicBool,
    tune_recovery: AtomicBool,
    tune: RwLock<AutoTuneState>,
    started: Mutex<Option<std::time::Instant>>,
    /// Reset GPU to Stock was chosen while a job ran: the job must not apply anything after
    /// that (its restore included), even if it stops later than the reset waits for.
    pub(super) capture_result: Mutex<Option<millivolt_shared::QuickCaptureResult>>,
    stock_requested: AtomicBool,
}

impl BenchController {
    pub(super) fn new(root: &Path) -> Self {
        let store = BenchStore::new(root.join("benchmarks"));
        let paused = paused_reason(&store);
        Self {
            store,
            job: Mutex::new(None),
            idle: Condvar::new(),
            active: AtomicBool::new(false),
            workload: Arc::new(WorkloadLink::load(root)),
            progress: RwLock::new(BenchProgress {
                paused,
                ..Default::default()
            }),
            recovered: AtomicBool::new(false),
            stress_recovery: AtomicBool::new(false),
            queue_restore: AtomicBool::new(false),
            tune_recovery: AtomicBool::new(false),
            tune: RwLock::default(),
            started: Mutex::default(),
            capture_result: Mutex::default(),
            stock_requested: AtomicBool::new(false),
        }
    }

    /// Event channel of the running job (the hub forwards telemetry and frames into it).
    pub(super) fn sender(&self) -> Option<Sender<BenchEvent>> {
        self.job.lock().ok().and_then(|g| g.clone())
    }

    pub(super) fn progress(&self) -> BenchProgress {
        match self.progress.read() {
            Ok(g) => g.clone(),
            Err(p) => p.into_inner().clone(),
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn send(&self, event: BenchEvent) -> bool {
        self.sender().is_some_and(|tx| tx.send(event).is_ok())
    }

    /// Waits until no job runs (or the timeout passes). Returns `true` when idle.
    fn wait_idle(&self, timeout: Duration) -> bool {
        let Ok(guard) = self.job.lock() else {
            return false;
        };
        match self
            .idle
            .wait_timeout_while(guard, timeout, |job| job.is_some())
        {
            Ok((guard, _)) => guard.is_none(),
            Err(_) => false,
        }
    }
}

/// The paused session's reason, if a queue is waiting to be resumed.
fn paused_reason(store: &BenchStore) -> Option<String> {
    let queue = store.load_queue().ok().flatten()?;
    match store.load_session(&queue.session_id).ok()?.status {
        SessionStatus::Paused { reason } => Some(reason),
        // Interrupted and not recovered yet (waiting for the service state).
        _ => Some("The benchmark was interrupted.".into()),
    }
}

/// What the Cold Current window's header and status strip show.
fn workload_hud(
    p: &BenchProgress,
    clock_mhz: Option<u32>,
    voltage_cap: HudVoltageCap,
) -> WorkloadHud {
    let (phase, elapsed_s, total_s) = match &p.step {
        BenchStep::WarmingUp { elapsed_s, max_s } => ("Warm-up".into(), *elapsed_s, *max_s),
        BenchStep::Measuring {
            phase,
            elapsed_s,
            total_s,
        } => (
            if *phase == 1 {
                "Load steps"
            } else {
                "Sustained load"
            }
            .into(),
            *elapsed_s,
            *total_s,
        ),
        BenchStep::Stressing {
            load,
            elapsed_s,
            total_s,
            ..
        } => (load.label().into(), *elapsed_s, *total_s),
        BenchStep::Applying => ("Applying profile".into(), 0, 0),
        BenchStep::Checking => ("Checking results".into(), 0, 0),
        BenchStep::Restoring => ("Restoring previous settings".into(), 0, 0),
        _ => ("Preparing".to_string(), 0, 0),
    };
    WorkloadHud {
        profile: p.profile_name.clone().unwrap_or_default(),
        phase,
        elapsed_s,
        total_s,
        up_to: matches!(p.step, BenchStep::WarmingUp { .. }),
        gpu_temp_c: p.gpu_temp_c,
        gpu_w: p.gpu_w,
        clock_mhz,
        voltage_cap,
    }
}

/// Overlay chip for a Mode A capture .
pub(super) fn capture_indicator(p: &BenchProgress) -> Option<CaptureIndicator> {
    if !p.running || p.mode != Some(BenchMode::GameCapture) {
        return None;
    }
    let step = match p.kind {
        SessionKind::QuickCapture | SessionKind::StressTest | SessionKind::AutoTune => {
            String::new()
        }
        SessionKind::Queue => format!(
            "{}/{} · run {}/{}",
            p.profile_index, p.profile_count, p.run_number, p.runs_per_profile
        ),
    };
    match p.step {
        BenchStep::WaitingForCapture => Some(CaptureIndicator {
            recording: false,
            elapsed_s: 0,
            total_s: None,
            step,
        }),
        BenchStep::Capturing { elapsed_s, total_s } => Some(CaptureIndicator {
            recording: true,
            elapsed_s,
            total_s,
            step,
        }),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum JobPower {
    Normal,
    Workload,
    Stress,
    AutoTune,
}

impl JobPower {
    fn needs_keepalive(self) -> bool {
        // Decision 4: stress tests and Auto-tune get driver-recovery protection;
        // regular benchmarks stay unchanged to preserve score comparability.
        matches!(self, Self::Stress | Self::AutoTune)
    }
}

/// Ensures the benchmark job slot is always released when the worker thread exits,
/// even if the job panics.
struct JobSlotGuard {
    core: Arc<AppCore>,
}

impl Drop for JobSlotGuard {
    fn drop(&mut self) {
        self.core.finish_bench_job();
    }
}

impl AppCore {
    // -----------------------------------------------------------------------------------------
    // State
    // -----------------------------------------------------------------------------------------

    /// The Cold Current window while a test shows it (`visible`: shown or hidden).
    pub fn workload_window(&self) -> Option<WorkloadWindow> {
        self.bench.workload.window()
    }

    /// Shows or hides the Cold Current window. Hiding keeps the test's load the same.
    pub fn set_workload_window_visible(&self, visible: bool) -> bool {
        let Some(mut window) = self.bench.workload.window() else {
            return false;
        };
        window.visible = visible;
        self.bench
            .workload
            .send(&WorkloadCommand::Window { window })
    }

    pub fn workload_sensors(&self) -> (Option<u32>, HudVoltageCap) {
        let Ok(g) = self.state.read() else {
            return (None, HudVoltageCap::Unknown);
        };
        let clock = g.telemetry.as_ref().and_then(|t| t.gpu.clock_mhz);
        let cap = match g.service_state.as_ref().map(|s| &s.active_tuning) {
            Some(ActiveTuningState::Stock) => HudVoltageCap::Stock,
            None | Some(ActiveTuningState::ApplyMismatch { .. }) => HudVoltageCap::Unknown,
            Some(_) => super::resolve_active_cap_mv(
                g.service_state.as_ref(),
                g.tuner_status.as_ref(),
                &g.settings.custom_profiles,
            )
            .map_or(HudVoltageCap::Unknown, HudVoltageCap::Capped),
        };
        (clock, cap)
    }

    /// Latest benchmark progress (also carries the paused-queue reason when idle).
    pub fn bench_progress(&self) -> BenchProgress {
        self.bench.progress()
    }

    /// Time since the current job started, including preparation.
    pub fn bench_elapsed(&self) -> Duration {
        self.bench
            .started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map_or(Duration::ZERO, |start| start.elapsed())
    }

    /// Whether a benchmark, stress test or Auto-tune job owns the worker.
    pub fn bench_running(&self) -> bool {
        self.bench.is_running()
    }

    pub(super) fn bench_capture_indicator(&self) -> Option<CaptureIndicator> {
        capture_indicator(&self.bench.progress())
    }

    pub(super) fn bench_sender(&self) -> Option<Sender<BenchEvent>> {
        self.bench.sender()
    }

    fn on_bench_progress(&self, next: BenchProgress) {
        let changed = {
            let mut g = match self.bench.progress.write() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            let changed = g.running != next.running
                || g.capturing() != next.capturing()
                || g.paused != next.paused;
            *g = next;
            changed
        };
        if self.bench.workload.window().is_some() {
            let (clock, cap) = self.workload_sensors();
            let hud = workload_hud(&self.bench.progress(), clock, cap);
            self.bench.workload.send(&WorkloadCommand::Hud { hud });
        }
        let _ = self.events_tx.send(CoreEvent::BenchChanged);
        if changed {
            self.emit_state_changed();
        }
    }

    /// Turns a queue interrupted by an app crash or a Windows restart into a paused session,
    /// once the service state is known (`previous_boot_clean`, driver resets).
    pub(super) fn recover_benchmark_if_needed(&self, state: &ServiceState) {
        if self.bench.recovered.swap(true, Ordering::SeqCst) || self.bench.is_running() {
            return;
        }
        self.bench.tune_recovery.store(
            millivolt_bench_engine::auto_tune::recovery::Job::exists(&self.bench.store)
                .unwrap_or(true),
            Ordering::SeqCst,
        );
        match recover_interrupted(&self.bench.store, Some(state), boot_time_unix_s()) {
            Ok(Some(recovered)) => {
                info!(reason = %recovered.reason, "paused benchmark found at startup");
                if recovered.needs_restore {
                    self.bench.queue_restore.store(true, Ordering::SeqCst);
                }
                let mut p = self.bench.progress();
                p.paused = Some(recovered.reason);
                self.on_bench_progress(p);
            }
            Ok(None) => {}
            Err(e) => warn!(error = %e, "couldn't recover the interrupted benchmark queue"),
        }
        if self.bench.store.stress_needing_recovery().is_some() {
            self.bench.stress_recovery.store(true, Ordering::SeqCst);
        }
    }

    /// Closes a stress test interrupted by an app crash or a Windows restart (found by
    /// [`Self::recover_benchmark_if_needed`]) and restores the tuning from before it.
    pub(super) fn recover_stress_if_needed(self: &Arc<Self>) {
        if self.bench.is_running() || !self.bench.stress_recovery.swap(false, Ordering::SeqCst) {
            return;
        }
        let core = Arc::clone(self);
        let started = self.spawn_recovery_job(SessionKind::StressTest, move |engine| {
            let outcome = engine.recover_stress();
            if matches!(outcome, BenchOutcome::Refused(_))
                && core.bench.store.stress_needing_recovery().is_some()
            {
                core.bench.stress_recovery.store(true, Ordering::SeqCst);
            }
            outcome
        });
        if started.is_err() {
            self.bench.stress_recovery.store(true, Ordering::SeqCst);
        }
    }

    /// Puts back the tuning from before a queue interrupted mid-run (found by
    /// [`Self::recover_benchmark_if_needed`]), so the tested profile doesn't stay applied while
    /// the queue waits for Resume or Finish. Waits while another job holds the slot.
    pub(super) fn restore_paused_queue_if_needed(self: &Arc<Self>) {
        if self.bench.is_running() || !self.bench.queue_restore.swap(false, Ordering::SeqCst) {
            return;
        }
        let started = self.spawn_recovery_job(SessionKind::Queue, BenchEngine::restore_paused);
        if started.is_err() {
            self.bench.queue_restore.store(true, Ordering::SeqCst);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Jobs
    // -----------------------------------------------------------------------------------------

    /// Starts a benchmark queue. The current tuning is restored when it ends or is aborted.
    pub fn start_benchmark(self: &Arc<Self>, def: BenchQueueDefinition) -> Result<(), String> {
        def.validate().map_err(|e| e.to_string())?;
        let prior = self.prior_tuning();
        self.spawn_checked_job(
            SessionKind::Queue,
            def.mode == BenchMode::GameCapture,
            move |engine| engine.start_queue(def, prior),
        )
    }

    /// Starts a stress test of one profile. The current tuning is restored
    /// when it ends, fails or is stopped.
    pub fn start_stress_test(self: &Arc<Self>, def: StressDefinition) -> Result<(), String> {
        def.validate().map_err(|e| e.to_string())?;
        let prior = self.prior_tuning();
        self.spawn_job(
            SessionKind::StressTest,
            false,
            JobPower::Stress,
            move |engine| engine.start_stress(def, prior),
        )
    }

    pub fn resume_benchmark(self: &Arc<Self>) -> Result<(), String> {
        let queue = self
            .bench
            .store
            .load_queue()
            .map_err(|e| e.to_string())?
            .ok_or("No paused benchmark.")?;
        let session = self
            .bench
            .store
            .load_session(&queue.session_id)
            .map_err(|e| e.to_string())?;
        self.spawn_checked_job(
            SessionKind::Queue,
            session.definition.mode == BenchMode::GameCapture,
            BenchEngine::resume,
        )
    }

    /// Ends a paused queue, keeping its completed results.
    pub fn discard_paused_benchmark(self: &Arc<Self>) -> Result<(), String> {
        self.spawn_recovery_job(SessionKind::Queue, BenchEngine::discard_paused)
    }

    /// Asks the running job to stop; it restores the prior tuning before it ends.
    pub fn abort_benchmark(&self) -> bool {
        self.bench.send(BenchEvent::Abort)
    }

    /// Aborts a running job and waits until it has restored the prior tuning.
    pub fn abort_benchmark_and_wait(&self) -> bool {
        if !self.bench.is_running() {
            return true;
        }
        self.abort_benchmark();
        let idle = self.bench.wait_idle(ABORT_WAIT);
        if !idle {
            warn!("benchmark didn't stop within {ABORT_WAIT:?}");
        }
        idle
    }

    /// Answer to "Did the game crash?" (Mode A, game closed mid-capture).
    pub fn answer_benchmark_game_crash(&self, crashed: bool) -> bool {
        self.bench_progress().step == BenchStep::AskGameCrashed
            && self.bench.send(BenchEvent::GameCrashAnswer { crashed })
    }

    /// The benchmark-capture hotkey: starts or stops the capture of a waiting queue run, or
    /// starts/stops a quick capture of the current settings when no queue runs.
    pub fn toggle_benchmark_capture(self: &Arc<Self>) -> bool {
        let p = self.bench_progress();
        if self.bench.is_running() {
            match p.step {
                BenchStep::WaitingForCapture => self.bench.send(BenchEvent::CaptureStart),
                BenchStep::Capturing { .. } => self.bench.send(BenchEvent::CaptureStop),
                _ if p.kind == SessionKind::QuickCapture => self.abort_benchmark_and_wait(),
                _ => false,
            }
        } else {
            self.start_quick_capture().is_ok()
        }
    }

    /// WS `start_benchmark_capture`.
    pub fn start_benchmark_capture(self: &Arc<Self>) -> bool {
        let p = self.bench_progress();
        if self.bench.is_running() {
            p.step == BenchStep::WaitingForCapture && self.bench.send(BenchEvent::CaptureStart)
        } else {
            self.start_quick_capture().is_ok()
        }
    }

    /// WS `stop_benchmark_capture`. A quick capture that hasn't started recording is cancelled.
    pub fn stop_benchmark_capture(&self) -> bool {
        let p = self.bench_progress();
        if !self.bench.is_running() {
            return false;
        }
        match p.step {
            BenchStep::Capturing { .. } => self.bench.send(BenchEvent::CaptureStop),
            _ if p.kind == SessionKind::QuickCapture => self.abort_benchmark_and_wait(),
            _ => false,
        }
    }

    /// A single capture of whatever is applied right now (no apply, no queue).
    pub fn start_quick_capture(self: &Arc<Self>) -> Result<(), String> {
        let core = self.clone();
        self.spawn_checked_job(SessionKind::QuickCapture, true, move |engine| {
            use millivolt_bench_engine::BenchOutcome;
            use millivolt_shared::QuickCaptureResult;
            let outcome = engine.quick_capture();
            *core
                .bench
                .capture_result
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(match &outcome {
                BenchOutcome::Completed { .. } => QuickCaptureResult::Saved,
                BenchOutcome::Aborted { .. } => QuickCaptureResult::Cancelled,
                _ => QuickCaptureResult::Failed,
            });
            outcome
        })
    }

    pub fn set_tuning_only(&self, enabled: bool) -> Result<(), String> {
        let slot = self
            .bench
            .job
            .lock()
            .map_err(|_| "Benchmark state unavailable.")?;
        if slot.is_some() {
            return Err("Finish the current test before changing Tuning only.".into());
        }
        let mut g = self.state.write().map_err(|_| "Settings unavailable.")?;
        let mut settings = g.settings.clone();
        settings.tuning_only = enabled;
        self.persist_settings(&settings)?;
        if enabled {
            g.preview_frames.clear();
            if let Some(s) = &mut g.telemetry {
                s.game = None;
                s.frames = None;
            }
        }
        g.settings = settings;
        drop(g);
        drop(slot);
        self.send_hub_control(super::HubControl::RefreshMonitoring);
        self.emit_state_changed();
        Ok(())
    }

    fn spawn_recovery_job<R: std::fmt::Debug>(
        self: &Arc<Self>,
        kind: SessionKind,
        job: impl FnOnce(&mut BenchEngine) -> R + Send + 'static,
    ) -> Result<(), String> {
        self.spawn_job(kind, false, JobPower::Normal, job)
    }

    fn spawn_checked_job<R: std::fmt::Debug>(
        self: &Arc<Self>,
        kind: SessionKind,
        needs_game: bool,
        job: impl FnOnce(&mut BenchEngine) -> R + Send + 'static,
    ) -> Result<(), String> {
        self.spawn_job(
            kind,
            needs_game,
            if needs_game {
                JobPower::Normal
            } else {
                JobPower::Workload
            },
            job,
        )
    }

    fn spawn_job<R: std::fmt::Debug>(
        self: &Arc<Self>,
        kind: SessionKind,
        needs_game: bool,
        power: JobPower,
        job: impl FnOnce(&mut BenchEngine) -> R + Send + 'static,
    ) -> Result<(), String> {
        let mut slot = self
            .bench
            .job
            .lock()
            .map_err(|_| "benchmark state unavailable".to_string())?;
        if slot.is_some() {
            return Err("A benchmark is already running.".into());
        }
        // Serialize with the settings switch. Restoration and discard never need a game.
        if needs_game && self.tuning_only() {
            return Err("Turn off Tuning only in Settings > Games to capture a game.".into());
        }
        let (tx, rx) = mpsc::channel::<BenchEvent>();
        let workload: Box<dyn WorkloadHost> = if self.mock_mode {
            Box::new(MockWorkload::new(tx.clone(), Arc::clone(self)))
        } else {
            // Each job's window opens shown, where the last one was.
            self.bench.workload.reset_visibility();
            Box::new(ProcessWorkload::new(
                tx.clone(),
                Arc::clone(&self.bench.workload),
                self.events_tx.clone(),
            ))
        };
        let config = EngineConfig {
            gpu_busy_check: !self.mock_mode,
            warmup_max_ms: if self.mock_mode {
                MOCK_WARMUP_MAX_MS
            } else {
                EngineConfig::default().warmup_max_ms
            },
        };
        let keepalive_state: Arc<Mutex<Result<Option<Keepalive>, String>>> =
            Arc::new(Mutex::new(Ok(None)));
        let needs_keepalive = power.needs_keepalive() && !self.mock_mode;
        let mut engine = BenchEngine::new(
            Box::new(CoreBenchService {
                core: Arc::clone(self),
            }),
            Box::new(ChannelEnv {
                rx,
                core: Arc::clone(self),
                keepalive: Arc::clone(&keepalive_state),
                require_keepalive: matches!(power, JobPower::AutoTune) && !self.mock_mode,
            }),
            workload,
            self.bench.store.clone(),
            config,
        );
        // Visible right away, before the engine's own first publish (and before it can end).
        *self.bench.started.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(std::time::Instant::now());
        *self
            .bench
            .capture_result
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.bench.active.store(true, Ordering::SeqCst);
        self.on_bench_progress(BenchProgress {
            kind,
            step: BenchStep::Preparing,
            running: true,
            ..Default::default()
        });
        let core = Arc::clone(self);
        // A failed Auto-tune trial or stress test can reset the graphics driver. The driver
        // recovered lightly while another process kept the card busy, and otherwise escalated to a
        // full card reset that could stall until a Windows restart (hardware-notes, "Driver
        // recovery after a failed trial"). The keepalive does that without a window, so the
        // displays may sleep; the PC may not.
        let spawned = thread::Builder::new()
            .name("millivolt-bench".into())
            .spawn(move || {
                let _slot_guard = JobSlotGuard {
                    core: Arc::clone(&core),
                };
                let _awake = (!core.mock_mode && !matches!(power, JobPower::Normal))
                    .then(|| {
                        millivolt_win32::power::PowerRequest::new(
                            "Millivolt is testing the graphics card",
                            false,
                        )
                        .inspect_err(|e| warn!(error = %e, "couldn't keep the PC awake"))
                    })
                    .transpose();
                if needs_keepalive {
                    let started = Keepalive::start();
                    if let Ok(mut g) = keepalive_state.lock() {
                        *g = started.map(Some);
                    }
                }
                let outcome = job(&mut engine);
                info!(?outcome, "benchmark job ended");
                drop(engine);
                if let Ok(mut g) = keepalive_state.lock() {
                    *g = Ok(None);
                }
            });
        if let Err(e) = spawned {
            self.bench.active.store(false, Ordering::SeqCst);
            self.on_bench_progress(BenchProgress {
                paused: paused_reason(&self.bench.store),
                ..Default::default()
            });
            return Err(format!("couldn't start the benchmark: {e}"));
        }
        *slot = Some(tx);
        Ok(())
    }

    /// Reset GPU to Stock: a running job is stopped and may apply nothing afterwards, so the
    /// reset wins even when the job takes longer to stop than the reset waits.
    pub(super) fn stop_benchmark_for_stock(&self) {
        if self.bench.is_running() {
            self.bench.stock_requested.store(true, Ordering::SeqCst);
            self.abort_benchmark_and_wait();
        }
    }

    fn finish_bench_job(&self) {
        if let Ok(mut slot) = self.bench.job.lock() {
            *slot = None;
            self.bench.active.store(false, Ordering::SeqCst);
            self.bench.stock_requested.store(false, Ordering::SeqCst);
        }
        self.bench.idle.notify_all();
        let mut p = self.bench.progress();
        p.running = false;
        if p.paused.is_none() {
            p.paused = paused_reason(&self.bench.store);
        }
        self.on_bench_progress(p);
        self.emit_state_changed();
    }

    /// The tuning to restore after a queue.
    fn prior_tuning(&self) -> PriorTuning {
        let tuning = self
            .state
            .read()
            .ok()
            .and_then(|g| g.service_state.as_ref().map(|s| s.active_tuning.clone()));
        match tuning {
            Some(ActiveTuningState::DailyActive { profile_id }) => {
                PriorTuning::Daily { profile_id }
            }
            Some(ActiveTuningState::SessionActive { profile_id }) => self
                .resolve_profile(&profile_id)
                .map(|profile| PriorTuning::Session { profile })
                .unwrap_or(PriorTuning::Stock),
            _ => PriorTuning::Stock,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Results
    // -----------------------------------------------------------------------------------------

    /// Stress tests, newest first.
    pub fn stress_results(&self) -> Vec<StressRecord> {
        self.bench.store.list_stress()
    }

    pub fn delete_stress_result(&self, id: &str) -> Result<(), String> {
        let running = self
            .bench
            .store
            .load_stress(id)
            .is_ok_and(|r| r.status == StressStatus::Running);
        if running {
            return Err("Stop this stress test before deleting it.".into());
        }
        self.bench
            .store
            .delete_stress(id)
            .map_err(|e| e.to_string())?;
        let _ = self.events_tx.send(CoreEvent::BenchChanged);
        Ok(())
    }

    /// Saved sessions, newest first.
    pub fn benchmark_sessions(&self) -> Vec<BenchSession> {
        self.bench.store.list_sessions()
    }

    pub fn benchmark_session(&self, id: &str) -> Result<BenchSession, String> {
        self.bench.store.load_session(id).map_err(|e| e.to_string())
    }

    /// Raw frames and telemetry of one committed run (frame-time chart).
    pub fn benchmark_run_samples(&self, session_id: &str, run_id: &str) -> Option<RunSamples> {
        self.bench.store.load_run_samples(session_id, run_id).ok()
    }

    pub fn delete_benchmark_session(&self, id: &str) -> Result<(), String> {
        let paused_here = self
            .bench
            .store
            .load_queue()
            .ok()
            .flatten()
            .is_some_and(|q| q.session_id == id);
        if paused_here
            || self.bench_progress().session_id.as_deref() == Some(id) && self.bench_running()
        {
            return Err("Finish or discard this benchmark before deleting it.".into());
        }
        self.bench
            .store
            .delete_session(id)
            .map_err(|e| e.to_string())?;
        let _ = self.events_tx.send(CoreEvent::BenchChanged);
        Ok(())
    }

    /// Writes a session export (JSON includes every run's samples; CSV holds the table).
    pub fn export_benchmark_session(
        &self,
        id: &str,
        format: BenchExportFormat,
        path: &Path,
    ) -> Result<PathBuf, String> {
        let session = self.benchmark_session(id)?;
        let text = match format {
            BenchExportFormat::Csv => session_to_csv(&session),
            BenchExportFormat::Json => {
                let runs: Vec<_> = session
                    .results
                    .iter()
                    .flat_map(|r| r.runs.iter())
                    .filter_map(|run| {
                        self.bench
                            .store
                            .load_run_samples(&session.id, &run.run_id)
                            .ok()
                    })
                    .collect();
                session_to_json(&session, &runs)
            }
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, text)
            .map_err(|e| format!("couldn't write {}: {e}", path.display()))?;
        Ok(path.to_path_buf())
    }

    /// `Documents\Millivolt Benchmarks\millivolt-<session>.<ext>` (export dialog default).
    pub fn default_benchmark_export_path(&self, id: &str, format: BenchExportFormat) -> PathBuf {
        let dir = std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Documents"))
            .unwrap_or_else(|| self.paths.root.clone())
            .join("Millivolt Benchmarks");
        dir.join(format!("millivolt-{id}.{}", format.extension()))
    }
}

/// Unix seconds when Windows started (`GetTickCount64` includes sleep, so this is stable).
fn boot_time_unix_s() -> u64 {
    (unix_ms() / 1_000).saturating_sub(millivolt_win32::process::system_uptime_s())
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Engine adapters
// ---------------------------------------------------------------------------------------------

/// Service calls of a job; they bypass the "a benchmark is running" guard of the public actions.
struct CoreBenchService {
    core: Arc<AppCore>,
}

impl BenchService for CoreBenchService {
    fn state(&self) -> Result<ServiceState, ServiceError> {
        match self.core.service.send(ServiceRequest::GetState)? {
            ServiceResponse::State { state } => {
                self.core.update_service_cache(*state.clone(), None);
                Ok(*state)
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(unexpected("GetState", &other)),
        }
    }

    fn apply(&self, profile: &TuningProfile, mode: ApplyMode) -> Result<u64, ServiceError> {
        if self.core.bench.stock_requested.load(Ordering::SeqCst) {
            return Err(ServiceError::Validation {
                message: "Reset GPU to Stock was chosen".into(),
            });
        }
        self.core
            .apply_profile_unchecked(profile.clone(), mode)
            .map(|st| st.tuning_revision)
    }

    fn apply_if_revision(
        &self,
        profile: &TuningProfile,
        mode: ApplyMode,
        expected_revision: u64,
    ) -> Result<u64, ServiceError> {
        if self.core.bench.stock_requested.load(Ordering::SeqCst) {
            return Err(ServiceError::Validation {
                message: "Reset GPU to Stock was chosen".into(),
            });
        }
        self.core
            .apply_profile_if_revision_unchecked(profile.clone(), mode, expected_revision)
            .map(|st| st.tuning_revision)
    }

    fn reset_to_stock(&self) -> Result<u64, ServiceError> {
        // Benchmarks, stress tests and Auto-tune return the card to Stock in Session mode so
        // they never pause the user's saved everyday profile across reboots. Only Safe Mode
        // falls back to the explicit ResetToStock escape hatch.
        match self
            .core
            .apply_profile_unchecked(millivolt_bench_engine::stock_profile(), ApplyMode::Session)
        {
            Ok(st) => Ok(st.tuning_revision),
            Err(ServiceError::SafeModeActive) => self
                .core
                .reset_to_stock_unchecked(GpuSelector::Index(0))
                .map(|st| st.tuning_revision),
            Err(err) => Err(err),
        }
    }

    fn reset_to_stock_if_revision(&self, expected_revision: u64) -> Result<u64, ServiceError> {
        match self.core.apply_profile_if_revision_unchecked(
            millivolt_bench_engine::stock_profile(),
            ApplyMode::Session,
            expected_revision,
        ) {
            Ok(st) => Ok(st.tuning_revision),
            Err(ServiceError::SafeModeActive) => self
                .core
                .reset_to_stock_if_revision_unchecked(GpuSelector::Index(0), expected_revision)
                .map(|st| st.tuning_revision),
            Err(err) => Err(err),
        }
    }

    fn capture_reference_curve(&self) -> Result<(), ServiceError> {
        self.core
            .capture_reference_curve_unchecked(GpuSelector::Index(0))
            .map(|_| ())
    }

    fn verify(&self) -> Result<TuningCheck, ServiceError> {
        match self.core.service.send(ServiceRequest::VerifyActiveTuning {
            gpu: GpuSelector::Index(0),
        })? {
            ServiceResponse::TuningVerified {
                matched,
                detail,
                state,
            } => {
                let active = state.active_tuning.clone();
                let tuning_revision = state.tuning_revision;
                self.core.update_service_cache(*state, None);
                self.core.emit_state_changed();
                Ok(TuningCheck {
                    matched,
                    detail,
                    active,
                    tuning_revision,
                })
            }
            ServiceResponse::Error { error } => Err(error),
            other => Err(unexpected("VerifyActiveTuning", &other)),
        }
    }
}

fn unexpected(what: &str, other: &ServiceResponse) -> ServiceError {
    ServiceError::Internal {
        message: format!("unexpected {what} response: {other:?}"),
    }
}

/// Anchor deadlines and telemetry to the same monotonic clock.
pub(super) fn capture_ms() -> u64 {
    static BASE: std::sync::OnceLock<(std::time::Instant, u64)> = std::sync::OnceLock::new();
    let (start, epoch) = BASE.get_or_init(|| (std::time::Instant::now(), unix_ms()));
    epoch.saturating_add(start.elapsed().as_millis() as u64)
}

struct ChannelEnv {
    rx: Receiver<BenchEvent>,
    core: Arc<AppCore>,
    keepalive: Arc<Mutex<Result<Option<Keepalive>, String>>>,
    require_keepalive: bool,
}

pub(super) fn measurement_context(mock: bool) -> millivolt_shared::MeasurementContext {
    use sha2::{Digest, Sha256};
    let identity = if mock {
        None
    } else {
        millivolt_win32::nvml::NvmlSession::open()
            .ok()
            .and_then(|session| session.benchmark_identity(0))
            .map(|(uuid, driver)| (format!("{:x}", Sha256::digest(uuid.as_bytes())), driver))
    };
    millivolt_shared::MeasurementContext::current(identity)
}

const MOCK_ADAPTER: &str = "NVIDIA GeForce RTX 5070 Ti (Mock)";

impl BenchEnv for ChannelEnv {
    fn tuned_gpu_name(&self) -> Option<String> {
        if self.core.mock_mode {
            return Some(MOCK_ADAPTER.into());
        }
        self.core
            .state
            .read()
            .ok()?
            .tuner_status
            .as_ref()?
            .gpu_name
            .clone()
    }

    fn measurement_context(&self) -> millivolt_shared::MeasurementContext {
        measurement_context(self.core.mock_mode)
    }
    fn sample_ms(&self, snap: &millivolt_shared::TelemetrySnapshot) -> u64 {
        snap.timestamp_ms
    }
    fn now_ms(&self) -> u64 {
        capture_ms()
    }

    fn boot_time_unix_s(&self) -> u64 {
        boot_time_unix_s()
    }

    fn next_event(&mut self, deadline_ms: u64) -> Option<BenchEvent> {
        let wait = Duration::from_millis(deadline_ms.saturating_sub(capture_ms()));
        match self.rx.recv_timeout(wait) {
            Ok(ev) => Some(ev),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                thread::sleep(wait.min(Duration::from_millis(100)));
                None
            }
        }
    }

    fn tuning_trial(
        &mut self,
        trial: Option<&AutoTuneTrial>,
        memory_limit: Option<i32>,
        verified: &[AutoTuneRecommendation],
    ) {
        self.core.set_tune_state(AutoTuneState::Running {
            trial: trial.cloned(),
            verified: verified.to_vec(),
            memory_limit,
        });
    }

    fn publish(&mut self, progress: &BenchProgress) {
        self.core.on_bench_progress(progress.clone());
    }

    fn check_driver_recovery_protection(&self) -> Result<(), String> {
        if !self.require_keepalive {
            return Ok(());
        }
        let mut guard = self
            .keepalive
            .lock()
            .map_err(|_| "Driver-recovery protection state is unavailable.".to_string())?;
        match &mut *guard {
            Ok(Some(k)) => {
                if k.is_alive() {
                    Ok(())
                } else {
                    Err("Driver-recovery protection stopped running, so Auto-tune paused for safety. Restart Millivolt and choose Resume.".into())
                }
            }
            Ok(None) => Err(
                "Driver-recovery protection is not running, so Auto-tune paused for safety.".into(),
            ),
            Err(reason) => Err(format!(
                "Driver-recovery protection couldn't start ({reason}), so Auto-tune paused for safety."
            )),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Workload hosts
// ---------------------------------------------------------------------------------------------

/// `millivolt-bench.exe` next to the app (dev fallback: `target\release|debug`).
fn find_bench_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let sibling = dir.join(BENCH_EXE);
    if sibling.is_file() {
        return Some(sibling);
    }
    for ancestor in dir.ancestors().take(4) {
        for profile in ["release", "debug"] {
            let candidate = ancestor.join("target").join(profile).join(BENCH_EXE);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// The running workload's stdin, shared so the HUD and the window commands reach it beside the
/// engine's commands, and the Cold Current window's state, kept between the workload processes
/// of a job (a benchmark starts one per run) and between jobs.
#[derive(Default)]
pub(super) struct WorkloadLink {
    stdin: Mutex<Option<BufWriter<ChildStdin>>>,
    window: Mutex<WorkloadWindow>,
    preferences: std::path::PathBuf,
    /// A visible-scene workload is running.
    shown: AtomicBool,
}

impl WorkloadLink {
    fn load(root: &Path) -> Self {
        let preferences = root.join("benchmark-window.json");
        let mut window: WorkloadWindow = std::fs::read(&preferences)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        window.visible = true;
        Self {
            preferences,
            window: Mutex::new(window),
            ..Default::default()
        }
    }
    fn send(&self, cmd: &WorkloadCommand) -> bool {
        let Ok(mut stdin) = self.stdin.lock() else {
            return false;
        };
        stdin
            .as_mut()
            .is_some_and(|stdin| write_frame(stdin, cmd).is_ok())
    }

    fn window(&self) -> Option<WorkloadWindow> {
        if !self.shown.load(Ordering::SeqCst) {
            return None;
        }
        self.window.lock().ok().map(|w| w.clone())
    }

    fn set_window(&self, window: WorkloadWindow) {
        if let Ok(mut w) = self.window.lock() {
            if *w != window
                && let Ok(json) = serde_json::to_vec(&window)
            {
                // Not flushed: this follows the window while it moves, and losing it only
                // resets the window position.
                let _ = millivolt_shared::atomic_write_bytes(&self.preferences, &json, false);
            }
            *w = window;
        }
    }

    fn reset_visibility(&self) {
        if let Ok(mut w) = self.window.lock() {
            w.visible = true;
        }
    }
}

/// `millivolt-bench.exe --keepalive` beside an Auto-tune job: a tiny offscreen picture drawn
/// about 60 times a second, so another process is busy on the card when a trial fails. Closing
/// its stdin ends it.
struct Keepalive {
    child: Child,
    stdin: Option<ChildStdin>,
    _job: Option<KillOnCloseJob>,
}

impl Keepalive {
    fn start() -> Result<Self, String> {
        let exe = find_bench_exe().ok_or_else(|| "millivolt-bench.exe not found".to_string())?;
        let job = KillOnCloseJob::new().ok();
        let mut child = Command::new(&exe)
            .arg(millivolt_shared::WorkloadScene::KEEPALIVE_ARG)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| {
                warn!(error = %e, "couldn't start the Auto-tune keepalive");
                e.to_string()
            })?;
        if let Some(ref j) = job {
            let _ = j.assign_child(&child);
        }
        info!(pid = child.id(), "driver-recovery keepalive started");
        Ok(Self {
            stdin: child.stdin.take(),
            child,
            _job: job,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Keepalive {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if !millivolt_win32::process::wait_for_exit(
            &self.child,
            millivolt_win32::process::KILL_GRACE,
        ) {
            warn!("the Auto-tune keepalive did not exit; ending it");
            let _ = self.child.kill();
        }
    }
}

struct RunningWorkload {
    child: Child,
    reader: Option<JoinHandle<()>>,
    _job: Option<KillOnCloseJob>,
}

/// The real Mode B workload: an unelevated child process on anonymous pipes. In the visible
/// scene it opens its own window.
struct ProcessWorkload {
    link: Arc<WorkloadLink>,
    events: Sender<BenchEvent>,
    core_events: tokio::sync::broadcast::Sender<CoreEvent>,
    running: Option<RunningWorkload>,
}

impl ProcessWorkload {
    fn new(
        events: Sender<BenchEvent>,
        link: Arc<WorkloadLink>,
        core_events: tokio::sync::broadcast::Sender<CoreEvent>,
    ) -> Self {
        Self {
            link,
            events,
            core_events,
            running: None,
        }
    }
}

impl WorkloadHost for ProcessWorkload {
    fn start(&mut self, scene: millivolt_shared::WorkloadScene) -> Result<(), String> {
        self.kill();
        let exe = find_bench_exe()
            .ok_or_else(|| format!("{BENCH_EXE} wasn't found next to Millivolt"))?;
        let job = KillOnCloseJob::new().ok();
        let mut command = Command::new(&exe);
        let visible = scene == millivolt_shared::WorkloadScene::ColdCurrentVisible;
        if visible {
            command.arg(millivolt_shared::WorkloadScene::VISIBLE_ARG);
        } else if scene == millivolt_shared::WorkloadScene::ColdCurrent {
            command.arg(millivolt_shared::WorkloadScene::COLD_CURRENT_ARG);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", exe.display()))?;
        if let Some(ref j) = job {
            let _ = j.assign_child(&child);
        }
        let stdin = child.stdin.take().ok_or("workload stdin missing")?;
        let mut stdout = child.stdout.take().ok_or("workload stdout missing")?;
        let tx = self.events.clone();
        let link = Arc::clone(&self.link);
        let core_events = self.core_events.clone();
        // Before the reader starts, so a workload that ends at once leaves it unset.
        self.link.shown.store(visible, Ordering::SeqCst);
        let reader = thread::Builder::new()
            .name("millivolt-bench-stdout".into())
            .spawn(move || {
                while let Ok(ev) = read_frame::<_, WorkloadEvent>(&mut stdout) {
                    let forwarded = match ev {
                        // The window is Millivolt's business, not the engine's.
                        WorkloadEvent::Window { window } => {
                            link.set_window(window);
                            let _ = core_events.send(CoreEvent::BenchChanged);
                            continue;
                        }
                        // Stop in the window works like Stop in Millivolt.
                        WorkloadEvent::StopRequested => BenchEvent::Abort,
                        ev => BenchEvent::Workload(ev),
                    };
                    if tx.send(forwarded).is_err() {
                        break;
                    }
                }
                // The window closed with the process.
                if link.shown.swap(false, Ordering::SeqCst) {
                    let _ = core_events.send(CoreEvent::BenchChanged);
                }
                let _ = tx.send(BenchEvent::WorkloadExited);
            })
            .map_err(|e| format!("couldn't read the workload output: {e}"))?;
        info!(exe = %exe.display(), pid = child.id(), "benchmark workload started");
        if let Ok(mut slot) = self.link.stdin.lock() {
            *slot = Some(BufWriter::new(stdin));
        }
        self.running = Some(RunningWorkload {
            child,
            reader: Some(reader),
            _job: job,
        });
        if visible {
            // Opens the window where the last one was.
            let window = self
                .link
                .window
                .lock()
                .map(|w| w.clone())
                .unwrap_or_default();
            self.link.send(&WorkloadCommand::Window { window });
            let _ = self.core_events.send(CoreEvent::BenchChanged);
        }
        Ok(())
    }

    fn send(&mut self, cmd: &WorkloadCommand) -> Result<(), String> {
        if self.running.is_none() {
            return Err("the workload isn't running".into());
        }
        let mut stdin = self
            .link
            .stdin
            .lock()
            .map_err(|_| "the workload pipe is unavailable".to_string())?;
        let stdin = stdin.as_mut().ok_or("the workload isn't running")?;
        write_frame(stdin, cmd).map_err(|e| e.to_string())
    }

    /// Ends the process and waits for its output reader, so every event it sent is queued
    /// before the next start (which drains them).
    fn kill(&mut self) {
        if let Some(mut running) = self.running.take() {
            self.link.shown.store(false, Ordering::SeqCst);
            if let Ok(mut stdin) = self.link.stdin.lock() {
                *stdin = None;
            }
            let _ = self.core_events.send(CoreEvent::BenchChanged);
            let _ = running.child.kill();
            // A workload stuck inside the graphics driver can't be ended. Stop waiting for it
            // after a grace period so the job can go on (and report the problem).
            if millivolt_win32::process::wait_for_exit(
                &running.child,
                millivolt_win32::process::KILL_GRACE,
            ) {
                let _ = running.child.wait();
                if let Some(reader) = running.reader.take() {
                    let _ = reader.join();
                }
            } else {
                warn!(
                    pid = running.child.id(),
                    "the benchmark workload did not exit; the graphics driver may have stopped responding"
                );
            }
        }
    }
}

impl Drop for ProcessWorkload {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Mock mode: simulated phases, frames and passing calculation checks.
struct MockWorkload {
    core: Arc<AppCore>,
    events: Sender<BenchEvent>,
    commands: Option<Sender<WorkloadCommand>>,
    worker: Option<JoinHandle<()>>,
}

impl MockWorkload {
    fn new(events: Sender<BenchEvent>, core: Arc<AppCore>) -> Self {
        Self {
            core,
            events,
            commands: None,
            worker: None,
        }
    }
}

impl WorkloadHost for MockWorkload {
    fn start(&mut self, scene: millivolt_shared::WorkloadScene) -> Result<(), String> {
        self.kill();
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkloadCommand>();
        let tx = self.events.clone();
        let tuned = matches!(
            self.core.auto_tune_state(),
            AutoTuneState::Running { trial: Some(_), .. }
        );
        let worker = thread::Builder::new()
            .name("millivolt-bench-mock".into())
            .spawn(move || run_mock_workload(&tx, &cmd_rx, scene, tuned))
            .map_err(|e| e.to_string())?;
        self.commands = Some(cmd_tx);
        self.worker = Some(worker);
        Ok(())
    }

    fn send(&mut self, cmd: &WorkloadCommand) -> Result<(), String> {
        self.commands
            .as_ref()
            .ok_or("the workload isn't running")?
            .send(cmd.clone())
            .map_err(|_| "the workload has exited".to_string())
    }

    fn kill(&mut self) {
        if let Some(cmd) = self.commands.take() {
            let _ = cmd.send(WorkloadCommand::Stop);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for MockWorkload {
    fn drop(&mut self) {
        self.kill();
    }
}

fn run_mock_workload(
    tx: &Sender<BenchEvent>,
    commands: &Receiver<WorkloadCommand>,
    scene: millivolt_shared::WorkloadScene,
    tuned: bool,
) {
    // Simulate a measurable improvement for an Auto-tune trial in mock mode.
    let sustained = if tuned { 3.0 } else { 3.2 };
    let send = |ev: WorkloadEvent| tx.send(BenchEvent::Workload(ev)).is_ok();
    if !send(WorkloadEvent::Ready {
        revision: scene.revision(),
        scene,
        adapter: MOCK_ADAPTER.into(),
        backend: "Mock".into(),
    }) {
        return;
    }
    let mut t_ms = 0.0f64;
    let mut frame = 0u64;
    loop {
        match commands.recv() {
            // No window in mock mode.
            Ok(
                WorkloadCommand::WarmUp
                | WorkloadCommand::Window { .. }
                | WorkloadCommand::Hud { .. },
            ) => {}
            Ok(WorkloadCommand::Measure {
                phase1_ms,
                phase2_ms,
            }) => {
                for (phase, ms) in [(1u8, phase1_ms), (2u8, phase2_ms)] {
                    send(WorkloadEvent::Phase { phase });
                    let mut elapsed = 0u64;
                    while elapsed < u64::from(ms) {
                        match commands.recv_timeout(Duration::from_millis(250)) {
                            Ok(WorkloadCommand::Stop) | Err(RecvTimeoutError::Disconnected) => {
                                return;
                            }
                            _ => {}
                        }
                        elapsed += 250;
                        let mut samples = Vec::new();
                        let end = t_ms + 250.0;
                        while t_ms < end {
                            let ft = sustained + ((frame as f32) * 0.31).sin() * 0.2;
                            t_ms += f64::from(ft);
                            frame += 1;
                            samples.push(FrameSample {
                                t_ms,
                                frametime_ms: ft,
                            });
                        }
                        send(WorkloadEvent::Frames { phase, samples });
                    }
                    send(WorkloadEvent::Checksum { phase, ok: true });
                }
                send(WorkloadEvent::Finished);
                let _ = tx.send(BenchEvent::WorkloadExited);
                return;
            }
            Ok(WorkloadCommand::Stress {
                duration_ms,
                bandwidth_ms,
                cycle,
            }) => {
                let mut elapsed = 0u64;
                let mut current: Option<StressLoad> = None;
                while elapsed < u64::from(duration_ms) {
                    let (load, _) = cycle.at(elapsed);
                    if current != Some(load) {
                        send(WorkloadEvent::Phase {
                            phase: load.phase(),
                        });
                        current = Some(load);
                    }
                    match commands.recv_timeout(Duration::from_millis(250)) {
                        Ok(WorkloadCommand::Stop) | Err(RecvTimeoutError::Disconnected) => {
                            return;
                        }
                        _ => {}
                    }
                    elapsed += 250;
                    let base = match load {
                        StressLoad::Sustained => sustained,
                        StressLoad::Steps => 2.0,
                        StressLoad::LightBoost => 0.4,
                        StressLoad::GameLike => 4.0,
                    };
                    let mut samples = Vec::new();
                    let end = t_ms + 250.0;
                    while t_ms < end {
                        let ft = base + ((frame as f32) * 0.31).sin() * 0.05;
                        t_ms += f64::from(ft);
                        frame += 1;
                        samples.push(FrameSample {
                            t_ms,
                            frametime_ms: ft,
                        });
                    }
                    send(WorkloadEvent::Frames {
                        phase: load.phase(),
                        samples,
                    });
                    if elapsed.is_multiple_of(5_000) {
                        send(WorkloadEvent::Checksum {
                            phase: load.phase(),
                            ok: true,
                        });
                    }
                }
                if bandwidth_ms > 0 {
                    send(WorkloadEvent::Bandwidth {
                        gbs: 900.0,
                        ok: true,
                    });
                }
                send(WorkloadEvent::Finished);
                let _ = tx.send(BenchEvent::WorkloadExited);
                return;
            }
            Ok(WorkloadCommand::Stop) | Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use millivolt_shared::{MockTelemetry, ProfileId, WorkloadPreset};

    use super::*;
    use crate::core::AppCoreConfig;
    use crate::service_bridge::MockServiceBridge;
    use crate::storage::DesktopPaths;

    mod auto_tune;

    fn temp_core(tag: &str) -> (Arc<AppCore>, Arc<MockServiceBridge>, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("millivolt-bench-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let svc = Arc::new(MockServiceBridge::new());
        let core = AppCore::with_service(
            AppCoreConfig::headless_test(DesktopPaths::from_root(dir.clone())),
            svc.clone(),
        );
        (core, svc, dir)
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let t0 = Instant::now();
        while !cond() {
            assert!(
                t0.elapsed() < Duration::from_secs(10),
                "timed out waiting for {what}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn game_capture(profile: TuningProfile) -> BenchQueueDefinition {
        BenchQueueDefinition {
            mode: BenchMode::GameCapture,
            profiles: vec![profile],
            runs_per_profile: 1,
            capture_s: Some(30),
            workload: WorkloadPreset::Standard,
            scene: Default::default(),
        }
    }

    fn tuning(core: &AppCore) -> ActiveTuningState {
        core.snapshot().service_state.unwrap().active_tuning
    }

    #[test]
    fn hotkey_starts_the_capture_of_a_waiting_run_and_reset_to_stock_aborts_first() {
        let (core, _svc, dir) = temp_core("hotkey");
        core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
        let pid = ProfileId::new("rtx50-gddr7-power-2-moderate").unwrap();
        let profile = core.resolve_profile(&pid).unwrap();
        core.set_tuning_only(true).unwrap();
        assert!(core.start_benchmark(game_capture(profile.clone())).is_err());
        assert!(!core.bench_running());
        core.set_tuning_only(false).unwrap();
        core.start_benchmark(game_capture(profile.clone())).unwrap();
        assert!(core.set_tuning_only(true).is_err());
        assert!(core.bench_running());
        assert!(core.snapshot().capture_active);

        // The benchmark owns the tuning while it runs.
        assert!(core.apply_profile(profile, ApplyMode::Session).is_err());

        wait_for("the capture prompt", || {
            core.bench_progress().step == BenchStep::WaitingForCapture
        });
        assert!(
            core.bench_capture_indicator()
                .is_some_and(|c| !c.recording && c.step == "1/2 · run 1/1")
        );
        // A game with frame data is tracked, then the hotkey starts recording.
        let tx = core.bench_sender().unwrap();
        tx.send(BenchEvent::Telemetry(Box::new(
            MockTelemetry::default().snapshot,
        )))
        .unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(core.toggle_benchmark_capture());
        wait_for("recording", || core.bench_progress().capturing());
        assert!(core.bench_capture_indicator().is_some_and(|c| c.recording));

        // "Reset GPU to Stock" always works: it aborts the queue, then resets.
        core.reset_to_stock(GpuSelector::Index(0)).unwrap();
        assert!(!core.bench_running());
        assert!(!core.snapshot().capture_active);
        assert_eq!(tuning(&core), ActiveTuningState::Stock);
        let sessions = core.benchmark_sessions();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].status, SessionStatus::Aborted);
        assert!(core.bench_progress().paused.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stream_deck_stock_respects_apply_mode_and_benchmark_preserves_pause() {
        let (core, _svc, dir) = temp_core("stock-cycle");
        let gpu = GpuSelector::Index(0);
        core.capture_reference_curve(gpu).unwrap();
        let id = ProfileId::new("rtx50-gddr7-power-1-low").unwrap();
        let daily = core.resolve_profile(&id).unwrap();
        core.apply_profile(daily.clone(), ApplyMode::Daily).unwrap();
        core.set_ws_apply_mode(ApplyMode::Session).unwrap();
        let session = core.reset_to_stock_for_ws(gpu).unwrap();
        assert_eq!(session.active_tuning, ActiveTuningState::Stock);
        assert!(!session.daily_paused);
        assert_eq!(session.daily_profile.as_ref(), Some(&daily));

        core.set_ws_apply_mode(ApplyMode::Daily).unwrap();
        core.apply_profile_by_id_for_ws(&id).unwrap();
        assert!(core.reset_to_stock_for_ws(gpu).unwrap().daily_paused);
        core.set_ws_apply_mode(ApplyMode::Session).unwrap();
        core.apply_profile_by_id_for_ws(&id).unwrap();
        assert!(core.reset_to_stock_for_ws(gpu).unwrap().daily_paused);

        core.start_benchmark(game_capture(daily.clone())).unwrap();
        wait_for("the capture prompt", || {
            core.bench_progress().step == BenchStep::WaitingForCapture
        });
        assert!(core.abort_benchmark_and_wait());
        let restored = core.snapshot().service_state.unwrap();
        assert_eq!(restored.active_tuning, ActiveTuningState::Stock);
        assert!(restored.daily_paused);
        assert_eq!(restored.daily_profile, Some(daily));
        core.set_ws_apply_mode(ApplyMode::Daily).unwrap();
        assert!(!core.apply_profile_by_id_for_ws(&id).unwrap().daily_paused);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn abort_restores_the_daily_profile_and_results_export() {
        let (core, _svc, dir) = temp_core("abort");
        core.capture_reference_curve(GpuSelector::Index(0)).unwrap();
        let daily_id = ProfileId::new("rtx50-gddr7-power-1-low").unwrap();
        let daily = core.resolve_profile(&daily_id).unwrap();
        core.apply_profile(daily, ApplyMode::Daily).unwrap();
        let other = core
            .resolve_profile(&ProfileId::new("rtx50-gddr7-power-3-high").unwrap())
            .unwrap();
        core.start_benchmark(game_capture(other)).unwrap();
        wait_for("the capture prompt", || {
            core.bench_progress().step == BenchStep::WaitingForCapture
        });
        // Stock is measured first, so the GPU is at stock now.
        assert_eq!(tuning(&core), ActiveTuningState::Stock);

        assert!(core.abort_benchmark_and_wait());
        assert_eq!(
            tuning(&core),
            ActiveTuningState::DailyActive {
                profile_id: daily_id
            }
        );
        let id = core.benchmark_sessions()[0].id.clone();
        let out = dir.join("export").join("bench.csv");
        core.export_benchmark_session(&id, BenchExportFormat::Csv, &out)
            .unwrap();
        assert!(std::fs::read_to_string(&out).unwrap().contains("Stock"));
        let json = dir.join("export").join("bench.json");
        core.export_benchmark_session(&id, BenchExportFormat::Json, &json)
            .unwrap();
        assert!(
            serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&json).unwrap())
                .is_ok()
        );
        core.delete_benchmark_session(&id).unwrap();
        assert!(core.benchmark_sessions().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stress_test_runs_in_the_job_slot_and_stopping_restores_the_daily_profile() {
        let (core, _svc, dir) = temp_core("stress");
        let daily_id = ProfileId::new("rtx50-gddr7-power-1-low").unwrap();
        let daily = core.resolve_profile(&daily_id).unwrap();
        core.apply_profile(daily, ApplyMode::Daily).unwrap();
        let strong = core
            .resolve_profile(&ProfileId::new("rtx50-gddr7-power-3-high").unwrap())
            .unwrap();
        core.start_stress_test(StressDefinition {
            scene: Default::default(),
            profile: strong.clone(),
            minutes: 10,
        })
        .unwrap();
        wait_for("the stress load", || {
            matches!(core.bench_progress().step, BenchStep::Stressing { .. })
        });
        assert_eq!(
            tuning(&core),
            ActiveTuningState::SessionActive {
                profile_id: strong.id.clone()
            }
        );
        // One job at a time: no benchmark while the stress test runs.
        assert!(core.start_benchmark(game_capture(strong)).is_err());
        let summary = core.state_sync_summary();
        assert!(summary.stress_active && summary.capture_active);
        assert_eq!(
            crate::tray_model::tray_status_text(&summary),
            "Stress test running"
        );

        assert!(core.abort_benchmark_and_wait());
        assert_eq!(
            tuning(&core),
            ActiveTuningState::DailyActive {
                profile_id: daily_id
            }
        );
        let records = core.stress_results();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, StressStatus::Stopped);
        core.delete_stress_result(&records[0].id).unwrap();
        assert!(core.stress_results().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ws_stop_cancels_a_quick_capture_that_found_no_game() {
        let (core, _svc, dir) = temp_core("quick");
        assert!(core.start_benchmark_capture());
        assert_eq!(core.bench_progress().kind, SessionKind::QuickCapture);
        // A second start while a job runs does nothing.
        assert!(!core.start_benchmark_capture());
        assert!(core.stop_benchmark_capture());
        assert!(!core.bench_running());
        assert!(core.benchmark_sessions().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn capture_indicator_only_during_game_capture_steps() {
        let mut p = BenchProgress {
            running: true,
            mode: Some(BenchMode::Workload),
            step: BenchStep::Measuring {
                phase: 1,
                elapsed_s: 3,
                total_s: 20,
            },
            ..Default::default()
        };
        assert!(capture_indicator(&p).is_none());
        p.mode = Some(BenchMode::GameCapture);
        p.kind = SessionKind::QuickCapture;
        p.step = BenchStep::Capturing {
            elapsed_s: 12,
            total_s: None,
        };
        let ind = capture_indicator(&p).unwrap();
        assert!(ind.recording);
        assert_eq!(ind.elapsed_s, 12);
        assert!(ind.step.is_empty());
        p.running = false;
        assert!(capture_indicator(&p).is_none());
    }
}
