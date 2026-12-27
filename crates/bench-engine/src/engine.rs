//! Benchmark orchestrator, written as straight-line code over three seams:
//!
//! * [`BenchService`] — `hw-service` over the pipe. Measured runs are always applied as
//!   `Session`; only the final restore re-applies a Daily profile as Daily.
//! * [`BenchEnv`] — clock, boot time, progress publishing and one ordered event stream
//!   (telemetry, frames, capture triggers, workload messages, abort).
//! * [`WorkloadHost`] — the separate, unelevated `millivolt-bench.exe` process (Mode B).
//!
//! Flow per queue: preflight → reference curve (only if none is stored, at stock + idle + cool)
//! → round-robin runs (apply Session → persist in-flight marker → equalize → measure → post-run
//! checks → commit) → restore the prior tuning. A run's data stays in memory until it commits,
//! so an interruption can never leave partial data as a result.

use std::collections::VecDeque;

use millivolt_shared::{
    ActiveTuningState, ApplyMode, BENCH_SCHEMA_VERSION, BenchMode, BenchProgress,
    BenchQueueDefinition, BenchSession, BenchStep, BenchTelemetrySample, CurveSpec, FrameBatch,
    FrameSample, GpuSelector, MemorySpec, PriorTuning, ProfileId, ProfileResult, ReferenceWait,
    RestoreStatus, RunRecord, RunSamples, SafetyState, ServiceError, ServiceState, SessionAnalysis,
    SessionKind, SessionStatus, StorageHealth, TelemetrySnapshot, TuningProfile, UnstableReason,
    WorkloadCommand, WorkloadEvent, WorkloadPreset, tuning_fingerprint,
};
use tracing::{info, warn};

use crate::analysis::analyze_session;
use crate::metrics::compute_run_metrics;
use crate::store::{BenchStore, InFlightRun, PlannedRun, QueueFile};
use crate::time::compact_unix_utc;

/// Temperature settling window (thermal equalization): ≤ 2 °C change over 30 s
/// (allowing normal ±1 °C fan hysteresis on air-cooled GPUs), measured for at least 30 s.
pub const SETTLE_WINDOW_MS: u64 = 30_000;
/// Minimum warm-up time before a benchmark can declare temperature settled.
pub const SETTLE_MIN_MS: u64 = 30_000;
pub const SETTLE_RANGE_C: f32 = 2.0;
/// Mode B warm-up limit; a run that hits it is flagged "not settled". Auto-tune uses it for
/// every comparison: a warm card settles within the 30 s minimum anyway, and a card that cooled
/// during a low-power verification needs longer (Efficiency on the reference card: 63 to 59 °C).
pub const WARMUP_MAX_MS: u64 = 120_000;
/// Reference curve (captured only at stock, idle and cool): the card counts as idle when its median GPU
/// usage over the last 10 s is at most 15 % (a desktop with a few open windows, not a game)…
pub const REFERENCE_IDLE_WINDOW_MS: u64 = 10_000;
pub const REFERENCE_IDLE_USAGE_PCT: f32 = 15.0;
/// …and cool when it is at most 60 °C, or once its temperature has stopped falling
/// (≤ 1 °C over 30 s, at least 20 s of data).
pub const REFERENCE_COOL_C: f32 = 60.0;
pub const REFERENCE_SETTLE_WINDOW_MS: u64 = 30_000;
pub const REFERENCE_SETTLE_MIN_MS: u64 = 20_000;
pub const REFERENCE_SETTLE_RANGE_C: f32 = 1.0;
/// After this long an idle card is captured even if still warm; a card that never went idle
/// pauses the queue.
pub const REFERENCE_MAX_WAIT_MS: u64 = 180_000;
/// The workload must report `Ready` within this time.
pub const WORKLOAD_READY_TIMEOUT_MS: u64 = 30_000;
/// Extra time after the planned phases before the workload counts as hung.
pub const WORKLOAD_GRACE_MS: u64 = 30_000;
/// Pause after a measurement so a driver-reset event reaches the service before the checks.
pub const POST_RUN_SETTLE_MS: u64 = 3_000;
/// After a failed trial, the next one starts once the card reads idle (the reference curve's
/// idle rule) on fresh readings: right after a driver reset the driver may still refuse a new
/// device ("Parent device is lost") and report the card busy. A card that doesn't settle within
/// this time pauses the search.
pub const RECOVERY_MAX_WAIT_MS: u64 = 120_000;
/// Mode B preflight: GPU usage above this (median over 5 s) means something else is running.
pub const BUSY_CHECK_MS: u64 = 5_000;
pub const BUSY_USAGE_PCT: f32 = 30.0;
/// Boot times derived from uptime jitter by about a second.
pub const SAME_BOOT_TOLERANCE_S: u64 = 10;
/// Quick captures stop by themselves after 10 minutes.
pub const QUICK_CAPTURE_MAX_S: u32 = 600;
/// A quick capture waits this long for the first telemetry with a tracked game.
pub const QUICK_CAPTURE_TELEMETRY_WAIT_MS: u64 = 3_000;

/// `hw-service` operations the engine needs (implemented over the pipe by the desktop backend).
pub trait BenchService: Send {
    fn state(&self) -> Result<ServiceState, ServiceError>;
    /// Applies a profile; a read-back mismatch is `Err(ServiceError::ApplyMismatch)`.
    /// Returns the service's new `tuning_revision`.
    fn apply(&self, profile: &TuningProfile, mode: ApplyMode) -> Result<u64, ServiceError>;
    /// Applies a profile only when the service's `tuning_revision` matches `expected_revision`.
    fn apply_if_revision(
        &self,
        profile: &TuningProfile,
        mode: ApplyMode,
        expected_revision: u64,
    ) -> Result<u64, ServiceError>;
    /// Resets to stock (Session mode except under Safe Mode). Returns the new `tuning_revision`.
    fn reset_to_stock(&self) -> Result<u64, ServiceError>;
    /// Resets to stock only when the service's `tuning_revision` matches `expected_revision`.
    fn reset_to_stock_if_revision(&self, expected_revision: u64) -> Result<u64, ServiceError>;
    fn capture_reference_curve(&self) -> Result<(), ServiceError>;
    /// `VerifyActiveTuning`: the read-back result and the tuning the service now records.
    fn verify(&self) -> Result<TuningCheck, ServiceError>;
}

/// Stock after putting back an earlier profile failed. The failed attempt can itself have moved the
/// revision on: the service then says the card is unconfirmed, or already took it to Stock. Any
/// other new revision is someone else's change and is left alone (`StaleTuningRevision`).
pub(crate) fn reset_after_failed_restore(
    service: &dyn BenchService,
    expected_revision: u64,
) -> Result<u64, ServiceError> {
    let revision = match service.state() {
        Ok(s) if s.tuning_revision == expected_revision => expected_revision,
        Ok(s) => match s.active_tuning {
            ActiveTuningState::Stock => return Ok(s.tuning_revision),
            ActiveTuningState::ApplyMismatch { .. } => s.tuning_revision,
            _ => expected_revision,
        },
        Err(_) => expected_revision,
    };
    service.reset_to_stock_if_revision(revision)
}

/// Result of a `VerifyActiveTuning` read-back.
#[derive(Clone, Debug, PartialEq)]
pub struct TuningCheck {
    /// The card still carries the tuning the service recorded.
    pub matched: bool,
    pub detail: Option<String>,
    /// What the service records as applied (after the check).
    pub active: ActiveTuningState,
    /// Service tuning revision observed during verification.
    pub tuning_revision: u64,
}

/// What a post-run read-back says about the profile under test.
enum Readback {
    /// The profile is still applied.
    Same,
    /// The profile silently went away (the driver reverted it).
    Reverted(Option<String>),
    /// Someone changed the tuning during the run (Reset GPU to Stock from the jump list or
    /// CLI, another apply): the run measured something else.
    ChangedElsewhere,
}

/// Shown when the tuning was changed outside a running benchmark or stress test.
pub const CHANGED_ELSEWHERE: &str = "The card's settings were changed outside Millivolt's test \
     (for example with Reset GPU to Stock), so the run was discarded. Your change was kept.";

/// Clock, boot time, progress sink and the single ordered event stream.
pub trait BenchEnv: Send {
    /// Model reported by the tuner for GPU 0.
    fn tuned_gpu_name(&self) -> Option<String> {
        None
    }
    fn measurement_context(&self) -> millivolt_shared::MeasurementContext {
        millivolt_shared::MeasurementContext::current(None)
    }
    fn now_ms(&self) -> u64;
    fn sample_ms(&self, _snap: &TelemetrySnapshot) -> u64 {
        self.now_ms()
    }
    /// UNIX time this Windows boot started (now − uptime).
    fn boot_time_unix_s(&self) -> u64;
    /// Next event, or `None` once `deadline_ms` has passed.
    fn next_event(&mut self, deadline_ms: u64) -> Option<BenchEvent>;
    fn publish(&mut self, progress: &BenchProgress);
    /// Additional context for Auto-tune progress. None denotes the Stock baseline.
    fn tuning_trial(
        &mut self,
        _trial: Option<&crate::auto_tune::Trial>,
        _memory_limit: Option<i32>,
        _verified: &[crate::auto_tune::Recommendation],
    ) {
    }
    /// Check that driver-recovery protection (the keepalive workload) is running.
    /// Auto-tune requires this before starting each trial (Decision 5).
    fn check_driver_recovery_protection(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The Mode B workload process.
pub trait WorkloadHost: Send {
    fn start(&mut self, scene: millivolt_shared::WorkloadScene) -> Result<(), String>;
    fn send(&mut self, cmd: &WorkloadCommand) -> Result<(), String>;
    /// Ends the process (idempotent).
    fn kill(&mut self);
}

/// Inputs to the engine.
#[derive(Clone, Debug, PartialEq)]
pub enum BenchEvent {
    Telemetry(Box<TelemetrySnapshot>),
    /// PresentMon frames of the tracked game (Mode A).
    Frames(FrameBatch),
    /// Hotkey / WS `start_benchmark_capture`.
    CaptureStart,
    /// Hotkey / WS `stop_benchmark_capture`.
    CaptureStop,
    Abort,
    /// Answer to "Did the game crash?".
    GameCrashAnswer {
        crashed: bool,
    },
    Workload(WorkloadEvent),
    /// The workload process ended (pipe closed).
    WorkloadExited,
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BenchOutcome {
    Completed {
        session_id: String,
    },
    Aborted {
        session_id: String,
    },
    Paused {
        session_id: String,
        reason: String,
    },
    /// Nothing was started (preflight, validation, nothing to resume…).
    Refused(String),
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Refuse Mode B while another app keeps the GPU busy (off in mock mode).
    pub gpu_busy_check: bool,
    /// Longest Mode B warm-up (shortened in mock mode, whose temperature never settles).
    pub warmup_max_ms: u64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            gpu_busy_check: true,
            warmup_max_ms: WARMUP_MAX_MS,
        }
    }
}

/// Why the run loop stopped early.
enum Stop {
    Abort,
    Pause(String),
    /// The tuning was changed from outside: stop without restoring anything over that change.
    Changed,
}

/// Result of one measurement attempt.
enum Measure {
    Done(Measured),
    Unstable(UnstableReason),
    /// No data and no proof of instability; a second one marks the profile Unstable.
    Failed(String),
    /// Discard and retry without counting (user stopped early, game closed normally).
    Discard(String),
}

struct Measured {
    frames: Vec<FrameSample>,
    /// Telemetry for the averages (Mode B: Phase 2 only).
    avg_telemetry: Vec<BenchTelemetrySample>,
    /// Everything recorded during the measurement.
    all_telemetry: Vec<BenchTelemetrySample>,
    settled: bool,
    start_temp_c: Option<f32>,
    game_exe: Option<String>,
}

enum RunOutcome {
    Committed,
    Unstable(UnstableReason),
    Reverted,
    Failed(String),
    Discard(String),
}

struct Run {
    session: BenchSession,
    queue: QueueFile,
    /// Read-back retries used for the plan entry at `queue.cursor`.
    retries_at_cursor: u32,
}

/// The orchestrator; one instance per job (start, resume, discard, quick capture).
pub struct BenchEngine {
    service: Box<dyn BenchService>,
    env: Box<dyn BenchEnv>,
    workload: Box<dyn WorkloadHost>,
    store: BenchStore,
    config: EngineConfig,
    progress: BenchProgress,
    last: Option<TelemetrySnapshot>,
    temps: VecDeque<(u64, f32)>,
    /// Why the last Auto-tune measurement was incomplete, in words for the pause message.
    incomplete: Option<&'static str>,
}

impl BenchEngine {
    pub fn new(
        service: Box<dyn BenchService>,
        env: Box<dyn BenchEnv>,
        workload: Box<dyn WorkloadHost>,
        store: BenchStore,
        config: EngineConfig,
    ) -> Self {
        Self {
            service,
            env,
            workload,
            store,
            config,
            progress: BenchProgress::default(),
            last: None,
            temps: VecDeque::new(),
            incomplete: None,
        }
    }

    pub fn progress(&self) -> &BenchProgress {
        &self.progress
    }

    // -----------------------------------------------------------------------------------------
    // Jobs
    // -----------------------------------------------------------------------------------------

    /// Starts a new queue. `prior` is the tuning to restore afterwards.
    pub fn start_queue(&mut self, def: BenchQueueDefinition, prior: PriorTuning) -> BenchOutcome {
        if let Err(e) = def.validate() {
            return self.refuse(e.to_string());
        }
        match self.store.load_queue() {
            Ok(Some(_)) => {
                return self
                    .refuse("A paused benchmark is waiting. Resume or discard it first.".into());
            }
            Ok(None) => {}
            Err(e) => {
                warn!(error = %e, "quarantining unreadable queue.json");
                let _ = self.store.quarantine_queue();
            }
        }
        self.progress = BenchProgress {
            mode: Some(def.mode),
            step: BenchStep::Preparing,
            running: true,
            ..Default::default()
        };
        self.publish();
        let st = match self.preflight(def.mode) {
            Ok(st) => st,
            Err(msg) => return self.refuse(msg),
        };

        let (session, queue) = self.build(def, prior, st.tuning_revision);
        if let Err(e) = self
            .store
            .save_session(&session)
            .and_then(|()| self.store.save_queue(&queue))
        {
            return self.refuse(format!("Couldn't save the benchmark queue: {e}"));
        }
        info!(session = %session.id, runs = queue.plan.len(), "benchmark queue started");
        self.run_plan(Run {
            session,
            queue,
            retries_at_cursor: 0,
        })
    }

    /// Resumes a paused queue from where it stopped.
    pub fn resume(&mut self) -> BenchOutcome {
        let (mut session, mut queue) = match self.load_paused() {
            Ok(v) => v,
            Err(msg) => return self.refuse(msg),
        };
        let mut context = self.env.measurement_context();
        context.workload_revision = session.definition.scene.revision();
        if session.results.iter().all(|r| r.runs.is_empty()) {
            session.context = Some(context);
        } else if context.gpu_hash.is_none()
            && session
                .context
                .as_ref()
                .is_some_and(|c| c.gpu_hash.is_some())
        {
            // NVML can fail briefly while the driver recovers.
            return self.refuse_keep_paused(
                "Millivolt couldn't read the graphics card's identity, which can happen right after a driver reset. Try Resume again in a moment.".into(),
            );
        } else if session.context.as_ref() != Some(&context) {
            return self.refuse_keep_paused("The GPU, driver or measurement method changed. Finish this queue and start a new one.".into());
        }
        self.progress = BenchProgress {
            session_id: Some(session.id.clone()),
            mode: Some(session.definition.mode),
            step: BenchStep::Preparing,
            running: true,
            ..Default::default()
        };
        self.publish();
        if let Err(msg) = self.preflight(session.definition.mode) {
            return self.refuse_keep_paused(msg);
        }
        // A paused queue may span a reset, a new profile or a reboot.
        let st = match self.service.state() {
            Ok(st) => st,
            Err(e) => {
                return self.refuse_keep_paused(format!("Couldn't read the current tuning: {e}"));
            }
        };
        queue.prior = match (st.active_tuning, st.session_profile) {
            (ActiveTuningState::Stock, _) => PriorTuning::Stock,
            (ActiveTuningState::DailyActive { profile_id }, _) if !st.daily_paused => {
                PriorTuning::Daily { profile_id }
            }
            (ActiveTuningState::SessionActive { profile_id }, Some(profile))
                if profile.id == profile_id =>
            {
                PriorTuning::Session { profile }
            }
            _ => {
                return self.refuse_keep_paused(
                    "Couldn't confirm the current tuning. Check the card before resuming.".into(),
                );
            }
        };
        queue.prior_boot_time_unix_s = self.env.boot_time_unix_s();
        queue.prior_revision = Some(st.tuning_revision);
        queue.last_owned_revision = None;
        queue.ownership_lost = false;
        queue.restore_status = RestoreStatus::None;
        if let Err(e) = self.store.save_queue(&queue) {
            return self.refuse_keep_paused(format!("Couldn't save the benchmark queue: {e}"));
        }
        self.run_plan(Run {
            session,
            queue,
            retries_at_cursor: 0,
        })
    }

    /// Keep completed results and retry cleanup only for a remaining test profile.
    pub fn discard_paused(&mut self) -> BenchOutcome {
        let (mut session, mut queue) = match self.load_paused() {
            Ok(v) => v,
            Err(msg) => return self.refuse(msg),
        };
        self.progress.running = true;
        // Finish only retries cleanup if cleanup is still pending and this queue still owns the card.
        let notice = if queue.restore_status == RestoreStatus::Pending
            || (queue.restore_status == RestoreStatus::None && queue.last_owned_revision.is_some())
        {
            self.restore_after_queue(&session, &mut queue)
        } else {
            None
        };
        session.status = SessionStatus::Aborted;
        session.finished_unix_s = Some(self.now_s());
        analyze_session(&mut session);
        let save_err = self
            .store
            .save_session(&session)
            .err()
            .map(|e| format!("Couldn't save the benchmark results: {e}"));
        if queue.restore_status == RestoreStatus::Pending {
            let _ = self.store.save_queue(&queue);
        } else {
            let _ = self.store.clear_queue();
        }
        self.finish_progress(notice.or(save_err));
        BenchOutcome::Aborted {
            session_id: session.id,
        }
    }

    /// Puts back the tuning from before an interrupted queue and leaves it paused, so a crash
    /// mid-run doesn't leave the tested profile on the card until the user comes back to it.
    /// Resuming applies each run's profile again.
    pub fn restore_paused(&mut self) -> BenchOutcome {
        let (session, mut queue) = match self.load_paused() {
            Ok(v) => v,
            Err(msg) => return self.refuse(msg),
        };
        let is_finished = matches!(
            session.status,
            SessionStatus::Completed | SessionStatus::Aborted
        );
        let paused_reason = match &session.status {
            SessionStatus::Paused { reason } => Some(reason.clone()),
            _ if is_finished && queue.restore_status == RestoreStatus::Pending => None,
            _ => return self.refuse("The benchmark isn't paused.".into()),
        };
        self.progress = BenchProgress {
            session_id: Some(session.id.clone()),
            mode: Some(session.definition.mode),
            running: true,
            ..Default::default()
        };
        let notice = self.restore_after_queue(&session, &mut queue);
        if is_finished && queue.restore_status != RestoreStatus::Pending {
            let _ = self.store.clear_queue();
            info!(session = %session.id, "pending restore for finished queue completed");
            self.finish_progress(notice);
            return if matches!(session.status, SessionStatus::Aborted) {
                BenchOutcome::Aborted {
                    session_id: session.id,
                }
            } else {
                BenchOutcome::Completed {
                    session_id: session.id,
                }
            };
        }
        let _ = self.store.save_queue(&queue);
        info!(session = %session.id, status = ?queue.restore_status, "interrupted queue recovery checked");
        self.finish_progress(notice);
        if let Some(reason) = paused_reason {
            self.progress.paused = Some(reason.clone());
            self.publish();
            BenchOutcome::Paused {
                session_id: session.id,
                reason,
            }
        } else {
            self.publish();
            BenchOutcome::Completed {
                session_id: session.id,
            }
        }
    }

    /// A single capture of the current settings (hotkey / WS without a queue). Runs until
    /// `CaptureStop` (at least 10 s) or 10 minutes.
    pub fn quick_capture(&mut self) -> BenchOutcome {
        let initial = match self.service.state() {
            Ok(state) => state,
            Err(e) => return self.refuse(format!("Could not read the active tuning. {e}")),
        };
        let profile = match initial.active_tuning {
            ActiveTuningState::Stock => stock_profile(),
            _ => match initial.applied_profile() {
                Some(profile) => profile.clone(),
                None => {
                    return self.refuse(
                        "Cannot confirm the active profile. Check Tuning before capturing.".into(),
                    );
                }
            },
        };
        let now_s = self.now_s();
        let mut session = BenchSession {
            context: Some(self.env.measurement_context()),
            app_version: Some(millivolt_shared::APP_VERSION.into()),
            schema_version: BENCH_SCHEMA_VERSION,
            id: self.new_session_id("quick", now_s),
            kind: SessionKind::QuickCapture,
            created_unix_s: now_s,
            finished_unix_s: None,
            status: SessionStatus::Running,
            definition: BenchQueueDefinition {
                mode: BenchMode::GameCapture,
                profiles: vec![profile.clone()],
                runs_per_profile: 1,
                capture_s: None,
                workload: WorkloadPreset::Standard,
                scene: Default::default(),
            },
            gpu_name: None,
            workload_adapter: None,
            results: vec![ProfileResult::new(profile.clone())],
            analysis: SessionAnalysis::default(),
        };
        self.progress = BenchProgress {
            session_id: Some(session.id.clone()),
            kind: SessionKind::QuickCapture,
            mode: Some(BenchMode::GameCapture),
            step: BenchStep::Preparing,
            running: true,
            profile_name: Some(profile.name),
            profile_index: 1,
            profile_count: 1,
            run_number: 1,
            runs_per_profile: 1,
            total_runs: 1,
            ..Default::default()
        };
        self.publish();
        let started = now_s;
        let baseline_reset = initial.last_driver_reset_unix_s;
        let measured = match self.measure_capture(
            None,
            Some(QUICK_CAPTURE_MAX_S),
            started,
            baseline_reset,
            true,
        ) {
            Ok(m) => m,
            Err(Stop::Abort) => {
                self.finish_routine("Capture cancelled.");
                return BenchOutcome::Aborted {
                    session_id: session.id,
                };
            }
            Err(Stop::Pause(msg)) => return self.refuse(msg),
            Err(Stop::Changed) => return self.refuse(CHANGED_ELSEWHERE.into()),
        };
        match measured {
            Measure::Done(m) => {
                if self
                    .driver_reset_since(started, baseline_reset)
                    .unwrap_or(false)
                {
                    session.results[0].unstable = Some(UnstableReason::DriverReset);
                } else {
                    match self.service.verify() {
                        Ok(check)
                            if check.matched
                                && check.tuning_revision == initial.tuning_revision
                                && check.active == initial.active_tuning => {}
                        Ok(_) => {
                            return self.refuse(
                                "Tuning changed during capture. The run was discarded.".into(),
                            );
                        }
                        Err(e) => {
                            return self
                                .refuse(format!("Could not verify tuning after capture. {e}"));
                        }
                    }
                    session.gpu_name = self.last.as_ref().map(|s| s.gpu.name.clone());
                    let run_id = format!("p0-r1-{started}");
                    if let Err(e) = self.commit(&mut session, 0, 1, &run_id, started, m) {
                        return self.refuse(e);
                    }
                }
            }
            Measure::Unstable(reason) => session.results[0].unstable = Some(reason),
            Measure::Failed(msg) | Measure::Discard(msg) => return self.refuse(msg),
        }
        session.status = SessionStatus::Completed;
        session.finished_unix_s = Some(self.now_s());
        analyze_session(&mut session);
        if let Err(e) = self.store.save_session(&session) {
            return self.refuse(format!("Couldn't save the capture: {e}"));
        }
        self.finish_routine("Capture saved.");
        BenchOutcome::Completed {
            session_id: session.id,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Queue
    // -----------------------------------------------------------------------------------------

    fn build(
        &self,
        def: BenchQueueDefinition,
        prior: PriorTuning,
        prior_revision: u64,
    ) -> (BenchSession, QueueFile) {
        let now_s = self.now_s();
        let stock = def
            .profiles
            .iter()
            .find(|p| p.is_stock())
            .cloned()
            .unwrap_or_else(stock_profile);
        let mut profiles = vec![stock];
        profiles.extend(def.profiles.iter().filter(|p| !p.is_stock()).cloned());
        let plan = (1..=def.runs_per_profile)
            .flat_map(|run_number| {
                let count = profiles.len();
                (0..count).map(move |index| PlannedRun {
                    profile_index: if run_number % 2 == 0 {
                        count - 1 - index
                    } else {
                        index
                    },
                    run_number,
                })
            })
            .collect();
        let id = self.new_session_id("bench", now_s);
        let session = BenchSession {
            context: Some(millivolt_shared::MeasurementContext {
                workload_revision: def.scene.revision(),
                ..self.env.measurement_context()
            }),
            app_version: Some(millivolt_shared::APP_VERSION.into()),
            schema_version: BENCH_SCHEMA_VERSION,
            id: id.clone(),
            kind: SessionKind::Queue,
            created_unix_s: now_s,
            finished_unix_s: None,
            status: SessionStatus::Running,
            gpu_name: self.last.as_ref().map(|s| s.gpu.name.clone()),
            workload_adapter: None,
            results: profiles.iter().cloned().map(ProfileResult::new).collect(),
            definition: BenchQueueDefinition { profiles, ..def },
            analysis: SessionAnalysis::default(),
        };
        let queue = QueueFile {
            schema_version: BENCH_SCHEMA_VERSION,
            session_id: id,
            plan,
            cursor: 0,
            prior,
            prior_boot_time_unix_s: self.env.boot_time_unix_s(),
            in_flight: None,
            prior_revision: Some(prior_revision),
            last_owned_revision: None,
            ownership_lost: false,
            restore_status: RestoreStatus::None,
        };
        (session, queue)
    }

    fn new_session_id(&self, prefix: &str, now_s: u64) -> String {
        let base = format!("{prefix}-{}", compact_unix_utc(now_s));
        if self.store.load_session(&base).is_err() {
            return base;
        }
        (2..100)
            .map(|n| format!("{base}-{n}"))
            .find(|id| self.store.load_session(id).is_err())
            .unwrap_or_else(|| format!("{base}-x"))
    }

    fn load_paused(&self) -> Result<(BenchSession, QueueFile), String> {
        let queue = match self.store.load_queue() {
            Ok(Some(q)) => q,
            Ok(None) => return Err("There is no paused benchmark.".into()),
            Err(e) => {
                let _ = self.store.quarantine_queue();
                return Err(format!("The paused benchmark can't be read: {e}"));
            }
        };
        let session = self
            .store
            .load_session(&queue.session_id)
            .map_err(|e| format!("The paused benchmark's results can't be read: {e}"))?;
        if let Err(msg) = queue.validate_against(&session) {
            warn!(error = %msg, session = %session.id, "quarantining invalid queue.json");
            let _ = self.store.quarantine_queue();
            return Err(format!("The paused benchmark is invalid: {msg}"));
        }
        Ok((session, queue))
    }

    fn run_plan(&mut self, mut run: Run) -> BenchOutcome {
        run.session.status = SessionStatus::Running;
        self.progress.session_id = Some(run.session.id.clone());
        self.progress.mode = Some(run.session.definition.mode);
        self.progress.running = true;
        self.progress.paused = None;
        let _ = self.store.save_session(&run.session);

        let result = self.run_entries(&mut run);
        self.workload.kill();
        run.queue.in_flight = None;
        let id = run.session.id.clone();
        match result {
            Ok(()) => {
                // Save restoration intent before marking the queue finished.
                run.queue.restore_status = RestoreStatus::Pending;
                let _ = self.store.save_queue(&run.queue);
                let notice = self.restore_after_queue(&run.session, &mut run.queue);
                run.session.status = SessionStatus::Completed;
                run.session.finished_unix_s = Some(self.now_s());
                analyze_session(&mut run.session);
                let save_err = self
                    .store
                    .save_session(&run.session)
                    .err()
                    .map(|e| format!("Couldn't save the benchmark results: {e}"));
                if run.queue.restore_status == RestoreStatus::Pending {
                    let _ = self.store.save_queue(&run.queue);
                } else {
                    let _ = self.store.clear_queue();
                }
                info!(session = %id, restore = ?run.queue.restore_status, "benchmark queue completed");
                match notice.or(save_err) {
                    Some(n) => self.finish_progress(Some(n)),
                    None => self.finish_routine("Benchmark finished."),
                }
                BenchOutcome::Completed { session_id: id }
            }
            Err(Stop::Abort) => {
                run.queue.restore_status = RestoreStatus::Pending;
                let _ = self.store.save_queue(&run.queue);
                let notice = self.restore_after_queue(&run.session, &mut run.queue);
                run.session.status = SessionStatus::Aborted;
                run.session.finished_unix_s = Some(self.now_s());
                analyze_session(&mut run.session);
                let save_err = self
                    .store
                    .save_session(&run.session)
                    .err()
                    .map(|e| format!("Couldn't save the benchmark results: {e}"));
                if run.queue.restore_status == RestoreStatus::Pending {
                    let _ = self.store.save_queue(&run.queue);
                } else {
                    let _ = self.store.clear_queue();
                }
                info!(session = %id, restore = ?run.queue.restore_status, "benchmark queue aborted");
                match notice.or(save_err) {
                    Some(n) => self.finish_progress(Some(n)),
                    None => self.finish_routine("Benchmark stopped."),
                }
                BenchOutcome::Aborted { session_id: id }
            }
            Err(Stop::Changed) => {
                // The user's own change (e.g. Reset GPU to Stock) wins: nothing is restored.
                warn!(session = %id, "tuning changed outside the benchmark; pausing without a restore");
                run.queue.ownership_lost = true;
                run.queue.restore_status = RestoreStatus::Superseded;
                let reason = CHANGED_ELSEWHERE.to_string();
                run.session.status = SessionStatus::Paused {
                    reason: reason.clone(),
                };
                analyze_session(&mut run.session);
                let _ = self.store.save_session(&run.session);
                let _ = self.store.save_queue(&run.queue);
                self.finish_progress(Some(reason.clone()));
                self.progress.paused = Some(reason.clone());
                self.publish();
                BenchOutcome::Paused {
                    session_id: id,
                    reason,
                }
            }
            Err(Stop::Pause(reason)) => {
                warn!(session = %id, %reason, "benchmark queue paused");
                // Save restoration intent before pausing so a crash during cleanup still retries.
                run.queue.restore_status = RestoreStatus::Pending;
                let _ = self.store.save_queue(&run.queue);
                // Never leave a profile under test on the card while nobody watches.
                let notice = self.restore_after_queue(&run.session, &mut run.queue);
                run.session.status = SessionStatus::Paused {
                    reason: reason.clone(),
                };
                analyze_session(&mut run.session);
                let _ = self.store.save_session(&run.session);
                let _ = self.store.save_queue(&run.queue);
                self.finish_progress(notice);
                self.progress.paused = Some(reason.clone());
                self.publish();
                BenchOutcome::Paused {
                    session_id: id,
                    reason,
                }
            }
        }
    }

    fn run_entries(&mut self, run: &mut Run) -> Result<(), Stop> {
        if let Some(rev) = self.ensure_reference_curve()? {
            run.queue.last_owned_revision = Some(rev);
            self.save_queue(run)?;
        }
        while run.queue.cursor < run.queue.plan.len() {
            let idx = run.queue.cursor;
            let planned = run.queue.plan[idx];
            let pi = planned.profile_index;
            if run.session.results[pi].unstable.is_some() {
                advance(run);
                self.save_queue(run)?;
                continue;
            }
            let outcome = self.execute_run(run, idx)?;
            run.queue.in_flight = None;
            let name = run.session.results[pi].profile.name.clone();
            match outcome {
                RunOutcome::Committed => advance(run),
                RunOutcome::Unstable(reason) => {
                    self.mark_unstable(run, pi, reason);
                    advance(run);
                    // Save the Unstable mark at once before waiting for the driver to settle.
                    analyze_session(&mut run.session);
                    self.store.save_session(&run.session).map_err(|e| {
                        Stop::Pause(format!("Couldn't save the benchmark results: {e}"))
                    })?;
                    self.save_queue(run)?;
                    // Let the driver recover from a reset before the next workload run starts.
                    // A game capture measures the user's game, which keeps the card busy.
                    if run.session.definition.mode == BenchMode::Workload
                        && run.queue.cursor < run.queue.plan.len()
                    {
                        self.wait_until_idle()?;
                    }
                    continue;
                }
                RunOutcome::Reverted => {
                    if run.retries_at_cursor == 0 {
                        run.retries_at_cursor = 1;
                        self.notice(format!(
                            "{name}: the settings were gone after the run, so it was discarded and will run again."
                        ));
                    } else {
                        self.mark_unstable(run, pi, UnstableReason::SettingsReverted);
                        advance(run);
                    }
                }
                RunOutcome::Failed(msg) => {
                    let result = &mut run.session.results[pi];
                    result.failed_attempts += 1;
                    if result.failed_attempts >= 2 {
                        self.mark_unstable(run, pi, UnstableReason::WorkloadFailed);
                        advance(run);
                    } else {
                        self.notice(format!(
                            "{name}: {msg} The run was discarded and will run again."
                        ));
                    }
                }
                RunOutcome::Discard(msg) => self.notice(msg),
            }
            analyze_session(&mut run.session);
            self.store
                .save_session(&run.session)
                .map_err(|e| Stop::Pause(format!("Couldn't save the benchmark results: {e}")))?;
            self.save_queue(run)?;
        }
        Ok(())
    }

    fn execute_run(&mut self, run: &mut Run, idx: usize) -> Result<RunOutcome, Stop> {
        let planned = run.queue.plan[idx];
        let pi = planned.profile_index;
        let profile = run.session.results[pi].profile.clone();
        let def = run.session.definition.clone();
        self.progress.profile_name = Some(profile.name.clone());
        self.progress.profile_index = pi + 1;
        self.progress.profile_count = run.session.results.len();
        self.progress.run_number = planned.run_number;
        self.progress.runs_per_profile = def.runs_per_profile;
        self.progress.completed_runs = idx;
        self.progress.total_runs = run.queue.plan.len();
        self.progress.step = BenchStep::Applying;
        self.publish();

        // Capture the driver-reset baseline before applying so any reset during apply or run
        // is caught even across sub-second clock skew.
        let baseline_reset = self.service_state()?.last_driver_reset_unix_s;
        // The run is recorded as in flight before the apply, so a crash or driver reset caused by
        // the apply itself still belongs to this run.
        let started = self.now_s();
        let run_id = format!("p{pi}-r{}-{started}", planned.run_number);
        run.queue.in_flight = Some(InFlightRun {
            plan_index: idx,
            run_id: run_id.clone(),
            started_unix_s: started,
            boot_time_unix_s: self.env.boot_time_unix_s(),
            baseline_driver_reset_unix_s: baseline_reset,
        });
        self.save_queue(run)?;
        let owned_rev = match self.service.apply(&profile, ApplyMode::Session) {
            Ok(rev) => {
                run.queue.last_owned_revision = Some(rev);
                run.queue.ownership_lost = false;
                self.save_queue(run)?;
                rev
            }
            Err(ServiceError::ApplyMismatch { .. }) => {
                if self.driver_reset_since(started, baseline_reset)? {
                    return Ok(RunOutcome::Unstable(UnstableReason::DriverReset));
                }
                return Ok(RunOutcome::Reverted);
            }
            Err(ServiceError::SafeModeActive) => {
                return Err(Stop::Pause(
                    "Safe mode was turned on. Leave safe mode, then resume.".into(),
                ));
            }
            Err(e) => {
                if self
                    .driver_reset_since(started, baseline_reset)
                    .unwrap_or(false)
                {
                    return Ok(RunOutcome::Unstable(UnstableReason::DriverReset));
                }
                return Err(Stop::Pause(format!("Couldn't apply {}: {e}", profile.name)));
            }
        };

        let measured = match def.mode {
            BenchMode::GameCapture => {
                self.measure_capture(def.capture_s, None, started, baseline_reset, false)?
            }
            BenchMode::Workload => {
                let gpu = self.expected_adapter()?;
                if run
                    .session
                    .gpu_name
                    .as_ref()
                    .is_some_and(|prior| !prior.trim().eq_ignore_ascii_case(gpu.trim()))
                {
                    return Err(Stop::Pause(
                        "The graphics card changed. Start a new queue.".into(),
                    ));
                }
                run.session.gpu_name = Some(gpu.clone());
                let m = self.measure_workload(
                    def.scene,
                    def.workload,
                    &mut run.session.workload_adapter,
                    Some(&gpu),
                    self.config.warmup_max_ms,
                );
                self.workload.kill();
                m?
            }
        };
        let measured = match measured {
            Measure::Done(m) => m,
            Measure::Unstable(reason) => return Ok(RunOutcome::Unstable(reason)),
            Measure::Failed(msg) => {
                // A driver reset explains a workload that died.
                if self.driver_reset_since(started, baseline_reset)? {
                    return Ok(RunOutcome::Unstable(UnstableReason::DriverReset));
                }
                return Ok(RunOutcome::Failed(msg));
            }
            Measure::Discard(msg) => {
                // A run that produced nothing is retried, unless the driver reset meanwhile: an
                // undervolt that hangs the game right away leaves it open with no frames.
                if self.driver_reset_since(started, baseline_reset)? {
                    return Ok(RunOutcome::Unstable(UnstableReason::DriverReset));
                }
                return Ok(RunOutcome::Discard(msg));
            }
        };

        // Post-run checks: driver reset, then the read-back.
        self.progress.step = BenchStep::Checking;
        self.publish();
        self.wait_quietly(POST_RUN_SETTLE_MS)?;
        if self.driver_reset_since(started, baseline_reset)? {
            return Ok(RunOutcome::Unstable(UnstableReason::DriverReset));
        }
        if crate::analysis::incompatible_game(&run.session, measured.game_exe.as_deref()) {
            return Err(Stop::Pause("This queue already contains another game. Resume with the original game or start a new queue.".into()));
        }
        match self.check_tuning(&profile, Some(owned_rev)) {
            Ok(Readback::Same) => {}
            Ok(Readback::Reverted(detail)) => {
                warn!(profile = %profile.id, ?detail, "read-back mismatch after the run; discarding it");
                return Ok(RunOutcome::Reverted);
            }
            Ok(Readback::ChangedElsewhere) => return Err(Stop::Changed),
            Err(e) => {
                return Err(Stop::Pause(format!(
                    "Couldn't read the card's settings back after the run: {e}"
                )));
            }
        }
        if run.session.gpu_name.is_none() {
            run.session.gpu_name = self.last.as_ref().map(|s| s.gpu.name.clone());
        }
        self.commit(
            &mut run.session,
            pi,
            planned.run_number,
            &run_id,
            started,
            measured,
        )
        .map_err(Stop::Pause)?;
        Ok(RunOutcome::Committed)
    }

    /// Reads the tuning back and checks that the service still records the profile under test
    /// and that no other tuning change intervened since this run applied it.
    fn check_tuning(
        &self,
        profile: &TuningProfile,
        expected_revision: Option<u64>,
    ) -> Result<Readback, ServiceError> {
        let check = self.service.verify()?;
        if expected_revision.is_some_and(|exp| check.tuning_revision != exp) {
            warn!(
                profile = %profile.id,
                expected = ?expected_revision,
                actual = check.tuning_revision,
                "tuning revision changed during the run"
            );
            return Ok(Readback::ChangedElsewhere);
        }
        let ours = match &check.active {
            ActiveTuningState::Stock => profile.is_stock(),
            ActiveTuningState::SessionActive { profile_id }
            | ActiveTuningState::ApplyMismatch { profile_id, .. } => *profile_id == profile.id,
            ActiveTuningState::DailyActive { .. } => false,
        };
        Ok(if !ours {
            warn!(profile = %profile.id, active = ?check.active, "tuning changed during the run");
            Readback::ChangedElsewhere
        } else if check.matched {
            Readback::Same
        } else {
            Readback::Reverted(check.detail)
        })
    }

    fn commit(
        &mut self,
        session: &mut BenchSession,
        pi: usize,
        run_number: u32,
        run_id: &str,
        started: u64,
        m: Measured,
    ) -> Result<(), String> {
        let mut metrics = compute_run_metrics(&m.frames, &m.avg_telemetry, &m.all_telemetry);
        if session.definition.mode == BenchMode::Workload
            && session.definition.scene != millivolt_shared::WorkloadScene::Classic
        {
            metrics.section_fps =
                crate::metrics::section_fps(&m.frames, session.definition.workload);
        }
        let samples = RunSamples {
            schema_version: BENCH_SCHEMA_VERSION,
            run_id: run_id.to_string(),
            frames: m.frames,
            telemetry: m.all_telemetry,
        };
        self.store
            .save_run_samples(&session.id, &samples)
            .map_err(|e| format!("Couldn't save the run data: {e}"))?;
        session.results[pi].runs.push(RunRecord {
            run_id: run_id.to_string(),
            run_number,
            started_unix_s: started,
            start_gpu_temp_c: m.start_temp_c,
            thermally_settled: m.settled,
            game_exe: m.game_exe,
            metrics,
        });
        analyze_session(session);
        self.store
            .save_session(session)
            .map_err(|e| format!("Couldn't save the benchmark results: {e}"))
    }

    fn mark_unstable(&mut self, run: &mut Run, pi: usize, reason: UnstableReason) {
        let name = run.session.results[pi].profile.name.clone();
        warn!(profile = %run.session.results[pi].profile.id, ?reason, "profile marked Unstable");
        self.notice(format!("{name} marked Unstable: {}.", reason.describe()));
        run.session.results[pi].unstable = Some(reason);
    }

    // -----------------------------------------------------------------------------------------
    // Preflight, reference curve, restore
    // -----------------------------------------------------------------------------------------

    fn preflight(&mut self, mode: BenchMode) -> Result<ServiceState, String> {
        let st = self
            .service
            .state()
            .map_err(|e| format!("Millivolt's service isn't reachable: {e}"))?;
        match st.safety {
            SafetyState::SafeMode { .. } => {
                return Err("Safe mode is on. Leave safe mode before benchmarking.".into());
            }
            SafetyState::AutoApplyPending { .. } => {
                return Err("Your everyday profile is about to be applied. Wait for it or choose Skip this time, then start again.".into());
            }
            SafetyState::Normal => {}
        }
        if let StorageHealth::Insecure { reason } = st.storage {
            return Err(format!(
                "Millivolt's protected storage is insecure: {reason}"
            ));
        }
        if millivolt_shared::components::blocks_gpu_tests(st.component_activity.as_ref()) {
            return Err(
                "A component update is running. Start the benchmark when it has finished.".into(),
            );
        }
        if mode == BenchMode::Workload && self.config.gpu_busy_check {
            let until = self.env.now_ms() + BUSY_CHECK_MS;
            let mut usage = Vec::new();
            loop {
                match self.next(until) {
                    Ok(Some(BenchEvent::Telemetry(s))) => {
                        if let Some(u) = s.gpu.usage_pct {
                            usage.push(u);
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => return Err("Benchmark cancelled.".into()),
                }
            }
            usage.sort_by(f32::total_cmp);
            if let Some(median) = usage.get(usage.len() / 2)
                && *median > BUSY_USAGE_PCT
            {
                return Err(format!(
                    "The graphics card is busy ({median:.0}% used). Close games and other GPU-heavy apps, then start again."
                ));
            }
        }
        Ok(st)
    }

    /// Captures the stock reference curve once, only when none is stored, at stock + idle + cool.
    /// Returns the new tuning revision if this call reset the card to Stock.
    fn ensure_reference_curve(&mut self) -> Result<Option<u64>, Stop> {
        let st = self.service_state()?;
        if st.reference_curve_stored {
            return Ok(None);
        }
        self.progress.step = BenchStep::ReferenceCurve {
            waited_s: 0,
            waiting_for: ReferenceWait::Checking,
        };
        self.publish();
        let rev = self.service.reset_to_stock().map_err(|e| {
            Stop::Pause(format!(
                "Couldn't return the card to stock for the reference curve: {e}"
            ))
        })?;
        let t0 = self.env.now_ms();
        let mut usage: VecDeque<(u64, f32)> = VecDeque::new();
        let mut fresh = true;
        loop {
            let now = self.env.now_ms();
            if fresh && let Some(u) = self.last.as_ref().and_then(|s| s.gpu.usage_pct) {
                usage.push_back((now, u));
            }
            while usage
                .front()
                .is_some_and(|(ts, _)| now.saturating_sub(*ts) > REFERENCE_IDLE_WINDOW_MS)
            {
                usage.pop_front();
            }
            let waited = now.saturating_sub(t0);
            let idle = waited >= REFERENCE_IDLE_WINDOW_MS && {
                let mut window: Vec<f32> = usage.iter().map(|(_, u)| *u).collect();
                window.sort_by(f32::total_cmp);
                window
                    .get(window.len() / 2)
                    .is_none_or(|m| *m <= REFERENCE_IDLE_USAGE_PCT)
            };
            let cool = match self.last.as_ref().and_then(|s| s.gpu.temp_c) {
                None => true,
                Some(t) if t <= REFERENCE_COOL_C => true,
                Some(_) => self.settled_over(
                    now,
                    t0,
                    REFERENCE_SETTLE_WINDOW_MS,
                    REFERENCE_SETTLE_MIN_MS,
                    REFERENCE_SETTLE_RANGE_C,
                ),
            };
            if idle && (cool || waited >= REFERENCE_MAX_WAIT_MS) {
                if !cool {
                    info!(
                        "card idle but still warm after 3 minutes; capturing the reference curve"
                    );
                }
                break;
            }
            if waited >= REFERENCE_MAX_WAIT_MS {
                return Err(Stop::Pause("The graphics card stayed busy for 3 minutes, so the stock reference curve wasn't saved. Close games and other GPU-heavy apps, then resume.".into()));
            }
            self.progress.step = BenchStep::ReferenceCurve {
                waited_s: (waited / 1_000) as u32,
                waiting_for: if waited < REFERENCE_IDLE_WINDOW_MS {
                    ReferenceWait::Checking
                } else if idle {
                    ReferenceWait::Cooling
                } else {
                    ReferenceWait::Busy
                },
            };
            fresh = matches!(self.next(now + 1_000)?, Some(BenchEvent::Telemetry(_)));
            if fresh {
                self.publish();
            }
        }
        self.service
            .capture_reference_curve()
            .map_err(|e| Stop::Pause(format!("Couldn't capture the stock reference curve: {e}")))?;
        info!("stock reference curve captured before the benchmark queue");
        Ok(Some(rev))
    }

    /// Restores the tuning from before a queue, unless it has the same settings as a profile the
    /// queue marked Unstable (then the card stays at stock) or another tuning action intervened.
    fn restore_after_queue(
        &mut self,
        session: &BenchSession,
        queue: &mut QueueFile,
    ) -> Option<String> {
        let failed: Vec<&TuningProfile> = session
            .results
            .iter()
            .filter(|r| r.unstable.is_some())
            .map(|r| &r.profile)
            .collect();
        let (notice, kept_stock, status, ownership_lost) = self.restore_owned(
            &queue.prior,
            queue.prior_boot_time_unix_s,
            queue.last_owned_revision,
            queue.ownership_lost,
            &failed,
            "A profile with your previous settings was marked Unstable",
        );
        queue.restore_status = status;
        queue.ownership_lost = ownership_lost;
        if kept_stock && notice.is_none() {
            let whose = match queue.prior {
                PriorTuning::Daily { .. } => "your everyday profile",
                _ => "the settings you had before",
            };
            return Some(format!(
                "A profile with the same settings as {whose} was marked Unstable, so the card was \
                 left at stock instead of going back to them."
            ));
        }
        notice
    }

    /// Shared restoration rules for benchmarks and stress tests:
    /// - Never overwrites a newer user/service tuning change (enforced by `expected_revision`).
    /// - Never auto-restores a legacy queue/record without ownership evidence (`last_owned_revision == None`).
    /// - Never restores a failed candidate, a session from a previous boot, or a changed/paused everyday profile.
    /// - Keeps restoration `Pending` if the service is unreachable or fails, without applying anything.
    fn restore_owned(
        &mut self,
        prior: &PriorTuning,
        prior_boot_time_unix_s: u64,
        last_owned_revision: Option<u64>,
        ownership_lost: bool,
        failed: &[&TuningProfile],
        failure: &str,
    ) -> (Option<String>, bool, RestoreStatus, bool) {
        if ownership_lost {
            return (None, false, RestoreStatus::Superseded, true);
        }
        let Some(expected_rev) = last_owned_revision else {
            return (None, false, RestoreStatus::Unnecessary, false);
        };
        self.progress.step = BenchStep::Restoring;
        self.publish();
        let st = match self.service.state() {
            Ok(st) => st,
            Err(e) => {
                return (
                    Some(format!(
                        "Couldn't restore your previous settings: the service isn't reachable ({e})."
                    )),
                    false,
                    RestoreStatus::Pending,
                    false,
                );
            }
        };
        if st.tuning_revision != expected_rev {
            info!(
                expected = expected_rev,
                actual = st.tuning_revision,
                "tuning revision changed since the test's last apply; leaving the card as is"
            );
            return (None, false, RestoreStatus::Superseded, true);
        }
        if matches!(st.safety, SafetyState::SafeMode { .. }) {
            return (None, false, RestoreStatus::Unnecessary, false);
        }
        let same_boot = same_boot(self.env.boot_time_unix_s(), prior_boot_time_unix_s);
        if !failed.is_empty() {
            let prior_settings = match prior {
                _ if !same_boot => st.daily_profile.as_ref().map(tuning_fingerprint),
                PriorTuning::Daily { .. } => st.daily_profile.as_ref().map(tuning_fingerprint),
                PriorTuning::Session { profile } => Some(tuning_fingerprint(profile)),
                PriorTuning::Stock => None,
            };
            if prior_settings.is_some_and(|f| failed.iter().any(|p| tuning_fingerprint(p) == f)) {
                info!("the settings from before the job failed it; the card stays at stock");
                return match self.service.reset_to_stock_if_revision(expected_rev) {
                    Ok(_) => (None, true, RestoreStatus::Confirmed, false),
                    Err(ServiceError::StaleTuningRevision { .. }) => {
                        (None, false, RestoreStatus::Superseded, true)
                    }
                    Err(e) => (
                        Some(format!(
                            "{failure}, and setting the card to stock failed ({e}). Use Reset GPU \
                             to Stock."
                        )),
                        true,
                        RestoreStatus::Pending,
                        false,
                    ),
                };
            }
        }
        // The service owns sign-in, including its delay and Skip choice.
        if !same_boot {
            return (None, false, RestoreStatus::Unnecessary, false);
        }
        let (notice, status, lost) = self.restore_with_revision(prior, st, expected_rev);
        (notice, false, status, lost)
    }

    fn restore_with_revision(
        &mut self,
        prior: &PriorTuning,
        st: ServiceState,
        expected_rev: u64,
    ) -> (Option<String>, RestoreStatus, bool) {
        let res = match prior {
            PriorTuning::Daily { profile_id } => match st.daily_profile {
                Some(daily) if !st.daily_paused && daily.id == *profile_id => {
                    if matches!(&st.active_tuning, ActiveTuningState::DailyActive { profile_id } if *profile_id == daily.id)
                    {
                        return (None, RestoreStatus::Unnecessary, false);
                    }
                    self.service
                        .apply_if_revision(&daily, ApplyMode::Daily, expected_rev)
                }
                _ if matches!(
                    st.active_tuning,
                    ActiveTuningState::Stock | ActiveTuningState::DailyActive { .. }
                ) =>
                {
                    return (None, RestoreStatus::Unnecessary, false);
                }
                _ => self.service.reset_to_stock_if_revision(expected_rev),
            },
            PriorTuning::Session { profile } => {
                self.service
                    .apply_if_revision(profile, ApplyMode::Session, expected_rev)
            }
            PriorTuning::Stock => {
                if matches!(st.active_tuning, ActiveTuningState::Stock) {
                    return (None, RestoreStatus::Unnecessary, false);
                }
                self.service.reset_to_stock_if_revision(expected_rev)
            }
        };
        match res {
            Ok(_) => (None, RestoreStatus::Confirmed, false),
            Err(ServiceError::StaleTuningRevision { .. }) => {
                (None, RestoreStatus::Superseded, true)
            }
            Err(e) => {
                warn!(error = %e, "restoring the prior tuning failed; attempting guarded reset to stock");
                match reset_after_failed_restore(&*self.service, expected_rev) {
                    Ok(_) => (
                        Some(format!(
                            "Couldn't restore your previous settings ({e}); the card was set to stock."
                        )),
                        RestoreStatus::Confirmed,
                        false,
                    ),
                    Err(ServiceError::StaleTuningRevision { .. }) => {
                        (None, RestoreStatus::Superseded, true)
                    }
                    Err(reset) => (
                        Some(format!(
                            "Couldn't restore your previous settings ({e}) or set the card to stock \
                             ({reset}). Use Reset GPU to Stock."
                        )),
                        RestoreStatus::Pending,
                        false,
                    ),
                }
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Measurements
    // -----------------------------------------------------------------------------------------

    fn expected_adapter(&self) -> Result<String, Stop> {
        self.env
            .tuned_gpu_name()
            .or_else(|| self.last.as_ref().map(|snap| snap.gpu.name.clone()))
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| Stop::Pause("Cannot confirm which graphics card to test.".into()))
    }

    /// Mode A: wait for the user's trigger, then record the tracked game's frames + telemetry.
    fn measure_capture(
        &mut self,
        capture_s: Option<u32>,
        max_s: Option<u32>,
        started: u64,
        baseline_reset: Option<u64>,
        quick: bool,
    ) -> Result<Measure, Stop> {
        let wait_since = self.env.now_ms();
        if !quick {
            self.progress.step = BenchStep::WaitingForCapture;
            self.progress.notice = None;
            self.publish();
            loop {
                let now = self.env.now_ms();
                match self.next(now + 1_000)? {
                    Some(BenchEvent::CaptureStart) => {
                        if self.tracked_game().is_some() {
                            break;
                        }
                        self.notice(self.no_game_reason(
                            "Start a game first: no game with frame data is being tracked yet.",
                        ));
                    }
                    Some(BenchEvent::Telemetry(_)) => {
                        self.progress.temperature_settled = self.settled(now, wait_since);
                        self.publish();
                    }
                    _ => {}
                }
            }
        }
        if quick && self.tracked_game().is_none() {
            // A quick capture starts right away: wait briefly for the first telemetry.
            let until = self.env.now_ms() + QUICK_CAPTURE_TELEMETRY_WAIT_MS;
            while self.tracked_game().is_none() && self.next(until)?.is_some() {}
        }
        let Some((pid, exe)) = self.tracked_game() else {
            return Ok(Measure::Discard(self.no_game_reason(
                "No game with frame data is being tracked, so nothing was captured.",
            )));
        };
        let settled = self.settled(self.env.now_ms(), wait_since);
        let start_temp_c = self.last.as_ref().and_then(|s| s.gpu.temp_c);
        let t0 = self.env.now_ms();
        let limit_s = capture_s.or(max_s);
        let deadline = limit_s.map(|s| t0 + u64::from(s) * 1_000);
        let mut frames = Vec::new();
        let mut telemetry = Vec::new();
        let mut game_closed = false;
        // Batch receipt and the capture deadline use the same monotonic clock.
        // Presentation timestamps have their own origin.
        let mut last_batch = t0;
        let mut gap = false;
        self.progress.step = BenchStep::Capturing {
            elapsed_s: 0,
            total_s: capture_s,
        };
        self.progress.notice = None;
        self.publish();
        loop {
            let now = self.env.now_ms();
            if deadline.is_some_and(|d| now >= d) {
                break;
            }
            let wake = deadline.unwrap_or(u64::MAX).min(now + 1_000);
            match self.next(wake)? {
                Some(BenchEvent::Frames(batch)) if batch.pid == pid => {
                    if !batch.samples.is_empty() {
                        let received = self.env.now_ms();
                        gap |= received.saturating_sub(last_batch) > MAX_CAPTURE_GAP_MS as u64;
                        last_batch = received;
                        frames.extend(batch.samples);
                    }
                }
                Some(BenchEvent::Telemetry(snap)) => {
                    let elapsed = self.env.sample_ms(&snap).saturating_sub(t0);
                    telemetry.push(sample_from(&snap, elapsed, None));
                    if snap.game.as_ref().map(|g| g.pid) != Some(pid) {
                        game_closed = true;
                        break;
                    }
                    self.progress.step = BenchStep::Capturing {
                        elapsed_s: (elapsed / 1_000) as u32,
                        total_s: capture_s,
                    };
                    self.publish();
                }
                Some(BenchEvent::CaptureStop) => {
                    let elapsed = self.env.now_ms().saturating_sub(t0);
                    if capture_s.is_some() {
                        return Ok(Measure::Discard(
                            "The capture was stopped early and was discarded. Start it again when you're ready.".into(),
                        ));
                    }
                    if elapsed < u64::from(millivolt_shared::MIN_CAPTURE_S) * 1_000 {
                        return Ok(Measure::Discard(
                            "The capture was shorter than 10 seconds and was discarded.".into(),
                        ));
                    }
                    break;
                }
                _ => {}
            }
        }
        if game_closed {
            if self.driver_reset_since(started, baseline_reset)? {
                return Ok(Measure::Unstable(UnstableReason::DriverReset));
            }
            self.progress.step = BenchStep::AskGameCrashed;
            self.publish();
            loop {
                let now = self.env.now_ms();
                if let Some(BenchEvent::GameCrashAnswer { crashed }) = self.next(now + 1_000)? {
                    return Ok(if crashed {
                        Measure::Unstable(UnstableReason::GameCrashed)
                    } else {
                        Measure::Discard(
                            "The game closed during the capture, so that run was discarded.".into(),
                        )
                    });
                }
            }
        }
        if frames.len() < 2 {
            return Ok(Measure::Discard(
                "No frames were captured (is the PresentMon service running?), so that run was discarded.".into(),
            ));
        }
        let elapsed_ms = self.env.now_ms().saturating_sub(t0) as f64;
        if gap
            || self.env.now_ms().saturating_sub(last_batch) > MAX_CAPTURE_GAP_MS as u64
            || !frames_cover_capture(&frames, elapsed_ms)
        {
            return Ok(Measure::Discard(
                "The game stopped sending frames during the capture (paused, minimized or hung), so that run was discarded.".into(),
            ));
        }
        Ok(Measure::Done(Measured {
            frames,
            avg_telemetry: telemetry.clone(),
            all_telemetry: telemetry,
            settled,
            start_temp_c,
            game_exe: Some(exe),
        }))
    }

    /// Mode B: start the workload, warm up until the temperature settles, measure both phases.
    fn measure_workload(
        &mut self,
        scene: millivolt_shared::WorkloadScene,
        preset: WorkloadPreset,
        adapter_out: &mut Option<String>,
        expected_gpu: Option<&str>,
        warmup_max_ms: u64,
    ) -> Result<Measure, Stop> {
        let (p1, p2) = preset.phase_durations_ms();
        self.progress.fps = None;
        self.progress.step = BenchStep::WarmingUp {
            elapsed_s: 0,
            max_s: (warmup_max_ms / 1_000) as u32,
        };
        self.publish();
        match self.launch_workload(scene, expected_gpu)? {
            Ok(adapter) => *adapter_out = Some(adapter),
            Err(reason) => return Ok(Measure::Unstable(reason)),
        }

        // Warm-up (thermal equalization)
        let mut trend = crate::metrics::ThermalWindow::default();
        if let Err(e) = self.workload.send(&WorkloadCommand::WarmUp) {
            return Ok(Measure::Failed(format!(
                "The benchmark workload stopped responding ({e})."
            )));
        }
        let t0 = self.env.now_ms();
        let mut settled = false;
        loop {
            let now = self.env.now_ms();
            let elapsed = now.saturating_sub(t0);
            if elapsed >= SETTLE_MIN_MS && trend.settled(now) {
                settled = true;
                break;
            }
            let has_temp = self.last.as_ref().is_some_and(|s| s.gpu.temp_c.is_some());
            if elapsed >= warmup_max_ms || (!has_temp && elapsed >= SETTLE_MIN_MS) {
                break;
            }
            match self.next((now + 1_000).min(t0 + warmup_max_ms))? {
                Some(BenchEvent::Workload(WorkloadEvent::WarmUpFps { fps })) => {
                    self.progress.fps = Some(fps).filter(|v| v.is_finite() && *v > 0.0);
                    self.publish();
                }
                Some(BenchEvent::Workload(ev)) => {
                    if let Some(m) = workload_failure(ev) {
                        return Ok(m);
                    }
                }
                Some(BenchEvent::WorkloadExited) => {
                    return Ok(Measure::Failed(
                        "The benchmark workload closed unexpectedly.".into(),
                    ));
                }
                Some(BenchEvent::Telemetry(snap)) => {
                    trend.push(
                        self.env.sample_ms(&snap),
                        snap.gpu.temp_c,
                        snap.gpu.clock_mhz,
                    );
                    self.progress.step = BenchStep::WarmingUp {
                        elapsed_s: (elapsed / 1_000) as u32,
                        max_s: (warmup_max_ms / 1_000) as u32,
                    };
                    self.progress.temperature_settled = false;
                    self.publish();
                }
                _ => {}
            }
        }
        let start_temp_c = self.last.as_ref().and_then(|s| s.gpu.temp_c);
        self.progress.fps = None;

        // Measure
        if let Err(e) = self.workload.send(&WorkloadCommand::Measure {
            phase1_ms: p1,
            phase2_ms: p2,
        }) {
            return Ok(Measure::Failed(format!(
                "The benchmark workload stopped responding ({e})."
            )));
        }
        let t0 = self.env.now_ms();
        let total_ms = u64::from(p1) + u64::from(p2);
        let deadline = t0 + total_ms + WORKLOAD_GRACE_MS;
        let mut phase: u8 = 1;
        let mut scored_start = None;
        let mut frames = Vec::new();
        let mut all_telemetry = Vec::new();
        let mut avg_telemetry = Vec::new();
        let mut checksums_ok = [false; 2];
        self.progress.step = BenchStep::Measuring {
            phase: 1,
            elapsed_s: 0,
            total_s: (total_ms / 1_000) as u32,
        };
        self.publish();
        loop {
            let now = self.env.now_ms();
            if now >= deadline {
                return Ok(Measure::Failed(
                    "The benchmark workload stopped responding.".into(),
                ));
            }
            match self.next((now + 1_000).min(deadline))? {
                Some(BenchEvent::Workload(WorkloadEvent::Phase { phase: p })) => {
                    if scored_start.is_some() || !matches!(p, 1 | 2) {
                        return Ok(Measure::Failed("Unexpected measurement phase.".into()));
                    }
                    phase = p;
                    if phase == 2 {
                        scored_start = Some(self.env.now_ms().saturating_sub(t0));
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Frames { phase: p, samples })) => {
                    if p != phase
                        || samples
                            .iter()
                            .any(|s| !s.frametime_ms.is_finite() || s.frametime_ms <= 0.0)
                    {
                        return Ok(Measure::Failed("Invalid benchmark frame data.".into()));
                    }
                    if !samples.is_empty() {
                        let ms: f32 = samples.iter().map(|s| s.frametime_ms).sum();
                        if ms > 0.0 {
                            self.progress.fps = Some(samples.len() as f32 * 1_000.0 / ms);
                        }
                    }
                    if p == 2 {
                        frames.extend(samples);
                    }
                }
                Some(BenchEvent::Workload(WorkloadEvent::Checksum {
                    ok: true,
                    phase: p @ 1..=2,
                })) => {
                    checksums_ok[usize::from(p - 1)] = true;
                }
                Some(BenchEvent::Workload(WorkloadEvent::Finished)) => break,
                Some(BenchEvent::Workload(ev)) => {
                    if let Some(m) = workload_failure(ev) {
                        return Ok(m);
                    }
                }
                Some(BenchEvent::WorkloadExited) => {
                    return Ok(Measure::Failed(
                        "The benchmark workload closed unexpectedly.".into(),
                    ));
                }
                Some(BenchEvent::Telemetry(snap)) => {
                    let elapsed = self.env.sample_ms(&snap).saturating_sub(t0);
                    let sample = sample_from(&snap, elapsed, Some(phase));
                    if let Some(start) = scored_start {
                        let mut scored = sample.clone();
                        scored.t_ms = elapsed.saturating_sub(start);
                        avg_telemetry.push(scored);
                    }
                    all_telemetry.push(sample);
                    self.progress.step = BenchStep::Measuring {
                        phase,
                        elapsed_s: (elapsed / 1_000) as u32,
                        total_s: (total_ms / 1_000) as u32,
                    };
                    self.publish();
                }
                _ => {}
            }
        }
        if !checksums_ok.iter().all(|ok| *ok) {
            return Ok(Measure::Failed(
                "The benchmark workload finished without its calculation checks.".into(),
            ));
        }
        let elapsed: f64 = frames.iter().map(|s| f64::from(s.frametime_ms)).sum();
        if scored_start.is_none() || !(0.98..=1.02).contains(&(elapsed / f64::from(p2))) {
            return Ok(Measure::Failed("The scored route was incomplete.".into()));
        }
        Ok(Measure::Done(Measured {
            frames,
            avg_telemetry,
            all_telemetry,
            settled,
            start_temp_c,
            game_exe: None,
        }))
    }

    /// Starts `millivolt-bench.exe` and waits for `Ready`: `Ok(adapter)`, or the instability
    /// that stopped it (a lost device).
    fn launch_workload(
        &mut self,
        scene: millivolt_shared::WorkloadScene,
        expected_gpu: Option<&str>,
    ) -> Result<Result<String, UnstableReason>, Stop> {
        // Events of an earlier workload process (e.g. its exit) may still be queued.
        self.drain_pending()?;
        if let Err(e) = self.workload.start(scene) {
            return Err(Stop::Pause(format!(
                "The benchmark workload couldn't start: {e}"
            )));
        }
        let ready_deadline = self.env.now_ms() + WORKLOAD_READY_TIMEOUT_MS;
        loop {
            match self.next(ready_deadline)? {
                None => {
                    return Err(Stop::Pause(
                        "The benchmark workload didn't start within 30 seconds.".into(),
                    ));
                }
                Some(BenchEvent::Workload(WorkloadEvent::Ready {
                    adapter,
                    backend,
                    scene: actual,
                    revision,
                })) => {
                    if actual != scene {
                        return Err(Stop::Pause(format!(
                            "The workload started {} instead of {}. Reinstall Millivolt.",
                            actual.label(),
                            scene.label()
                        )));
                    }
                    if revision != scene.revision() {
                        return Err(Stop::Pause(
                            "The workload version does not match. Reinstall Millivolt.".into(),
                        ));
                    }
                    if expected_gpu
                        .is_some_and(|gpu| !gpu.trim().eq_ignore_ascii_case(adapter.trim()))
                    {
                        return Err(Stop::Pause(
                            "Cold Current selected a different graphics card.".into(),
                        ));
                    }
                    return Ok(Ok(format!("{adapter} ({backend})")));
                }
                Some(BenchEvent::Workload(WorkloadEvent::Error { message })) => {
                    return Err(Stop::Pause(format!(
                        "The benchmark workload can't run: {message}"
                    )));
                }
                Some(BenchEvent::Workload(WorkloadEvent::DeviceLost { .. })) => {
                    return Ok(Err(UnstableReason::DeviceLost));
                }
                Some(BenchEvent::Workload(WorkloadEvent::Stalled { .. })) => {
                    return Ok(Err(UnstableReason::GpuStalled));
                }
                Some(BenchEvent::WorkloadExited) => {
                    return Err(Stop::Pause(
                        "The benchmark workload closed before it was ready.".into(),
                    ));
                }
                _ => {}
            }
        }
    }

    // -----------------------------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------------------------

    /// Next event; handles telemetry bookkeeping and turns `Abort` into `Stop::Abort`.
    fn next(&mut self, deadline_ms: u64) -> Result<Option<BenchEvent>, Stop> {
        match self.env.next_event(deadline_ms) {
            Some(BenchEvent::Abort) => Err(Stop::Abort),
            Some(BenchEvent::Telemetry(snap)) => {
                self.on_telemetry(&snap);
                Ok(Some(BenchEvent::Telemetry(snap)))
            }
            other => Ok(other),
        }
    }

    fn on_telemetry(&mut self, snap: &TelemetrySnapshot) {
        let now = self.env.now_ms();
        if let Some(t) = snap.gpu.temp_c {
            self.temps.push_back((now, t));
        }
        while self
            .temps
            .front()
            .is_some_and(|(ts, _)| now.saturating_sub(*ts) > SETTLE_WINDOW_MS * 2)
        {
            self.temps.pop_front();
        }
        self.progress.gpu_temp_c = snap.gpu.temp_c;
        self.progress.gpu_w = snap.gpu.power_w;
        if self.progress.mode == Some(BenchMode::GameCapture) {
            self.progress.fps = snap.frames.as_ref().map(|f| f.fps);
        }
        self.last = Some(snap.clone());
    }

    /// Temperature moved ≤ 2 °C over the last 30 s (at least 30 s of data since `since_ms`).
    fn settled(&self, now: u64, since_ms: u64) -> bool {
        self.settled_over(
            now,
            since_ms,
            SETTLE_WINDOW_MS,
            SETTLE_MIN_MS,
            SETTLE_RANGE_C,
        )
    }

    /// Temperature moved ≤ `range_c` over the last `window_ms` (at least `min_ms` of data since `since_ms`).
    fn settled_over(
        &self,
        now: u64,
        since_ms: u64,
        window_ms: u64,
        min_ms: u64,
        range_c: f32,
    ) -> bool {
        if now.saturating_sub(since_ms) < min_ms {
            return false;
        }
        let from = now.saturating_sub(window_ms).max(since_ms);
        let temps: Vec<f32> = self
            .temps
            .iter()
            .filter(|(ts, _)| *ts >= from)
            .map(|(_, t)| *t)
            .collect();
        if temps.len() < 4 {
            return false;
        }
        let min = temps.iter().copied().fold(f32::INFINITY, f32::min);
        let max = temps.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        max - min <= range_c
    }

    /// Tracked game with frame data, from the latest telemetry. Not one on a virtual display:
    /// its frames come from another source, whose results haven't been checked yet.
    fn tracked_game(&self) -> Option<(u32, String)> {
        let snap = self.last.as_ref()?;
        snap.frames.as_ref()?;
        snap.game
            .as_ref()
            .filter(|g| !g.virtual_display)
            .map(|g| (g.pid, g.exe_name.clone()))
    }

    /// Why nothing can be captured: `otherwise`, or the virtual display the game runs on.
    fn no_game_reason(&self, otherwise: &str) -> String {
        match self.last.as_ref().and_then(|s| s.game.as_ref()) {
            Some(g) if g.virtual_display => format!(
                "{} runs on a virtual display. In-game benchmarks need a real monitor.",
                g.exe_name
            ),
            _ => otherwise.into(),
        }
    }

    /// Handles everything already queued without waiting (telemetry is kept, the rest dropped).
    fn drain_pending(&mut self) -> Result<(), Stop> {
        let now = self.env.now_ms();
        while self.next(now)?.is_some() {}
        Ok(())
    }

    /// Waits until fresh readings show the card idle: median usage at most
    /// [`REFERENCE_IDLE_USAGE_PCT`] over the last [`REFERENCE_IDLE_WINDOW_MS`]. Pauses after
    /// [`RECOVERY_MAX_WAIT_MS`], naming missing readings when none arrived.
    fn wait_until_idle(&mut self) -> Result<(), Stop> {
        let t0 = self.env.now_ms();
        let mut usage: VecDeque<(u64, f32)> = VecDeque::new();
        loop {
            let now = self.env.now_ms();
            while usage
                .front()
                .is_some_and(|(ts, _)| now.saturating_sub(*ts) > REFERENCE_IDLE_WINDOW_MS)
            {
                usage.pop_front();
            }
            let waited = now.saturating_sub(t0);
            if waited >= REFERENCE_IDLE_WINDOW_MS && !usage.is_empty() {
                let mut window: Vec<f32> = usage.iter().map(|(_, u)| *u).collect();
                window.sort_by(f32::total_cmp);
                if window[window.len() / 2] <= REFERENCE_IDLE_USAGE_PCT {
                    return Ok(());
                }
            }
            if waited >= RECOVERY_MAX_WAIT_MS {
                return Err(Stop::Pause(if usage.is_empty() {
                    "Millivolt stopped getting readings from the graphics card after a driver reset. Restart Millivolt, then resume.".into()
                } else {
                    "The graphics card still reads busy 2 minutes after a failed test, so the graphics driver may not have recovered. If no game or other GPU-heavy app is running, restart Windows, then choose Resume.".into()
                }));
            }
            if let Some(BenchEvent::Telemetry(snap)) = self.next(now + 1_000)?
                && let Some(u) = snap.gpu.usage_pct
            {
                usage.push_back((self.env.now_ms(), u));
            }
        }
    }

    fn wait_quietly(&mut self, ms: u64) -> Result<(), Stop> {
        let until = self.env.now_ms() + ms;
        while self.next(until)?.is_some() {}
        Ok(())
    }

    fn service_state(&self) -> Result<ServiceState, Stop> {
        self.service
            .state()
            .map_err(|e| Stop::Pause(format!("Millivolt's service isn't reachable: {e}")))
    }

    /// The service saw a display-driver reset since `started` or since `baseline_reset` (any mode).
    /// Checking both the baseline timestamp and `started` catches resets even with 1-second clock skew
    /// without false-matching an older reset recorded before the run began.
    fn driver_reset_since(&self, started: u64, baseline_reset: Option<u64>) -> Result<bool, Stop> {
        let current = self.service_state()?.last_driver_reset_unix_s;
        Ok(driver_reset_occurred(current, started, baseline_reset))
    }

    fn save_queue(&self, run: &Run) -> Result<(), Stop> {
        self.store
            .save_queue(&run.queue)
            .map_err(|e| Stop::Pause(format!("Couldn't save the benchmark queue: {e}")))
    }

    fn now_s(&self) -> u64 {
        self.env.now_ms() / 1_000
    }

    fn notice(&mut self, msg: String) {
        info!(notice = %msg, "benchmark");
        self.progress.notice = Some(msg);
        self.publish();
    }

    fn publish(&mut self) {
        self.env.publish(&self.progress);
    }

    fn refuse(&mut self, msg: String) -> BenchOutcome {
        self.finish_progress(Some(msg.clone()));
        BenchOutcome::Refused(msg)
    }

    /// A refused resume keeps the queue paused.
    fn refuse_keep_paused(&mut self, msg: String) -> BenchOutcome {
        let paused = self
            .store
            .load_queue()
            .ok()
            .flatten()
            .and_then(|q| self.store.load_session(&q.session_id).ok())
            .and_then(|s| match s.status {
                SessionStatus::Paused { reason } => Some(reason),
                _ => None,
            });
        self.finish_progress(Some(msg.clone()));
        self.progress.paused = paused;
        self.publish();
        BenchOutcome::Refused(msg)
    }

    /// Ends the job with a routine notice (shown briefly, no attention needed).
    fn finish_routine(&mut self, msg: &str) {
        self.finish_with(Some(msg.into()), false);
    }

    /// Ends the job; a notice here needs the user's attention.
    fn finish_progress(&mut self, notice: Option<String>) {
        let warning = notice.is_some();
        self.finish_with(notice, warning);
    }

    fn finish_with(&mut self, notice: Option<String>, notice_warning: bool) {
        let session_id = self.progress.session_id.clone();
        let kind = self.progress.kind;
        let mode = self.progress.mode;
        self.progress = BenchProgress {
            session_id,
            kind,
            mode,
            notice,
            notice_warning,
            ..Default::default()
        };
        self.publish();
    }
}

fn advance(run: &mut Run) {
    run.queue.cursor += 1;
    run.retries_at_cursor = 0;
}

fn workload_failure(ev: WorkloadEvent) -> Option<Measure> {
    match ev {
        WorkloadEvent::DeviceLost { .. } => Some(Measure::Unstable(UnstableReason::DeviceLost)),
        WorkloadEvent::Stalled { .. } => Some(Measure::Unstable(UnstableReason::GpuStalled)),
        WorkloadEvent::Checksum { ok: false, .. } => {
            Some(Measure::Unstable(UnstableReason::CalculationErrors))
        }
        WorkloadEvent::Error { message } => Some(Measure::Failed(format!(
            "The benchmark workload reported an error: {message}."
        ))),
        _ => None,
    }
}

fn same_boot(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= SAME_BOOT_TOLERANCE_S
}

fn sample_from(snap: &TelemetrySnapshot, t_ms: u64, phase: Option<u8>) -> BenchTelemetrySample {
    BenchTelemetrySample {
        t_ms,
        phase,
        gpu_w: snap.gpu.power_w,
        gpu_temp_c: snap.gpu.temp_c,
        gpu_clock_mhz: snap.gpu.clock_mhz,
        gpu_usage_pct: snap.gpu.usage_pct,
        fan_pct: snap.gpu.fan_pct,
        fan_rpm: snap.gpu.fan_rpm,
        cpu_w: snap.cpu.package_w,
        cpu_temp_c: snap.cpu.temp_c,
    }
}

/// The Stock baseline every queue starts with.
pub fn stock_profile() -> TuningProfile {
    TuningProfile {
        id: ProfileId::new("stock").expect("\"stock\" is a valid profile id"),
        name: "Stock".into(),
        description: "Factory stock curve and memory".into(),
        gpu: GpuSelector::Index(0),
        curve: CurveSpec::Stock,
        memory: MemorySpec::Stock,
    }
}

/// A queue found unfinished when the desktop backend starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveredQueue {
    /// Why the queue is paused (shown on the Benchmark page).
    pub reason: String,
    /// The queue was interrupted rather than paused on purpose, so the card may still carry a
    /// tested profile: put the tuning from before the queue back ([`BenchEngine::restore_paused`])
    /// until the user resumes it.
    pub needs_restore: bool,
}

/// A frame stream gap longer than this makes a capture unusable.
pub const MAX_CAPTURE_GAP_MS: f32 = 2_000.0;
/// Share of the capture the frames must account for.
pub const MIN_CAPTURE_COVERAGE: f64 = 0.8;

/// Whether a capture's frames describe the whole capture: no single gap over
/// [`MAX_CAPTURE_GAP_MS`] and frame times adding up to most of its length (a game that stopped
/// presenting, or whose frames stopped arriving, would otherwise score on a fraction of it).
fn frames_cover_capture(frames: &[FrameSample], elapsed_ms: f64) -> bool {
    if frames
        .iter()
        .any(|f| !f.t_ms.is_finite() || !f.frametime_ms.is_finite() || f.frametime_ms <= 0.)
        || frames.windows(2).any(|w| {
            w[1].t_ms <= w[0].t_ms || w[1].t_ms - w[0].t_ms > f64::from(MAX_CAPTURE_GAP_MS)
        })
    {
        return false;
    }
    let longest = frames
        .iter()
        .map(|f| f.frametime_ms)
        .fold(0.0_f32, f32::max);
    let covered: f64 = frames.iter().map(|f| f64::from(f.frametime_ms)).sum();
    longest <= MAX_CAPTURE_GAP_MS && covered >= elapsed_ms * MIN_CAPTURE_COVERAGE
}

pub(crate) fn driver_reset_occurred(
    current: Option<u64>,
    started: u64,
    baseline: Option<u64>,
) -> bool {
    match (current, baseline) {
        (Some(now_ts), Some(base_ts)) => now_ts != base_ts,
        (Some(now_ts), None) => now_ts >= started.saturating_sub(2),
        (None, _) => false,
    }
}

/// Called once when the desktop backend starts: turns a queue that was interrupted (app closed
/// or crashed, Windows restarted) into a paused session.
///
/// * Same boot: a driver reset since the run started marks the profile Unstable; otherwise the
///   run is discarded and will run again.
/// * After a reboot: a clean Windows shutdown discards the run; an unclean or unknown one marks
///   the profile Unstable (`UnexpectedRestart`).
pub fn recover_interrupted(
    store: &BenchStore,
    state: Option<&ServiceState>,
    boot_time_unix_s: u64,
) -> Result<Option<RecoveredQueue>, crate::store::StoreError> {
    let Some(mut queue) = (match store.load_queue() {
        Ok(q) => q,
        Err(e) => {
            warn!(error = %e, "quarantining damaged queue.json during startup recovery");
            let _ = store.quarantine_queue();
            return Ok(None);
        }
    }) else {
        return Ok(None);
    };
    let mut session = match store.load_session(&queue.session_id) {
        Ok(s) => s,
        Err(e) => {
            warn!(error = %e, "queue.json points to a missing session; quarantining it");
            let _ = store.quarantine_queue();
            return Ok(None);
        }
    };
    if let Err(msg) = queue.validate_against(&session) {
        warn!(error = %msg, session = %session.id, "quarantining invalid queue.json during startup recovery");
        let _ = store.quarantine_queue();
        return Ok(None);
    }
    if queue.in_flight.is_none() {
        if queue.restore_status == RestoreStatus::Pending {
            let needs_restore = same_boot(boot_time_unix_s, queue.prior_boot_time_unix_s)
                && !queue.ownership_lost
                && queue.last_owned_revision.is_some();
            let reason = match &session.status {
                SessionStatus::Paused { reason } => reason.clone(),
                _ => "Restoring previous settings after the benchmark.".into(),
            };
            return Ok(Some(RecoveredQueue {
                reason,
                needs_restore,
            }));
        }
        if let SessionStatus::Paused { reason } = &session.status {
            return Ok(Some(RecoveredQueue {
                reason: reason.clone(),
                needs_restore: false,
            }));
        }
    }
    let reason = match queue.in_flight.take() {
        Some(run) => {
            let pi = queue
                .plan
                .get(run.plan_index)
                .map(|p| p.profile_index)
                .unwrap_or(0);
            let name = session
                .results
                .get(pi)
                .map(|r| r.profile.name.clone())
                .unwrap_or_default();
            let committed = session
                .results
                .get(pi)
                .is_some_and(|r| r.runs.iter().any(|done| done.run_id == run.run_id));
            let mut unstable = |reason: UnstableReason, session: &mut BenchSession| {
                if let Some(r) = session.results.get_mut(pi) {
                    r.unstable = Some(reason);
                }
                queue.cursor = run.plan_index + 1;
            };
            if committed {
                // The result was saved but the queue had not moved on yet: keep it, once.
                queue.cursor = queue.cursor.max(run.plan_index + 1);
                "Millivolt closed right after a run finished; its result was kept.".to_string()
            } else if same_boot(boot_time_unix_s, run.boot_time_unix_s) {
                let reset = driver_reset_occurred(
                    state.and_then(|s| s.last_driver_reset_unix_s),
                    run.started_unix_s,
                    run.baseline_driver_reset_unix_s,
                );
                if reset {
                    unstable(UnstableReason::DriverReset, &mut session);
                    format!(
                        "Millivolt closed during a run and the graphics driver reset, so {name} was marked Unstable."
                    )
                } else {
                    "Millivolt closed during a run, so that run was discarded.".to_string()
                }
            } else if state.and_then(|s| s.previous_boot_clean) == Some(true) {
                "Windows restarted during a run, so that run was discarded.".to_string()
            } else {
                unstable(UnstableReason::UnexpectedRestart, &mut session);
                format!(
                    "Windows restarted unexpectedly during a run, so {name} was marked Unstable."
                )
            }
        }
        None => "Millivolt was closed during the benchmark.".to_string(),
    };
    let needs_restore = !queue.ownership_lost && queue.last_owned_revision.is_some();
    queue.restore_status = if queue.ownership_lost {
        RestoreStatus::Superseded
    } else if needs_restore {
        RestoreStatus::Pending
    } else {
        // Legacy queue without ownership evidence: never auto-restore it.
        RestoreStatus::Unnecessary
    };
    session.status = SessionStatus::Paused {
        reason: reason.clone(),
    };
    analyze_session(&mut session);
    store.save_session(&session)?;
    store.save_queue(&queue)?;
    info!(%reason, needs_restore, "interrupted benchmark queue paused");
    Ok(Some(RecoveredQueue {
        reason,
        needs_restore,
    }))
}

#[path = "stress.rs"]
mod stress;
#[path = "auto_tune/runner.rs"]
mod tune;
pub use tune::{TuneError, TuneRequest};

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
