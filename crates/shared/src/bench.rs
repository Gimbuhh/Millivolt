//! Benchmark engine contracts: queue definitions, persisted results, and
//! the anonymous-pipe protocol between the desktop backend and `millivolt-bench.exe`.
//!
//! Results are stored by the desktop backend under `%LOCALAPPDATA%\Millivolt\benchmarks\`
//!; every file carries `schema_version`.

use serde::{Deserialize, Serialize};

use crate::telemetry::FrameSample;
use crate::types::{ProfileId, TuningProfile};

/// Schema version of `queue.json`, `session.json` and run sample files.
pub const BENCH_SCHEMA_VERSION: u32 = 1;

/// Durable restoration state tracked separately from benchmark and stress results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreStatus {
    /// No restore has been queued yet.
    #[default]
    None,
    /// Cleanup was queued and still needs to be confirmed or reconciled.
    Pending,
    /// Previous settings (or Stock after a failure) were confirmed on the card.
    Confirmed,
    /// Nothing needed to be restored (e.g. Safe Mode, reboot, or legacy queue).
    Unnecessary,
    /// Another tuning action intervened, so this job lost ownership and left the card alone.
    Superseded,
}

/// Most profiles one queue may compare, Stock included.
pub const MAX_BENCH_PROFILES: usize = 8;
/// Runs per profile (results are averaged).
pub const MIN_RUNS_PER_PROFILE: u32 = 1;
pub const MAX_RUNS_PER_PROFILE: u32 = 5;
pub const DEFAULT_RUNS_PER_PROFILE: u32 = 3;
/// Mode A capture lengths offered in the UI (seconds); `None` = until stopped.
pub const CAPTURE_LENGTHS_S: [u32; 3] = [30, 60, 120];
pub const DEFAULT_CAPTURE_S: u32 = 60;
/// A capture "until stopped" must last at least this long to count.
pub const MIN_CAPTURE_S: u32 = 10;

/// Benchmark mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BenchMode {
    /// Mode A: the user plays a scene in a real game; PresentMon + NVML + CPU are captured.
    GameCapture,
    /// Mode B: Millivolt's two-phase `wgpu` screening workload (`millivolt-bench.exe`).
    Workload,
}

/// Missing in pre-1.1 queues and records, which must keep the original workload.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadScene {
    #[default]
    Classic,
    /// The original Cold Current runs were all headless.
    ColdCurrent,
    ColdCurrentVisible,
}

impl WorkloadScene {
    pub fn revision(self) -> u32 {
        if self == Self::Classic { 1 } else { 2 }
    }
    /// Only fixed switches select the embedded route. Older hosts
    /// start the workload without arguments and get Classic.
    pub const COLD_CURRENT_ARG: &'static str = "--cold-current";

    pub const VISIBLE_ARG: &'static str = "--cold-current-visible";
    /// Not a scene: the workload only keeps the card busy with a tiny offscreen picture
    /// beside an Auto-tune trial, until stdin closes.
    pub const KEEPALIVE_ARG: &'static str = "--keepalive";

    pub fn version_label(self, revision: Option<u32>) -> &'static str {
        match (self, revision) {
            (Self::ColdCurrent, Some(2)) => "Cold Current II (background)",
            (Self::ColdCurrentVisible, Some(2)) => "Cold Current II (window)",
            _ => self.label(),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::ColdCurrent => "Cold Current (background)",
            Self::ColdCurrentVisible => "Cold Current (window)",
        }
    }
}

/// Mode B length preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkloadPreset {
    /// Phase 1: 20 s, Phase 2: 45 s.
    #[default]
    Standard,
    /// Phase 1: 15 s, Phase 2: 30 s.
    Quick,
}

impl WorkloadPreset {
    /// `(phase1_ms, phase2_ms)` (Phase 1 15–30 s, Phase 2 30–60 s).
    pub fn phase_durations_ms(self) -> (u32, u32) {
        match self {
            Self::Standard => (20_000, 45_000),
            Self::Quick => (15_000, 30_000),
        }
    }
}

/// What the user asked to compare.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchQueueDefinition {
    pub mode: BenchMode,
    /// Profiles to compare. The engine always puts Stock first (the baseline).
    pub profiles: Vec<TuningProfile>,
    pub runs_per_profile: u32,
    /// Mode A capture length in seconds; `None` = until stopped.
    #[serde(default)]
    pub capture_s: Option<u32>,
    /// Mode B length.
    #[serde(default)]
    pub workload: WorkloadPreset,
    #[serde(default)]
    pub scene: WorkloadScene,
}

/// Why a definition was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BenchDefinitionError {
    #[error("choose at least one profile to compare with Stock")]
    NoProfiles,
    #[error("at most {MAX_BENCH_PROFILES} profiles (Stock included) can be compared")]
    TooManyProfiles,
    #[error("runs per profile must be {MIN_RUNS_PER_PROFILE}–{MAX_RUNS_PER_PROFILE}")]
    RunsOutOfRange,
    #[error("capture length must be one of 30, 60 or 120 seconds, or until stopped")]
    CaptureLengthOutOfRange,
    #[error("profile '{0}' is listed twice")]
    DuplicateProfile(String),
    #[error("profile '{0}' is not for GPU 0")]
    UnsupportedGpu(String),
}

impl BenchQueueDefinition {
    /// Validates bounds; profile values themselves are validated again by `hw-service`.
    pub fn validate(&self) -> Result<(), BenchDefinitionError> {
        let non_stock = self.profiles.iter().filter(|p| !p.is_stock()).count();
        if non_stock == 0 {
            return Err(BenchDefinitionError::NoProfiles);
        }
        if non_stock + 1 > MAX_BENCH_PROFILES {
            return Err(BenchDefinitionError::TooManyProfiles);
        }
        if !(MIN_RUNS_PER_PROFILE..=MAX_RUNS_PER_PROFILE).contains(&self.runs_per_profile) {
            return Err(BenchDefinitionError::RunsOutOfRange);
        }
        if let Some(s) = self.capture_s
            && !CAPTURE_LENGTHS_S.contains(&s)
        {
            return Err(BenchDefinitionError::CaptureLengthOutOfRange);
        }
        let mut seen = std::collections::HashSet::new();
        for p in &self.profiles {
            if !seen.insert(p.id.as_str().to_string()) {
                return Err(BenchDefinitionError::DuplicateProfile(p.id.to_string()));
            }
            if p.gpu != crate::types::GpuSelector::Index(0) {
                return Err(BenchDefinitionError::UnsupportedGpu(p.id.to_string()));
            }
        }
        Ok(())
    }
}

/// The tuning that was active before the queue started; abort and finish restore it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PriorTuning {
    Stock,
    /// A Daily profile was active: re-apply the service's Daily profile as Daily.
    Daily {
        profile_id: ProfileId,
    },
    /// A "try until reboot" profile was active: re-apply it as Session (same boot only).
    Session {
        profile: TuningProfile,
    },
}

/// Why a profile was marked Unstable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnstableReason {
    /// The workload's graphics device was lost (`DeviceLost`).
    DeviceLost,
    /// Windows reported a display-driver reset during the run.
    DriverReset,
    /// A frame took longer than the workload's frame timeout (the GPU hung).
    GpuStalled,
    /// The workload's check calculation gave a wrong result.
    CalculationErrors,
    /// The curve was gone after the run twice in a row (silent revert, e.g. a driver reload).
    SettingsReverted,
    /// The workload stopped without a result twice in a row.
    WorkloadFailed,
    /// The user said the game crashed during the capture.
    GameCrashed,
    /// Windows restarted unexpectedly during the run.
    UnexpectedRestart,
}

impl UnstableReason {
    pub fn describe(&self) -> &'static str {
        match self {
            Self::DeviceLost => "The graphics device was lost during the run",
            Self::DriverReset => "The graphics driver reset during the run",
            Self::GpuStalled => "The GPU stopped responding during the run",
            Self::CalculationErrors => "The GPU calculated wrong results",
            Self::SettingsReverted => "The settings didn't stick (the card went back to stock)",
            Self::WorkloadFailed => "The benchmark stopped without a result twice",
            Self::GameCrashed => "The game crashed during the capture",
            Self::UnexpectedRestart => "Windows restarted unexpectedly during the run",
        }
    }
}

/// Measured values of one committed run. Every sensor value is `Option`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunMetrics {
    /// Cold Current II section FPS in route order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section_fps: Option<[f64; 5]>,
    /// Sustained loss of utilization in the built-in scored phase.
    #[serde(default)]
    pub interference: bool,
    #[serde(default)]
    pub point_one_pct_low_fps: Option<f64>,
    #[serde(default)]
    pub spikes_per_minute: Option<f64>,
    #[serde(default)]
    pub joules_per_frame: Option<f64>,
    pub duration_s: f64,
    pub frames: u64,
    pub avg_fps: f64,
    /// FPS at the 99th-percentile frame time; `None` with fewer than 100 frames.
    pub one_pct_low_fps: Option<f64>,
    pub avg_frametime_ms: f64,
    pub avg_gpu_w: Option<f64>,
    /// Highest 4 Hz power sample (approximate peak).
    pub peak_gpu_w: Option<f64>,
    pub fps_per_w: Option<f64>,
    /// Reported (not effective) graphics clock.
    pub avg_gpu_clock_mhz: Option<f64>,
    pub peak_gpu_clock_mhz: Option<f64>,
    /// Effective clock; always `None` on NVIDIA.
    pub avg_effective_clock_mhz: Option<f64>,
    pub avg_gpu_temp_c: Option<f64>,
    pub max_gpu_temp_c: Option<f64>,
    pub avg_fan_pct: Option<f64>,
    pub avg_fan_rpm: Option<f64>,
    pub avg_cpu_w: Option<f64>,
    pub avg_cpu_temp_c: Option<f64>,
}

/// One committed run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunRecord {
    pub run_id: String,
    /// 1-based run number of this profile.
    pub run_number: u32,
    pub started_unix_s: u64,
    pub start_gpu_temp_c: Option<f32>,
    /// Temperature had settled before measuring (Mode B warm-up; Mode A best effort).
    pub thermally_settled: bool,
    /// Mode A: tracked game executable.
    #[serde(default)]
    pub game_exe: Option<String>,
    pub metrics: RunMetrics,
}

/// Paired FPS comparison with Stock. Legacy results lack paired evidence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Improvement,
    Regression,
    Equivalent,
    #[default]
    Inconclusive,
}

/// Averages of a profile's committed runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileSummary {
    #[serde(default)]
    pub comparison: Comparison,
    #[serde(default)]
    pub fps_interval_pct: Option<[f64; 2]>,
    pub runs: u32,
    pub mean: RunMetrics,
    /// Standard deviation of the per-run average FPS (`None` with one run).
    pub fps_stddev: Option<f64>,
    /// Change in average FPS vs the Stock mean of the same session.
    pub perf_vs_stock_pct: Option<f64>,
    /// Change in average GPU power vs Stock.
    pub power_delta_w: Option<f64>,
    /// `perf_vs_stock_pct` is smaller than the session's noise threshold.
    pub within_noise: bool,
}

/// Heuristic regression flags. Effective clock is unavailable on NVIDIA, so
/// clock stretching is only inferred from FPS vs the reported clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegressionFlag {
    /// Reported clock within 1% of Stock (or higher) but FPS lower than Stock beyond noise.
    PossibleClockStretching {
        fps_delta_pct: f64,
        clock_delta_pct: f64,
    },
    /// A higher memory offset scored lower than a lower offset on the same curve.
    PossibleMemoryErrorCorrection {
        compared_to: ProfileId,
        fps_delta_pct: f64,
    },
}

impl RegressionFlag {
    pub fn describe(&self) -> String {
        match self {
            Self::PossibleClockStretching {
                fps_delta_pct,
                clock_delta_pct,
            } => format!(
                "Possible clock stretching: {fps_delta_pct:+.1}% FPS at a {clock_delta_pct:+.1}% reported clock (estimated from FPS; effective clock isn't available on NVIDIA cards)"
            ),
            Self::PossibleMemoryErrorCorrection {
                compared_to,
                fps_delta_pct,
            } => format!(
                "Higher memory offset scored {fps_delta_pct:+.1}% vs '{compared_to}' (possible memory error correction)"
            ),
        }
    }
}

/// Results of one profile in a session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileResult {
    pub profile: TuningProfile,
    pub runs: Vec<RunRecord>,
    #[serde(default)]
    pub unstable: Option<UnstableReason>,
    #[serde(default)]
    pub summary: Option<ProfileSummary>,
    #[serde(default)]
    pub flags: Vec<RegressionFlag>,
    /// Run attempts that ended without data and without proving instability (workload error,
    /// discarded capture). A second one marks the profile Unstable (`WorkloadFailed`).
    #[serde(default)]
    pub failed_attempts: u32,
}

impl ProfileResult {
    pub fn new(profile: TuningProfile) -> Self {
        Self {
            profile,
            runs: Vec::new(),
            unstable: None,
            summary: None,
            flags: Vec::new(),
            failed_attempts: 0,
        }
    }
}

/// Where a session stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    /// Interrupted (app closed, Windows restarted, service error); can be resumed.
    Paused {
        reason: String,
    },
    Completed,
    Aborted,
}

/// Queue or quick capture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    #[default]
    Queue,
    /// A single capture of the current settings, started by the hotkey or WS action without a queue.
    QuickCapture,
    /// A stress test (progress only; its results are a `StressRecord`, not a session).
    StressTest,
    /// Progress only. The recommendation lives in the Auto-tune checkpoint.
    AutoTune,
}

/// Session-wide analysis notes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionAnalysis {
    /// Smallest FPS difference treated as real, in percent.
    pub noise_threshold_pct: f64,
    /// No profile had two or more runs, so the noise threshold is a fixed guess.
    pub low_confidence: bool,
    /// At least two profiles shared a curve and differed only in memory offset.
    pub memory_check_evaluated: bool,
}

/// Scene, presentation and phase durations are stored in the queue definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasurementContext {
    pub methodology: u32,
    pub workload_revision: u32,
    /// Scored target of this built-in revision. Game settings are unknown.
    pub workload_size: [u32; 2],
    pub gpu_hash: Option<String>,
    pub driver: Option<String>,
}

/// This build's version, stored on benchmark, stress and Auto-tune records.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How a record's Millivolt version reads in history: `v1.2.0`, or `Before v1.2.0` for records
/// written before versions were stored.
pub fn app_version_label(version: Option<&str>) -> String {
    match version {
        Some(v) => format!("v{v}"),
        None => "Before v1.2.0".into(),
    }
}

impl MeasurementContext {
    pub fn current(identity: Option<(String, String)>) -> Self {
        let (gpu_hash, driver) = identity.unzip();
        Self {
            methodology: 2,
            workload_revision: 2,
            workload_size: [2560, 1440],
            gpu_hash,
            driver,
        }
    }
}

/// A benchmark session (`sessions\<id>\session.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchSession {
    #[serde(default)]
    pub context: Option<MeasurementContext>,
    /// The Millivolt version that recorded it, for reading only (comparisons go by `context`).
    /// Absent on records from before v1.2.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub schema_version: u32,
    pub id: String,
    #[serde(default)]
    pub kind: SessionKind,
    pub created_unix_s: u64,
    #[serde(default)]
    pub finished_unix_s: Option<u64>,
    pub status: SessionStatus,
    pub definition: BenchQueueDefinition,
    #[serde(default)]
    pub gpu_name: Option<String>,
    /// Mode B: adapter and backend the workload reported.
    #[serde(default)]
    pub workload_adapter: Option<String>,
    pub results: Vec<ProfileResult>,
    #[serde(default)]
    pub analysis: SessionAnalysis,
}

/// One 4 Hz telemetry sample stored with a run (CSV export, charts).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BenchTelemetrySample {
    /// Milliseconds since the run's measurement started.
    pub t_ms: u64,
    /// Mode B phase (1 or 2); `None` in Mode A.
    #[serde(default)]
    pub phase: Option<u8>,
    pub gpu_w: Option<f32>,
    pub gpu_temp_c: Option<f32>,
    pub gpu_clock_mhz: Option<u32>,
    pub gpu_usage_pct: Option<f32>,
    pub fan_pct: Option<u32>,
    pub fan_rpm: Option<u32>,
    pub cpu_w: Option<f32>,
    pub cpu_temp_c: Option<f32>,
}

/// Raw data of one committed run (`sessions\<id>\runs\<run_id>.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSamples {
    pub schema_version: u32,
    pub run_id: String,
    pub frames: Vec<FrameSample>,
    pub telemetry: Vec<BenchTelemetrySample>,
}

// ---------------------------------------------------------------------------------------------
// Live progress (desktop backend → UI, tray, WS)
// ---------------------------------------------------------------------------------------------

/// Why the reference-curve step is still waiting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceWait {
    /// Still collecting the first seconds of usage readings.
    #[default]
    Checking,
    /// Another app keeps the GPU busy.
    Busy,
    /// Idle, but warm; waiting for the temperature to drop.
    Cooling,
}

/// What the engine is doing right now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum BenchStep {
    Idle,
    Preparing,
    /// Waiting until the GPU is idle and cool, then capturing the stock reference curve.
    ReferenceCurve {
        waited_s: u32,
        #[serde(default)]
        waiting_for: ReferenceWait,
    },
    Applying,
    /// Mode B unscored warm-up until the temperature settles.
    WarmingUp {
        elapsed_s: u32,
        max_s: u32,
    },
    /// Mode A: waiting for the user to start the capture.
    WaitingForCapture,
    Capturing {
        elapsed_s: u32,
        total_s: Option<u32>,
    },
    /// Mode B measurement.
    Measuring {
        phase: u8,
        elapsed_s: u32,
        total_s: u32,
    },
    Checking,
    /// Stress test under load.
    Stressing {
        elapsed_s: u32,
        total_s: u32,
        #[serde(default)]
        load: crate::stress::StressLoad,
        #[serde(default)]
        checks_passed: u32,
    },
    /// Mode A: the game closed during the capture; did it crash?
    AskGameCrashed,
    Restoring,
}

/// Snapshot of the running (or last) benchmark for the UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BenchProgress {
    pub session_id: Option<String>,
    pub kind: SessionKind,
    pub mode: Option<BenchMode>,
    pub step: BenchStep,
    pub running: bool,
    /// Profile under test (display name) and its position.
    pub profile_name: Option<String>,
    pub profile_index: usize,
    pub profile_count: usize,
    pub run_number: u32,
    pub runs_per_profile: u32,
    /// Completed plan entries / total plan entries (progress bar).
    pub completed_runs: usize,
    pub total_runs: usize,
    pub gpu_temp_c: Option<f32>,
    pub gpu_w: Option<f32>,
    pub fps: Option<f32>,
    /// Temperature changed ≤ 1 °C over the settling window.
    pub temperature_settled: bool,
    /// Last notice for the user (e.g. "Profile X marked Unstable: …").
    pub notice: Option<String>,
    /// The notice after a job ended needs attention (a refusal, a failed restore); routine
    /// endings ("Benchmark finished.") are `false` and shown briefly.
    #[serde(default)]
    pub notice_warning: bool,
    /// A paused session that can be resumed or discarded.
    pub paused: Option<String>,
}

impl Default for BenchProgress {
    fn default() -> Self {
        Self {
            session_id: None,
            kind: SessionKind::Queue,
            mode: None,
            step: BenchStep::Idle,
            running: false,
            profile_name: None,
            profile_index: 0,
            profile_count: 0,
            run_number: 0,
            runs_per_profile: 0,
            completed_runs: 0,
            total_runs: 0,
            gpu_temp_c: None,
            gpu_w: None,
            fps: None,
            temperature_settled: false,
            notice: None,
            notice_warning: false,
            paused: None,
        }
    }
}

impl BenchProgress {
    /// The engine is recording frames (tray amber, `capture_active`).
    pub fn capturing(&self) -> bool {
        matches!(self.step, BenchStep::Capturing { .. })
    }
}

/// Small in-game indicator shown by the overlay during a Mode A capture .
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureIndicator {
    /// `true` while recording; `false` while waiting for the user to start.
    pub recording: bool,
    pub elapsed_s: u32,
    pub total_s: Option<u32>,
    /// e.g. "2/4 · run 1/3"
    pub step: String,
}

// ---------------------------------------------------------------------------------------------
// Workload pipe protocol (`millivolt-bench.exe`, inherited anonymous pipes, length-prefixed JSON)
// ---------------------------------------------------------------------------------------------

/// Fixed workload seed; changing it changes the scene, so it is versioned with the workload.
pub const WORKLOAD_SEED: u64 = 0x6D56_0006_BE4C_0001;

/// Desktop → workload (stdin).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum WorkloadCommand {
    /// Run the unscored Phase-2 load until the next command (thermal equalization).
    WarmUp,
    /// Measure Phase 1 then Phase 2, then report `Finished` and exit.
    Measure { phase1_ms: u32, phase2_ms: u32 },
    /// Stress test: repeat `cycle` for `duration_ms`, reading the calculation check every
    /// `STRESS_CHECK_INTERVAL_MS`, then report `Finished` and exit. With `bandwidth_ms`, the
    /// memory bandwidth load follows for that long and reports `Bandwidth` before `Finished`.
    Stress {
        duration_ms: u32,
        #[serde(default, skip_serializing_if = "is_zero")]
        bandwidth_ms: u32,
        #[serde(default, skip_serializing_if = "crate::StressCycle::is_full")]
        cycle: crate::StressCycle,
    },
    /// Stop and exit.
    Stop,
    /// Visible scene only: the first one opens the window with this state; later ones show or
    /// hide it. Handled beside the load, never in place of a load command.
    Window { window: WorkloadWindow },
    /// Visible scene only: what the window's header and status strip show.
    Hud { hud: WorkloadHud },
}

/// The Cold Current window's state, kept by Millivolt between the workload processes of one
/// job (a benchmark starts one per run).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkloadWindow {
    #[serde(default)]
    pub layout: HudLayout,
    #[serde(default)]
    pub hide_hud: bool,
    pub visible: bool,
    #[serde(default)]
    pub fullscreen: bool,
    /// Windowed position and size `[x, y, width, height]` in Windows' placement coordinates.
    #[serde(default)]
    pub rect: Option<[i32; 4]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudLayout {
    #[default]
    Cinematic,
    Compact,
    Detailed,
}

impl HudLayout {
    pub fn next_layout(self) -> Self {
        match self {
            Self::Cinematic => Self::Compact,
            Self::Compact => Self::Detailed,
            Self::Detailed => Self::Cinematic,
        }
    }
}
impl Default for WorkloadWindow {
    fn default() -> Self {
        Self {
            layout: HudLayout::default(),
            hide_hud: false,
            visible: true,
            fullscreen: false,
            rect: None,
        }
    }
}

/// Readings and progress for the Cold Current window. The workload measures its own frame
/// rate; everything else comes from Millivolt.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkloadHud {
    pub profile: String,
    /// What the test is doing, for example "Sustained load".
    pub phase: String,
    pub elapsed_s: u32,
    /// 0 when there is no time to show.
    pub total_s: u32,
    /// `total_s` is a limit, not a fixed length (the warm-up ends once the card is settled).
    #[serde(default)]
    pub up_to: bool,
    pub gpu_temp_c: Option<f32>,
    pub gpu_w: Option<f32>,
    pub clock_mhz: Option<u32>,
    #[serde(default)]
    pub voltage_cap: HudVoltageCap,
}

/// The voltage cap the Cold Current window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudVoltageCap {
    /// Not known yet, or the card doesn't match the profile.
    #[default]
    Unknown,
    /// The card runs at stock clocks and voltage.
    Stock,
    /// The applied profile caps the voltage at this many millivolts.
    Capped(u32),
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// Workload → desktop (stdout).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WorkloadEvent {
    Ready {
        #[serde(default)]
        revision: u32,
        #[serde(default)]
        scene: WorkloadScene,
        adapter: String,
        backend: String,
    },
    /// Display only. Never enters the scored frame stream.
    WarmUpFps {
        fps: f32,
    },
    /// Phase 1 or 2 started.
    Phase {
        phase: u8,
    },
    /// Completed GPU frames since the last batch (frame time = completion interval).
    Frames {
        phase: u8,
        samples: Vec<FrameSample>,
    },
    /// The check calculation of a phase matched (or not) the CPU reference.
    Checksum {
        phase: u8,
        ok: bool,
    },
    /// The memory bandwidth load's median throughput, and whether its data check matched.
    Bandwidth {
        gbs: f64,
        ok: bool,
    },
    Finished,
    DeviceLost {
        reason: String,
    },
    /// A frame did not finish within the workload's frame timeout: the GPU hung.
    Stalled {
        reason: String,
    },
    Error {
        message: String,
    },
    /// The Cold Current window was shown, hidden, moved or switched to or from fullscreen.
    Window {
        window: WorkloadWindow,
    },
    /// Stop was chosen in the Cold Current window.
    StopRequested,
}
