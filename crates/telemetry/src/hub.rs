//! Unified telemetry hub aggregating NVML GPU stats, two-tier CPU/RAM sensors, foreground-game
//! tracking, PresentMon frame telemetry, and the per-frame ring buffer.

use std::path::PathBuf;
use std::sync::Arc;

use millivolt_shared::{
    ClientKind, Clock, CpuSensorProvider, FrameBatch, GameInfo, GraphicsApi, PIPE_NAME,
    PresentMonStatus, ProfileId, SafetyState, SystemClock, TelemetrySnapshot, TelemetrySource,
    UndervoltIndicator,
};

use crate::candidate::Candidate;
use crate::cpu::{PdhCpuSensorProvider, PipeServiceCpuClient, TieredCpuSensorProvider};
use crate::game_watcher::{
    ForegroundWindowProvider, GameWatcher, GameWatcherConfig, WatchedGame, Win32ForegroundProvider,
};
use crate::nvml::{GpuTelemetryReader, NvmlGpuReader};
use crate::presentmon::ffi::NativePresentMonBackend;
use crate::presentmon::{PresentMonBackend, PresentMonClient};
use crate::ring_buffer::{DEFAULT_RING_CAPACITY, FrameRingBuffer};
use crate::steady::{CpuUsageAverage, OnePercentLow};
use crate::virtual_frames::{PipeGameFrameClient, VirtualDisplayFrames};

/// Most recently confirmed games remembered so alt-tabbing between games re-attaches without
/// re-running the steady-frame dwell check.
const MAX_KNOWN_GAMES: usize = 16;

/// How long a fullscreen app on a virtual display must keep the graphics card busy before it
/// counts as a game without frame data.
const UNSEEN_GAME_DWELL_MS: u64 = 3_000;

/// Graphics card usage that counts as busy for [`UNSEEN_GAME_DWELL_MS`]. Wuthering Waves read
/// 18 to 34 % on the reference card; everything else on that desktop stayed below 2 % each.
const UNSEEN_GAME_MIN_GPU_PCT: f32 = 10.0;

/// What [`TelemetryHub::look_for_game`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameSearch {
    /// Nothing that another look soon would settle.
    Idle,
    /// The focused app may be a game. Look again soon.
    Looking,
    /// It is drawing steadily and will most likely be the game.
    Likely,
    /// The next snapshot has the game.
    Found,
}

/// Optional read-only module-based Graphics API enrichment (no injection, no hooks).
pub trait GraphicsApiEnricher: Send + Sync {
    fn detect_api(&self, pid: u32) -> Option<GraphicsApi>;
}

/// No-op production graphics API enricher: Millivolt relies strictly on PresentMon ETW
/// (`PM_METRIC_PRESENT_RUNTIME`) and never calls `CreateToolhelp32Snapshot(TH32CS_SNAPMODULE)` on
/// game PIDs (which internally requests `PROCESS_VM_READ` and reads target PEB memory).
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32GraphicsApiEnricher;

impl GraphicsApiEnricher for Win32GraphicsApiEnricher {
    fn detect_api(&self, _pid: u32) -> Option<GraphicsApi> {
        None
    }
}

/// Configuration for building a live [`TelemetryHub`].
#[derive(Clone, Debug)]
pub struct LiveTelemetryConfig {
    pub gpu_index: u32,
    pub pipe_name: String,
    pub client_kind: ClientKind,
    pub use_service_cpu_sensors: bool,
    /// Get the frames of a game on a virtual display from the service.
    pub use_service_frames: bool,
    pub override_pid: Option<u32>,
    /// Lowercase executable names the user marked "Not a game".
    pub ignored_exes: Vec<String>,
    pub presentmon_dll_override: Option<PathBuf>,
    pub ring_capacity: usize,
}

impl Default for LiveTelemetryConfig {
    fn default() -> Self {
        Self {
            gpu_index: 0,
            pipe_name: PIPE_NAME.to_string(),
            client_kind: ClientKind::Cli,
            use_service_cpu_sensors: true,
            use_service_frames: true,
            override_pid: None,
            ignored_exes: Vec::new(),
            presentmon_dll_override: None,
            ring_capacity: DEFAULT_RING_CAPACITY,
        }
    }
}

/// Concrete type alias for the production Windows telemetry hub.
pub type LiveTelemetryHub = TelemetryHub<
    NvmlGpuReader,
    TieredCpuSensorProvider<PdhCpuSensorProvider, PipeServiceCpuClient<SystemClock>>,
    Win32ForegroundProvider,
    NativePresentMonBackend,
    Win32GraphicsApiEnricher,
    SystemClock,
>;

/// Core telemetry aggregator producing slow [`TelemetrySnapshot`]s and incremental [`FrameBatch`]es.
pub struct TelemetryHub<G, Cpu, W, Pm, Enrich, Clk>
where
    G: GpuTelemetryReader,
    Cpu: CpuSensorProvider,
    W: ForegroundWindowProvider,
    Pm: PresentMonBackend,
    Enrich: GraphicsApiEnricher,
    Clk: Clock,
{
    gpu: G,
    cpu: Cpu,
    watcher: GameWatcher<W, Clk>,
    presentmon: PresentMonClient<Pm, Clk>,
    enricher: Enrich,
    clock: Arc<Clk>,
    ring_buffer: FrameRingBuffer,
    one_pct_low: OnePercentLow,
    cpu_usage: CpuUsageAverage,
    pending_batches: Vec<FrameBatch>,
    virtual_frames: Option<VirtualDisplayFrames>,
    /// The tracked game, while it is on a virtual display (see [`Self::update_virtual_display`]).
    virtual_display_pid: Option<u32>,
    presentmon_was_connected: bool,
    tuning_only: bool,
    service_paused: bool,
    active_game: Option<WatchedGame>,
    /// Games already confirmed during this session (oldest first), so alt-tabbing back to one
    /// attaches immediately instead of re-qualifying from scratch.
    known_games: Vec<WatchedGame>,
    probe_candidate: Option<Candidate>,
    /// Frames of a game that was just found, from before it was tracked (PID, frames).
    first_frames: Option<FrameBatch>,
    /// Fullscreen app on a virtual display without frame data, and since when (PID, ms).
    unseen_candidate: Option<(u32, u64)>,
    last_gpu_usage_pct: Option<f32>,
    last_pid: Option<u32>,
    cached_enriched_api: Option<(u32, Option<GraphicsApi>)>,
    active_profile: Option<ProfileId>,
    undervolt_indicator: Option<UndervoltIndicator>,
    safety: SafetyState,
}

impl LiveTelemetryHub {
    /// Construct a production Windows telemetry hub (NVML + Tiered PawnIO/PDH + PresentMon + Watcher).
    pub fn new_live(config: LiveTelemetryConfig) -> Self {
        let clock = Arc::new(SystemClock);
        let virtual_frames = config.use_service_frames.then(|| {
            let client = PipeGameFrameClient::new(config.pipe_name.clone(), config.client_kind);
            VirtualDisplayFrames::new(Box::new(client))
        });
        let gpu = NvmlGpuReader::open(config.gpu_index);
        let pdh = PdhCpuSensorProvider::new();
        let svc_client = Some(PipeServiceCpuClient::new(
            config.pipe_name,
            config.client_kind,
            Arc::clone(&clock),
        ));
        let cpu = TieredCpuSensorProvider::new(pdh, svc_client);
        cpu.set_service_enabled(config.use_service_cpu_sensors);

        let mut watcher = GameWatcher::new(
            Win32ForegroundProvider,
            Arc::clone(&clock),
            GameWatcherConfig::default(),
        );
        if let Some(pid) = config.override_pid {
            watcher.set_override_pid(Some(pid));
        }
        watcher.set_user_excluded_exes(config.ignored_exes);

        let pm_backend = NativePresentMonBackend::new(config.presentmon_dll_override);
        let presentmon = PresentMonClient::new(pm_backend, Arc::clone(&clock));

        let mut hub = TelemetryHub::new(
            gpu,
            cpu,
            watcher,
            presentmon,
            Win32GraphicsApiEnricher,
            clock,
            config.ring_capacity,
        );
        hub.virtual_frames = virtual_frames;
        hub
    }

    /// Toggle Tier 1 (`hw-service` PawnIO) CPU sensor queries at runtime (Settings -> CPU backend).
    pub fn set_use_service_cpu_sensors(&self, enabled: bool) {
        self.cpu.set_service_enabled(enabled);
    }
}

impl<G, Cpu, W, Pm, Enrich, Clk> TelemetryHub<G, Cpu, W, Pm, Enrich, Clk>
where
    G: GpuTelemetryReader,
    Cpu: CpuSensorProvider,
    W: ForegroundWindowProvider,
    Pm: PresentMonBackend,
    Enrich: GraphicsApiEnricher,
    Clk: Clock,
{
    pub fn new(
        gpu: G,
        cpu: Cpu,
        watcher: GameWatcher<W, Clk>,
        presentmon: PresentMonClient<Pm, Clk>,
        enricher: Enrich,
        clock: Arc<Clk>,
        ring_capacity: usize,
    ) -> Self {
        Self {
            gpu,
            cpu,
            watcher,
            presentmon,
            enricher,
            clock,
            ring_buffer: FrameRingBuffer::new(ring_capacity),
            one_pct_low: OnePercentLow::default(),
            cpu_usage: CpuUsageAverage::default(),
            pending_batches: Vec::new(),
            virtual_frames: None,
            virtual_display_pid: None,
            presentmon_was_connected: false,
            tuning_only: false,
            service_paused: false,
            active_game: None,
            known_games: Vec::new(),
            probe_candidate: None,
            first_frames: None,
            unseen_candidate: None,
            last_gpu_usage_pct: None,
            last_pid: None,
            cached_enriched_api: None,
            active_profile: None,
            undervolt_indicator: None,
            safety: SafetyState::Normal,
        }
    }

    pub fn set_override_pid(&mut self, pid: Option<u32>) {
        self.watcher.set_override_pid(pid);
        self.probe_candidate = None;
        self.presentmon.clear_probe();
        if pid.is_none() {
            self.active_game = None;
        }
    }

    pub fn override_pid(&self) -> Option<u32> {
        self.watcher.override_pid()
    }

    /// Replace the user's "Not a game" list; drops the tracked game at once if it is now listed.
    pub fn set_ignored_exes(&mut self, exes: Vec<String>) {
        self.watcher.set_user_excluded_exes(exes);
        if self.watcher.override_pid().is_some() {
            return;
        }
        if self
            .active_game
            .as_ref()
            .is_some_and(|g| self.watcher.is_user_excluded(&g.exe_name))
        {
            self.active_game = None;
        }
        self.known_games
            .retain(|g| !self.watcher.is_user_excluded(&g.exe_name));
        if self
            .probe_candidate
            .as_ref()
            .is_some_and(|c| self.watcher.is_user_excluded(&c.game.exe_name))
        {
            self.probe_candidate = None;
            self.presentmon.clear_probe();
        }
    }

    pub fn set_service_state(
        &mut self,
        active_profile: Option<ProfileId>,
        undervolt_indicator: Option<UndervoltIndicator>,
        safety: SafetyState,
    ) {
        self.active_profile = active_profile;
        self.undervolt_indicator = undervolt_indicator;
        self.safety = safety;
    }

    /// Stop both foreground/PID queries and frame collection, including fallback
    /// detection when PresentMon is unavailable. Keep hardware sensors live.
    pub fn set_tuning_only(&mut self, enabled: bool) {
        self.tuning_only = enabled;
        self.presentmon.set_paused(enabled || self.service_paused);
        if enabled {
            self.watcher.clear_tracking();
            self.probe_candidate = None;
            self.active_game = None;
            self.known_games.clear();
            self.cached_enriched_api = None;
            self.last_pid = None;
            self.clear_frames();
            self.pending_batches.clear();
            self.leave_virtual_display();
        }
    }

    /// Pause/resume the PresentMon client while the PresentMon Service is being updated.
    pub fn set_presentmon_paused(&mut self, paused: bool) {
        self.service_paused = paused;
        self.presentmon.set_paused(paused || self.tuning_only);
        if paused {
            self.probe_candidate = None;
            self.leave_virtual_display();
        }
    }

    /// Fast-path frame drain for up-to-60 Hz frametime graph streaming without polling NVML/CPU.
    pub fn poll_frames_only(&mut self) -> Option<FrameBatch> {
        let batch = match (self.virtual_display_pid, &mut self.virtual_frames) {
            (Some(pid), Some(frames)) => frames.poll(pid, self.clock.monotonic_ms())?,
            _ => self.presentmon.consume_frames_only()?,
        };
        self.keep_frames(&batch);
        Some(batch)
    }

    /// Every new frame passes through here, whichever source it came from.
    fn keep_frames(&mut self, batch: &FrameBatch) {
        self.ring_buffer.push_slice(&batch.samples);
        self.one_pct_low.push(&batch.samples);
    }

    fn clear_frames(&mut self) {
        self.ring_buffer.clear();
        self.one_pct_low.clear();
    }

    /// Whether the tracked game's frames come from the service's own capture, if from anywhere.
    pub fn on_virtual_display(&self) -> bool {
        self.virtual_display_pid.is_some()
    }

    /// Note whether the tracked game is on a virtual display. Once it was seen filling one, it
    /// counts as being there until it no longer does and the PresentMon Service has frames for
    /// it. So neither minimising it nor a stray frame, which PresentMon does see now and then on
    /// a virtual display, restarts the capture.
    fn update_virtual_display(&mut self, target_pid: Option<u32>, presentmon_has_frames: bool) {
        let connected = matches!(self.presentmon.status(), PresentMonStatus::Connected { .. });
        let there = target_pid.filter(|&pid| {
            connected
                && if self.virtual_display_pid == Some(pid) {
                    !presentmon_has_frames || self.watcher.fills_indirect_display(pid)
                } else {
                    !presentmon_has_frames && self.watcher.fills_indirect_display(pid)
                }
        });
        if there != self.virtual_display_pid {
            self.leave_virtual_display();
            self.virtual_display_pid = there;
        }
    }

    fn leave_virtual_display(&mut self) {
        if self.virtual_display_pid.take().is_some() {
            // The two sources count time differently, so their frames never share a graph.
            self.clear_frames();
            if let Some(frames) = &mut self.virtual_frames {
                frames.stop();
            }
        }
    }

    /// The tracked game's frames of the last `span_ms`, for a graph that starts now.
    pub fn recent_frames(&self, span_ms: f64) -> Option<FrameBatch> {
        let from = self.ring_buffer.latest()?.t_ms - span_ms;
        Some(FrameBatch {
            pid: self.last_pid?,
            samples: self.ring_buffer.iter().filter(|s| s.t_ms >= from).collect(),
        })
    }

    pub fn ring_buffer(&self) -> &FrameRingBuffer {
        &self.ring_buffer
    }

    pub fn gpu_reader(&self) -> &G {
        &self.gpu
    }

    fn resolve_graphics_api(&mut self, pid: u32, pm_api: GraphicsApi) -> GraphicsApi {
        // Production uses only PresentMon. Tests may supply an enricher.
        if matches!(pm_api, GraphicsApi::D3d9) {
            return GraphicsApi::D3d9;
        }
        let detected = match self.cached_enriched_api {
            Some((cached_pid, api)) if cached_pid == pid => api,
            _ => {
                let api = self.enricher.detect_api(pid);
                self.cached_enriched_api = Some((pid, api));
                api
            }
        };
        detected.unwrap_or(pm_api)
    }

    /// Whether `pid`, for which PresentMon has no frames, is a game on a virtual display.
    ///
    /// PresentMon follows each frame to the screen, and on an indirect display (Parsec's, for
    /// example) it never completes one, so the normal frame check can't pass there. The app must
    /// cover the display and keep the graphics card busy for [`UNSEEN_GAME_DWELL_MS`] instead.
    fn is_unseen_game(&mut self, pid: u32) -> bool {
        let busy = self
            .last_gpu_usage_pct
            .is_some_and(|pct| pct >= UNSEEN_GAME_MIN_GPU_PCT);
        if !busy || !self.watcher.fills_indirect_display(pid) {
            self.unseen_candidate = None;
            return false;
        }
        let now_ms = self.clock.monotonic_ms();
        match self.unseen_candidate {
            Some((seen, since_ms)) if seen == pid => {
                now_ms.saturating_sub(since_ms) >= UNSEEN_GAME_DWELL_MS
            }
            _ => {
                self.unseen_candidate = Some((pid, now_ms));
                false
            }
        }
    }

    /// The process that owns the focused window, without opening the process.
    pub fn focused_pid(&self) -> Option<u32> {
        self.watcher.focused_pid()
    }

    /// Whether the currently focused window passes basic non-game exclusions. Only called when
    /// [`Self::focused_pid`] changes, so desktop-to-desktop switches don't trigger full snapshots.
    pub fn is_focused_eligible(&self) -> bool {
        self.watcher.query_eligible_foreground().is_some()
    }

    /// Remember a confirmed game so switching back to it doesn't re-run the dwell check.
    fn remember_game(&mut self, game: &WatchedGame) {
        self.known_games.retain(|g| g.pid != game.pid);
        if self.known_games.len() >= MAX_KNOWN_GAMES {
            self.known_games.remove(0);
        }
        self.known_games.push(game.clone());
    }

    /// Look at the focused app, which isn't the tracked game: its frame rate, if it has one. Its
    /// frames are kept with the candidate.
    fn look_at(&mut self, app: &WatchedGame) -> Option<f32> {
        let now_ms = self.clock.monotonic_ms();
        let sample = self.presentmon.probe_candidate(app.pid);
        let candidate = match self.probe_candidate.take() {
            Some(candidate) if candidate.game.pid == app.pid => candidate,
            _ => Candidate::new(app.clone(), now_ms),
        };
        let candidate = self.probe_candidate.insert(candidate);
        if let Some(sample) = sample {
            let frames = self
                .presentmon
                .consume_probe_frames(sample.swapchain_address);
            candidate.add(frames, now_ms);
            Some(sample.frames.fps)
        } else if self.presentmon.is_probing(app.pid) {
            let frames = self.presentmon.consume_probe_frames(0);
            candidate.add(frames, now_ms);
            None
        } else {
            None
        }
    }

    /// The candidate is a game: track it from the next snapshot on.
    fn accept_candidate(&mut self) {
        if let Some(candidate) = self.probe_candidate.take() {
            self.remember_game(&candidate.game);
            self.first_frames = Some(FrameBatch {
                pid: candidate.game.pid,
                samples: candidate.frames,
            });
            self.active_game = Some(candidate.game);
        }
    }

    /// Whether [`Self::look_for_game`] may find a game before the next snapshot.
    pub fn is_looking_for_game(&self) -> bool {
        self.probe_candidate
            .as_ref()
            .is_some_and(|c| c.worth_a_close_look(self.clock.monotonic_ms()))
    }

    /// Look once more at the app that the last snapshot found in focus, without reading any
    /// sensor. Snapshots are up to half a second apart, too slow to notice a game as it starts.
    pub fn look_for_game(&mut self) -> GameSearch {
        if self.tuning_only
            || self.watcher.override_pid().is_some()
            || !self.is_looking_for_game()
            || !self.presentmon.is_connected()
        {
            return GameSearch::Idle;
        }
        // The snapshot checked that the app can be a game; now only its focus matters. Another
        // window may take that for a moment while a game starts.
        let focused = self.watcher.focused_pid();
        let candidate = self.probe_candidate.as_ref().map(|c| &c.game);
        let Some(app) = candidate.filter(|app| Some(app.pid) == focused).cloned() else {
            return GameSearch::Looking;
        };
        self.look_at(&app);
        let replaces_another = self.active_game.is_some();
        match &self.probe_candidate {
            Some(candidate) if candidate.is_game(replaces_another) => {
                self.unseen_candidate = None;
                self.accept_candidate();
                GameSearch::Found
            }
            Some(candidate) if candidate.is_likely() => GameSearch::Likely,
            _ => GameSearch::Looking,
        }
    }

    fn resolve_target_game(&mut self) -> Option<WatchedGame> {
        // 1. Manual `--pid` override always wins directly.
        if self.watcher.override_pid().is_some() {
            self.probe_candidate = None;
            self.presentmon.clear_probe();
            self.active_game = self.watcher.poll();
            return self.active_game.clone();
        }

        // 2. If PresentMon Service is unavailable, keep the currently tracked game as long as
        //    its process is still alive (TEL-8), falling back to the watcher only when there is
        //    no live tracked game.
        if !self.presentmon.is_connected() {
            self.presentmon_was_connected = false;
            self.probe_candidate = None;
            if let Some(ref active) = self.active_game {
                if self.watcher.is_process_alive(active.pid) {
                    return self.active_game.clone();
                }
                self.active_game = None;
            }
            self.active_game = self.watcher.poll();
            return self.active_game.clone();
        }
        if !self.presentmon_was_connected {
            self.presentmon_was_connected = true;
            self.clear_frames();
        }

        // 3. Drop active game immediately if its process exited.
        if let Some(ref active) = self.active_game
            && !self.watcher.is_process_alive(active.pid)
        {
            let dead_pid = active.pid;
            self.active_game = None;
            self.known_games.retain(|g| g.pid != dead_pid);
        }

        // 4. PresentMon-verified promotion & retargeting:
        //    - Non-presenting desktop apps (even if NOT on any blocklist) produce no swapchain
        //      frames in PresentMon and therefore NEVER become active or steal focus from a game.
        //    - Switching away from an already-alive game requires sustained presentation (>= 10 FPS
        //      across 2 consecutive polls) from the new candidate.
        //    - On a virtual display PresentMon has no frames for any app; see `is_unseen_game`.
        //      That weaker check never replaces a game that is already tracked, because the
        //      tracked game itself may be what keeps the graphics card busy.
        match self.watcher.query_eligible_foreground() {
            Some(fg) => {
                if self.active_game.as_ref().is_some_and(|a| a.pid == fg.pid) {
                    self.probe_candidate = None;
                    self.presentmon.clear_probe();
                    self.unseen_candidate = None;
                    return self.active_game.clone();
                }

                // A game already confirmed in this session (same PID and exe name) re-attaches
                // immediately on Alt-Tab instead of repeating the steady-frame dwell check.
                if self.known_games.contains(&fg) {
                    self.probe_candidate = None;
                    self.presentmon.clear_probe();
                    self.unseen_candidate = None;
                    self.remember_game(&fg);
                    self.active_game = Some(fg);
                    return self.active_game.clone();
                }

                let required_hits: u32 = if self.active_game.is_some() {
                    2
                } else if self.watcher.dwell_ms() == 0 {
                    1
                } else {
                    2
                };
                let min_fps: f32 = if self.active_game.is_some() {
                    10.0
                } else {
                    1.0
                };

                let is_presenting = self.look_at(&fg).is_some_and(|fps| fps >= min_fps);
                let Some(candidate) = &mut self.probe_candidate else {
                    return self.active_game.clone();
                };

                if is_presenting {
                    self.unseen_candidate = None;
                    candidate.hits = candidate.hits.saturating_add(1);
                    if candidate.hits >= required_hits
                        || candidate.is_game(self.active_game.is_some())
                    {
                        self.accept_candidate();
                    }
                } else if self.active_game.is_none() && self.is_unseen_game(fg.pid) {
                    self.remember_game(&fg);
                    self.active_game = Some(fg);
                    self.probe_candidate = None;
                    self.unseen_candidate = None;
                } else if let Some(candidate) = &mut self.probe_candidate {
                    candidate.hits = 0;
                }
            }
            None => {
                // Focus moved to an excluded shell/browser/IDE window: keep alive game sticky.
                self.probe_candidate = None;
                self.unseen_candidate = None;
                self.presentmon.clear_probe();
            }
        }

        self.active_game.clone()
    }
}

impl<G, Cpu, W, Pm, Enrich, Clk> TelemetrySource for TelemetryHub<G, Cpu, W, Pm, Enrich, Clk>
where
    G: GpuTelemetryReader,
    Cpu: CpuSensorProvider,
    W: ForegroundWindowProvider,
    Pm: PresentMonBackend,
    Enrich: GraphicsApiEnricher,
    Clk: Clock,
{
    fn poll_snapshot(&mut self) -> TelemetrySnapshot {
        use crate::stall::{HUB_STAGE, Stage};
        let timestamp_ms = self.clock.now_unix_ms();
        HUB_STAGE.enter(Stage::GpuSensors);
        let gpu = self.gpu.read_gpu();
        self.last_gpu_usage_pct = gpu.usage_pct;
        HUB_STAGE.enter(Stage::CpuSensors);
        let mut cpu = self.cpu.read_cpu_stats();
        cpu.usage_pct = self.cpu_usage.add(timestamp_ms, cpu.usage_pct);
        HUB_STAGE.enter(Stage::Memory);
        let mem = self.cpu.read_mem_stats();

        HUB_STAGE.enter(Stage::GameWatch);
        let watched = if self.tuning_only {
            None
        } else {
            self.resolve_target_game()
        };
        let target_pid = watched.as_ref().map(|w| w.pid);

        if target_pid != self.last_pid {
            self.clear_frames();
            self.cached_enriched_api = None;
            self.last_pid = target_pid;
        }
        if let Some(first) = self.first_frames.take()
            && Some(first.pid) == target_pid
        {
            self.keep_frames(&first);
            if !first.samples.is_empty() {
                self.pending_batches.push(first);
            }
        }

        HUB_STAGE.enter(Stage::PresentMon);
        let mut pm_out = self.presentmon.poll(target_pid);
        self.update_virtual_display(target_pid, pm_out.frames.is_some());
        if let (Some(pid), Some(frames)) = (self.virtual_display_pid, &mut self.virtual_frames) {
            let now_ms = self.clock.monotonic_ms();
            pm_out.batch = frames.poll(pid, now_ms);
            pm_out.frames = frames.stats(now_ms);
            pm_out.graphics_api = frames.graphics_api();
        }
        if let Some(batch) = pm_out.batch {
            self.keep_frames(&batch);
            self.pending_batches.push(batch);
        }
        if let Some(stats) = &mut pm_out.frames {
            stats.one_pct_low_fps = self.one_pct_low.fps();
        }

        HUB_STAGE.enter(Stage::GraphicsApi);
        let game = watched.map(|w| {
            let graphics_api = self.resolve_graphics_api(w.pid, pm_out.graphics_api);
            GameInfo {
                pid: w.pid,
                exe_name: w.exe_name,
                graphics_api,
                present_mode: pm_out.present_mode,
                virtual_display: self.virtual_display_pid == Some(w.pid),
            }
        });

        TelemetrySnapshot {
            timestamp_ms,
            gpu,
            cpu,
            mem,
            game,
            frames: pm_out.frames,
            active_profile: self.active_profile.clone(),
            undervolt_indicator: self.undervolt_indicator.clone(),
            safety: self.safety.clone(),
            capture: None,
        }
    }

    fn drain_frame_batches(&mut self) -> Vec<FrameBatch> {
        std::mem::take(&mut self.pending_batches)
    }

    fn presentmon_status(&self) -> PresentMonStatus {
        self.presentmon.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nvml::MockGpuReader;
    use crate::presentmon::{DynamicPollSample, PresentMonError};
    use millivolt_shared::{FrameSample, FrameStats, MockClock, MockCpuSensors, PresentMode};
    use millivolt_win32::window::ForegroundWindowInfo;

    struct FixedFg(Option<ForegroundWindowInfo>);
    impl ForegroundWindowProvider for FixedFg {
        fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
            self.0.clone()
        }
        fn query_process_name(&self, pid: u32) -> Option<String> {
            self.0
                .as_ref()
                .filter(|w| w.pid == pid)
                .map(|w| w.exe_name.clone())
        }
        fn is_process_alive(&self, pid: u32) -> bool {
            self.0.as_ref().is_some_and(|w| w.pid == pid)
        }
    }

    #[derive(Default)]
    struct StubPm {
        frames_taken: bool,
    }
    impl PresentMonBackend for StubPm {
        fn connect(&mut self) -> Result<String, PresentMonError> {
            Ok("3.5.0".into())
        }
        fn disconnect(&mut self) {}
        fn start_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
            Ok(())
        }
        fn stop_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
            Ok(())
        }
        fn poll_dynamic(
            &mut self,
            _pid: u32,
        ) -> Result<Option<DynamicPollSample>, PresentMonError> {
            Ok(Some(DynamicPollSample {
                swapchain_address: 1,
                frames: FrameStats {
                    fps: 144.0,
                    frametime_ms: 6.94,
                    one_pct_low_fps: Some(120.0),
                },
                present_mode: PresentMode::HardwareIndependentFlip,
                graphics_api: GraphicsApi::Dxgi,
            }))
        }
        fn consume_frames(
            &mut self,
            _pid: u32,
            _pref: Option<u64>,
        ) -> Result<Vec<FrameSample>, PresentMonError> {
            if std::mem::replace(&mut self.frames_taken, true) {
                return Ok(Vec::new());
            }
            Ok(vec![
                FrameSample {
                    t_ms: 10.0,
                    frametime_ms: 6.9,
                },
                FrameSample {
                    t_ms: 16.9,
                    frametime_ms: 18.2,
                },
            ])
        }
    }

    struct StubEnricher(Option<GraphicsApi>);
    impl GraphicsApiEnricher for StubEnricher {
        fn detect_api(&self, _pid: u32) -> Option<GraphicsApi> {
            self.0
        }
    }

    #[test]
    fn tuning_only_never_queries_windows_or_processes_even_with_a_manual_pid() {
        struct NoQueries;
        impl ForegroundWindowProvider for NoQueries {
            fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
                panic!("queried the foreground window");
            }
            fn query_process_name(&self, _: u32) -> Option<String> {
                panic!("looked up a process");
            }
            fn is_process_alive(&self, _: u32) -> bool {
                panic!("checked a process");
            }
        }

        let clock = Arc::new(MockClock::new(100));
        let mut hub = TelemetryHub::new(
            MockGpuReader::default(),
            MockCpuSensors::default(),
            GameWatcher::new(NoQueries, Arc::clone(&clock), GameWatcherConfig::default()),
            PresentMonClient::new(StubPm::default(), Arc::clone(&clock)),
            StubEnricher(None),
            clock,
            300,
        );
        hub.set_tuning_only(true);
        for pid in [None, Some(1234)] {
            hub.set_override_pid(pid);
            let snap = hub.poll_snapshot();
            assert!(snap.game.is_none() && snap.frames.is_none());
            assert!(hub.presentmon.is_paused());
            assert!(hub.poll_frames_only().is_none());
        }
    }

    #[test]
    fn hub_combines_gpu_cpu_game_enrichment_and_frame_batches() {
        let clock = Arc::new(MockClock::new(100));
        let cfg = GameWatcherConfig {
            dwell_ms: 0,
            ..Default::default()
        };
        let watcher = GameWatcher::new(
            FixedFg(Some(ForegroundWindowInfo {
                pid: 9001,
                exe_name: "Hades2.exe".into(),
                class_name: "GameWnd".into(),
                is_tool_window: false,
                is_minimized: false,
            })),
            Arc::clone(&clock),
            cfg,
        );
        let pm = PresentMonClient::new(StubPm::default(), Arc::clone(&clock));
        let mut hub = TelemetryHub::new(
            MockGpuReader::default(),
            MockCpuSensors::default(),
            watcher,
            pm,
            StubEnricher(Some(GraphicsApi::D3d12)),
            clock,
            300,
        );

        let snap = hub.poll_snapshot();
        assert_eq!(snap.gpu.effective_clock_mhz, None);
        assert_eq!(snap.game.as_ref().unwrap().exe_name, "Hades2.exe");
        assert_eq!(snap.game.as_ref().unwrap().graphics_api, GraphicsApi::D3d12);
        assert_eq!(
            snap.game.as_ref().unwrap().present_mode,
            PresentMode::HardwareIndependentFlip
        );
        assert_eq!(snap.frames.unwrap().fps, 144.0);
        assert_eq!(
            snap.frames.unwrap().one_pct_low_fps,
            None,
            "two frames say nothing about the slowest 1 %"
        );
        assert_eq!(hub.ring_buffer().len(), 2);
        assert_eq!(hub.ring_buffer().min_max_frametime_ms(), Some((6.9, 18.2)));
        let recent = hub.recent_frames(7_000.0).unwrap();
        assert_eq!((recent.pid, recent.samples.len()), (9001, 2));
        assert_eq!(hub.recent_frames(5.0).unwrap().samples.len(), 1);

        let batches = hub.drain_frame_batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].samples.len(), 2);
        assert!(hub.drain_frame_batches().is_empty());
        hub.set_tuning_only(true);
        hub.set_override_pid(Some(1234));
        hub.set_presentmon_paused(true);
        hub.set_presentmon_paused(false);
        assert!(hub.presentmon.is_paused());
        let quiet = hub.poll_snapshot();
        assert!(quiet.game.is_none() && quiet.frames.is_none());
        assert!(hub.poll_frames_only().is_none());
        assert!(hub.drain_frame_batches().is_empty());
        assert_eq!(hub.ring_buffer().len(), 0);
        hub.set_presentmon_paused(true);
        hub.set_tuning_only(false);
        assert!(hub.presentmon.is_paused());
        hub.set_presentmon_paused(false);
        hub.set_override_pid(None);
        assert!(hub.poll_snapshot().game.is_some());
    }

    #[test]
    fn unlisted_non_presenting_app_never_steals_tracking_from_active_game() {
        use std::collections::{HashMap, HashSet};
        use std::sync::Mutex;

        struct SwitchableFg {
            fg: Mutex<Option<ForegroundWindowInfo>>,
            alive: Mutex<HashSet<u32>>,
        }
        impl ForegroundWindowProvider for Arc<SwitchableFg> {
            fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
                self.fg.lock().unwrap().clone()
            }
            fn query_process_name(&self, pid: u32) -> Option<String> {
                self.fg
                    .lock()
                    .unwrap()
                    .as_ref()
                    .filter(|w| w.pid == pid)
                    .map(|w| w.exe_name.clone())
            }
            fn is_process_alive(&self, pid: u32) -> bool {
                self.alive.lock().unwrap().contains(&pid)
            }
        }

        struct PerPidPm {
            fps_by_pid: HashMap<u32, f32>,
        }
        impl PresentMonBackend for PerPidPm {
            fn connect(&mut self) -> Result<String, PresentMonError> {
                Ok("3.4.0".into())
            }
            fn disconnect(&mut self) {}
            fn start_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
                Ok(())
            }
            fn stop_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
                Ok(())
            }
            fn poll_dynamic(
                &mut self,
                pid: u32,
            ) -> Result<Option<DynamicPollSample>, PresentMonError> {
                Ok(self.fps_by_pid.get(&pid).map(|&fps| DynamicPollSample {
                    swapchain_address: pid as u64,
                    frames: FrameStats {
                        fps,
                        frametime_ms: 1000.0 / fps,
                        one_pct_low_fps: Some(fps * 0.9),
                    },
                    present_mode: PresentMode::HardwareComposedIndependentFlip,
                    graphics_api: GraphicsApi::Dxgi,
                }))
            }
            fn consume_frames(
                &mut self,
                pid: u32,
                _pref: Option<u64>,
            ) -> Result<Vec<FrameSample>, PresentMonError> {
                if self.fps_by_pid.contains_key(&pid) {
                    Ok(vec![FrameSample {
                        t_ms: 100.0,
                        frametime_ms: 2.78,
                    }])
                } else {
                    Ok(Vec::new())
                }
            }
        }

        let fg = Arc::new(SwitchableFg {
            fg: Mutex::new(Some(ForegroundWindowInfo {
                pid: 6360,
                exe_name: "Hades2.exe".into(),
                class_name: "GameWnd".into(),
                is_tool_window: false,
                is_minimized: false,
            })),
            alive: Mutex::new(HashSet::from([6360, 7000, 8000])),
        });

        let mut fps_by_pid = HashMap::new();
        fps_by_pid.insert(6360, 360.0); // Hades 2 presenting
        fps_by_pid.insert(8000, 120.0); // Second real game presenting
        // PID 7000 (`TotallyUnlistedApp.exe`) is NOT in fps_by_pid -> produces 0 frames.

        let clock = Arc::new(MockClock::new(100));
        let watcher = GameWatcher::new(
            Arc::clone(&fg),
            Arc::clone(&clock),
            GameWatcherConfig {
                dwell_ms: 0,
                ..Default::default()
            },
        );
        let pm = PresentMonClient::new(PerPidPm { fps_by_pid }, Arc::clone(&clock));
        let mut hub = TelemetryHub::new(
            MockGpuReader::default(),
            MockCpuSensors::default(),
            watcher,
            pm,
            StubEnricher(Some(GraphicsApi::D3d12)),
            clock,
            2400,
        );

        // 1. Lock onto Hades 2.
        let s1 = hub.poll_snapshot();
        assert_eq!(s1.game.as_ref().unwrap().pid, 6360);
        assert!(!hub.ring_buffer().is_empty());

        // 2. Focus moves to a completely unlisted non-3D app (not on any blocklist!).
        *fg.fg.lock().unwrap() = Some(ForegroundWindowInfo {
            pid: 7000,
            exe_name: "TotallyUnlistedApp.exe".into(),
            class_name: "AppWnd".into(),
            is_tool_window: false,
            is_minimized: false,
        });
        for _ in 0..5 {
            let s = hub.poll_snapshot();
            assert_eq!(s.game.as_ref().unwrap().pid, 6360);
            assert!(!hub.ring_buffer().is_empty());
        }

        // 3. Focus moves to a second real presenting game -> switches after 2 presenting polls.
        *fg.fg.lock().unwrap() = Some(ForegroundWindowInfo {
            pid: 8000,
            exe_name: "Cyberpunk2077.exe".into(),
            class_name: "GameWnd".into(),
            is_tool_window: false,
            is_minimized: false,
        });
        let s_probe = hub.poll_snapshot();
        assert_eq!(s_probe.game.as_ref().unwrap().pid, 6360); // 1st hit: still probing
        let s_promoted = hub.poll_snapshot();
        assert_eq!(s_promoted.game.as_ref().unwrap().pid, 8000); // 2nd hit: promoted!
    }

    /// Apps that present on their own schedule, on the test's clock.
    mod looking {
        use super::*;
        use std::sync::Mutex;
        use std::sync::atomic::Ordering;

        /// Which app has the focus, and when each one draws: PID, first and last frame, ms apart.
        struct Desktop {
            focused: Mutex<u32>,
            /// Questions about a window or process other than which one has the focus.
            inspected: std::sync::atomic::AtomicU32,
            apps: Vec<(u32, u64, u64, u64)>,
            clock: Arc<MockClock>,
        }
        impl ForegroundWindowProvider for Arc<Desktop> {
            fn focused_pid(&self) -> Option<u32> {
                Some(*self.focused.lock().unwrap()).filter(|&pid| pid != 0)
            }
            fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
                self.inspected.fetch_add(1, Ordering::Relaxed);
                self.focused_pid().map(|pid| ForegroundWindowInfo {
                    pid,
                    exe_name: format!("app{pid}.exe"),
                    class_name: "AppWnd".into(),
                    is_tool_window: false,
                    is_minimized: false,
                })
            }
            fn query_process_name(&self, pid: u32) -> Option<String> {
                self.inspected.fetch_add(1, Ordering::Relaxed);
                Some(format!("app{pid}.exe"))
            }
            fn is_process_alive(&self, _: u32) -> bool {
                self.inspected.fetch_add(1, Ordering::Relaxed);
                true
            }
        }

        /// PresentMon's answers. It has a process's frames from when it is asked to track it.
        struct Pm {
            desktop: Arc<Desktop>,
            read_until: std::collections::HashMap<u32, u64>,
        }
        impl Pm {
            fn frames(&self, pid: u32, from: u64) -> Vec<FrameSample> {
                let now = self.desktop.clock.now_unix_ms();
                let apps = self.desktop.apps.iter().filter(|a| a.0 == pid);
                apps.flat_map(|&(_, first, last, ms)| {
                    (first..=last.min(now))
                        .step_by(ms as usize)
                        .filter(move |t| *t > from)
                        .map(move |t| FrameSample {
                            t_ms: t as f64,
                            frametime_ms: ms as f32,
                        })
                })
                .collect()
            }
        }
        impl PresentMonBackend for Pm {
            fn connect(&mut self) -> Result<String, PresentMonError> {
                Ok("3.4.0".into())
            }
            fn disconnect(&mut self) {}
            fn start_tracking(&mut self, pid: u32) -> Result<(), PresentMonError> {
                self.read_until
                    .insert(pid, self.desktop.clock.now_unix_ms());
                Ok(())
            }
            fn stop_tracking(&mut self, pid: u32) -> Result<(), PresentMonError> {
                self.read_until.remove(&pid);
                Ok(())
            }
            fn poll_dynamic(
                &mut self,
                pid: u32,
            ) -> Result<Option<DynamicPollSample>, PresentMonError> {
                let now = self.desktop.clock.now_unix_ms();
                let last_second = self.frames(pid, now.saturating_sub(1_000));
                Ok(last_second.last().map(|_| DynamicPollSample {
                    swapchain_address: 1,
                    frames: FrameStats {
                        fps: last_second.len() as f32,
                        frametime_ms: 8.0,
                        one_pct_low_fps: None,
                    },
                    present_mode: PresentMode::Unknown,
                    graphics_api: GraphicsApi::Dxgi,
                }))
            }
            fn consume_frames(
                &mut self,
                pid: u32,
                _: Option<u64>,
            ) -> Result<Vec<FrameSample>, PresentMonError> {
                let frames = self.frames(pid, self.read_until[&pid]);
                self.read_until
                    .insert(pid, self.desktop.clock.now_unix_ms());
                Ok(frames)
            }
        }

        type Hub =
            TelemetryHub<MockGpuReader, MockCpuSensors, Arc<Desktop>, Pm, StubEnricher, MockClock>;

        fn setup(apps: Vec<(u32, u64, u64, u64)>) -> (Hub, Arc<Desktop>) {
            let clock = Arc::new(MockClock::new(10));
            let desktop = Arc::new(Desktop {
                focused: Mutex::new(0),
                inspected: Default::default(),
                apps,
                clock: Arc::clone(&clock),
            });
            let pm = Pm {
                desktop: Arc::clone(&desktop),
                read_until: Default::default(),
            };
            let hub = TelemetryHub::new(
                MockGpuReader::default(),
                MockCpuSensors::default(),
                GameWatcher::new(
                    Arc::clone(&desktop),
                    Arc::clone(&clock),
                    GameWatcherConfig::default(),
                ),
                PresentMonClient::new(pm, Arc::clone(&clock)),
                StubEnricher(None),
                clock,
                3_000,
            );
            (hub, desktop)
        }

        /// The app's loop until `until`: a snapshot every 500 ms and close looks in between.
        /// Returns when `pid` was tracked, and how many close looks there were.
        fn run(hub: &mut Hub, desktop: &Desktop, pid: u32, until: u64) -> (Option<u64>, u32) {
            let (mut next_snapshot, mut looks) = (0, 0);
            loop {
                let now = desktop.clock.now_unix_ms();
                if now >= until {
                    return (None, looks);
                }
                if now >= next_snapshot {
                    if hub.poll_snapshot().game.is_some_and(|g| g.pid == pid) {
                        return (Some(now), looks);
                    }
                    next_snapshot = now + 500;
                } else if hub.is_looking_for_game() {
                    looks += 1;
                    if hub.look_for_game() == GameSearch::Found {
                        next_snapshot = now;
                        continue;
                    }
                }
                desktop.clock.advance_ms(50);
            }
        }

        #[test]
        fn a_running_game_is_found_soon_and_its_graph_has_the_first_frames() {
            let (mut hub, desktop) = setup(vec![(7, 0, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            let (found, _) = run(&mut hub, &desktop, 7, 20_000);
            assert!(found.is_some_and(|at| at <= 10_400), "{found:?}");
            let first = hub.ring_buffer().iter().next().unwrap().t_ms;
            assert!(first < 10_010.0, "{first}");
            let sent: usize = hub
                .drain_frame_batches()
                .iter()
                .map(|b| b.samples.len())
                .sum();
            assert_eq!(sent, hub.ring_buffer().len());
        }

        #[test]
        fn a_close_look_never_inspects_the_app() {
            let (mut hub, desktop) = setup(vec![(7, 0, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            hub.poll_snapshot();
            let before = desktop.inspected.load(Ordering::Relaxed);
            while hub.look_for_game() != GameSearch::Found {
                assert!(hub.is_looking_for_game());
                desktop.clock.advance_ms(50);
            }
            assert_eq!(desktop.inspected.load(Ordering::Relaxed), before);
        }

        #[test]
        fn a_game_that_loads_for_long_is_found_soon_after_its_first_frame() {
            let (mut hub, desktop) = setup(vec![(7, 25_100, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            let (found, looks) = run(&mut hub, &desktop, 7, 40_000);
            assert!(found.is_some_and(|at| at <= 26_000), "{found:?}");
            assert!(looks < 75, "{looks} looks: none while nothing happens");
        }

        #[test]
        fn an_app_that_draws_little_costs_a_few_looks() {
            // Nothing to see, a short animation, and a cursor that blinks every two seconds.
            for app in [(7, 1, 1, 1), (7, 10_200, 10_450, 8), (7, 0, 99_000, 2_000)] {
                let (mut hub, desktop) = setup(vec![app]);
                *desktop.focused.lock().unwrap() = 7;
                let (found, looks) = run(&mut hub, &desktop, 8, 60_000);
                assert_eq!(found, None);
                assert!(looks < 75, "{looks}");
            }
        }

        #[test]
        fn another_game_takes_over_only_when_it_draws_for_longer() {
            let apps = vec![(7, 0, 99_000, 8), (8, 0, 99_000, 8), (9, 0, 20_400, 8)];
            let (mut hub, desktop) = setup(apps);
            *desktop.focused.lock().unwrap() = 7;
            run(&mut hub, &desktop, 7, 15_000);
            desktop.clock.set_unix_ms(20_000);
            *desktop.focused.lock().unwrap() = 8;
            let (found, _) = run(&mut hub, &desktop, 8, 30_000);
            assert!(
                found.is_some_and(|at| (20_500..=20_800).contains(&at)),
                "{found:?}"
            );
        }

        #[test]
        fn a_lost_focus_in_between_doesnt_end_the_search() {
            let (mut hub, desktop) = setup(vec![(7, 0, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            assert!(hub.poll_snapshot().game.is_none());
            *desktop.focused.lock().unwrap() = 0;
            desktop.clock.advance_ms(50);
            assert_eq!(hub.look_for_game(), GameSearch::Looking);
            hub.set_tuning_only(true);
            assert_eq!(hub.look_for_game(), GameSearch::Idle);
        }

        #[test]
        fn switching_back_to_a_confirmed_game_attaches_immediately() {
            let (mut hub, desktop) = setup(vec![(7, 0, 99_000, 8), (8, 0, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            assert!(run(&mut hub, &desktop, 7, 15_000).0.is_some());

            // First switch to game 8 still requires full confirmation.
            desktop.clock.set_unix_ms(20_000);
            *desktop.focused.lock().unwrap() = 8;
            assert!(run(&mut hub, &desktop, 8, 30_000).0.is_some());

            // Switching back to game 7 attaches on the very first snapshot with no dwell.
            desktop.clock.set_unix_ms(35_000);
            *desktop.focused.lock().unwrap() = 7;
            let snap = hub.poll_snapshot();
            assert_eq!(snap.game.map(|g| g.pid), Some(7));

            // And back to game 8 is immediate too.
            desktop.clock.set_unix_ms(36_000);
            *desktop.focused.lock().unwrap() = 8;
            let snap = hub.poll_snapshot();
            assert_eq!(snap.game.map(|g| g.pid), Some(8));
        }

        #[test]
        fn ignoring_or_tuning_only_forgets_remembered_games() {
            let (mut hub, desktop) = setup(vec![(7, 0, 99_000, 8), (8, 0, 99_000, 8)]);
            *desktop.focused.lock().unwrap() = 7;
            assert!(run(&mut hub, &desktop, 7, 15_000).0.is_some());

            // Ignoring game 7 drops it from remembered games.
            hub.set_ignored_exes(vec!["app7.exe".into()]);
            assert!(hub.poll_snapshot().game.is_none());

            // Re-enabling it requires normal confirmation again (not immediate).
            hub.set_ignored_exes(Vec::new());
            assert!(hub.poll_snapshot().game.is_none());
            assert!(run(&mut hub, &desktop, 7, 25_000).0.is_some());

            // Tuning only clears remembered games too.
            hub.set_tuning_only(true);
            hub.set_tuning_only(false);
            assert!(hub.poll_snapshot().game.is_none());
        }
    }

    /// A desktop on which PresentMon connects but has no frames for any app, as on Parsec's
    /// virtual display.
    mod without_frames {
        use super::*;
        use crate::virtual_frames::tests::{ScriptedClient, frames, running};
        use std::sync::Mutex;

        struct NoFrames;
        impl PresentMonBackend for NoFrames {
            fn connect(&mut self) -> Result<String, PresentMonError> {
                Ok("3.4.0".into())
            }
            fn disconnect(&mut self) {}
            fn start_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
                Ok(())
            }
            fn stop_tracking(&mut self, _pid: u32) -> Result<(), PresentMonError> {
                Ok(())
            }
            fn poll_dynamic(
                &mut self,
                _pid: u32,
            ) -> Result<Option<DynamicPollSample>, PresentMonError> {
                Ok(None)
            }
            fn consume_frames(
                &mut self,
                _pid: u32,
                _pref: Option<u64>,
            ) -> Result<Vec<FrameSample>, PresentMonError> {
                Ok(Vec::new())
            }
        }

        struct Desktop {
            focused: Mutex<(u32, &'static str)>,
            fills_virtual_display: Mutex<bool>,
        }
        impl ForegroundWindowProvider for Arc<Desktop> {
            fn query_foreground(&self) -> Option<ForegroundWindowInfo> {
                let (pid, exe) = *self.focused.lock().unwrap();
                Some(ForegroundWindowInfo {
                    pid,
                    exe_name: exe.into(),
                    class_name: "UnrealWindow".into(),
                    is_tool_window: false,
                    is_minimized: false,
                })
            }
            fn query_process_name(&self, _pid: u32) -> Option<String> {
                Some("Client-Win64-Shipping.exe".into())
            }
            fn is_process_alive(&self, _pid: u32) -> bool {
                true
            }
            fn fills_indirect_display(&self, _pid: u32) -> bool {
                *self.fills_virtual_display.lock().unwrap()
            }
        }

        type Hub = TelemetryHub<
            MockGpuReader,
            MockCpuSensors,
            Arc<Desktop>,
            NoFrames,
            StubEnricher,
            MockClock,
        >;

        fn setup(virtual_display: bool) -> (Hub, Arc<Desktop>, Arc<MockClock>) {
            let desktop = Arc::new(Desktop {
                focused: Mutex::new((19920, "Client-Win64-Shipping.exe")),
                fills_virtual_display: Mutex::new(virtual_display),
            });
            let clock = Arc::new(MockClock::new(100));
            let hub = TelemetryHub::new(
                MockGpuReader::default(),
                MockCpuSensors::default(),
                GameWatcher::new(
                    Arc::clone(&desktop),
                    Arc::clone(&clock),
                    GameWatcherConfig::default(),
                ),
                PresentMonClient::new(NoFrames, Arc::clone(&clock)),
                StubEnricher(None),
                Arc::clone(&clock),
                300,
            );
            (hub, desktop, clock)
        }

        /// The tracked PID after `polls` snapshots 500 ms apart.
        fn after(hub: &mut Hub, clock: &MockClock, polls: u32) -> Option<u32> {
            let mut pid = None;
            for _ in 0..polls {
                pid = hub.poll_snapshot().game.map(|g| g.pid);
                clock.advance_ms(500);
            }
            pid
        }

        #[test]
        fn busy_fullscreen_app_on_a_virtual_display_is_a_game_without_fps() {
            let (mut hub, _desktop, clock) = setup(true);
            assert_eq!(after(&mut hub, &clock, 6), None, "less than 3 s");
            let snap = hub.poll_snapshot();
            let game = snap.game.expect("detected after 3 s");
            assert_eq!(game.exe_name, "Client-Win64-Shipping.exe");
            assert!(game.virtual_display);
            assert!(snap.frames.is_none(), "FPS is never invented");
        }

        #[test]
        fn missing_frames_on_a_normal_display_are_never_a_game() {
            let (mut hub, _desktop, clock) = setup(false);
            assert_eq!(after(&mut hub, &clock, 40), None);
        }

        #[test]
        fn an_idle_or_unreadable_card_never_makes_a_game() {
            for usage in [Some(3.0), None] {
                let (mut hub, _desktop, clock) = setup(true);
                hub.gpu.stats.usage_pct = usage;
                assert_eq!(after(&mut hub, &clock, 40), None, "{usage:?}");
            }
        }

        #[test]
        fn the_three_seconds_start_again_when_the_card_goes_idle_or_focus_moves() {
            let (mut hub, desktop, clock) = setup(true);
            assert_eq!(after(&mut hub, &clock, 5), None);
            hub.gpu.stats.usage_pct = Some(2.0);
            assert_eq!(after(&mut hub, &clock, 1), None);
            hub.gpu.stats.usage_pct = Some(40.0);
            assert_eq!(after(&mut hub, &clock, 5), None);
            *desktop.focused.lock().unwrap() = (7, "explorer.exe");
            assert_eq!(after(&mut hub, &clock, 1), None);
            *desktop.focused.lock().unwrap() = (19920, "Client-Win64-Shipping.exe");
            assert_eq!(after(&mut hub, &clock, 6), None);
            assert_eq!(after(&mut hub, &clock, 1), Some(19920));
        }

        #[test]
        fn another_fullscreen_app_never_replaces_the_tracked_game() {
            let (mut hub, desktop, clock) = setup(true);
            assert_eq!(after(&mut hub, &clock, 7), Some(19920));
            *desktop.focused.lock().unwrap() = (7000, "PhotoViewer.exe");
            assert_eq!(after(&mut hub, &clock, 40), Some(19920));
        }

        #[test]
        fn a_game_set_by_hand_says_why_fps_is_missing() {
            let (mut hub, desktop, _clock) = setup(true);
            hub.set_override_pid(Some(16912));
            assert!(hub.poll_snapshot().frames_unavailable());
            // Minimised, it is still the same game on the same display.
            *desktop.fills_virtual_display.lock().unwrap() = false;
            assert!(hub.poll_snapshot().frames_unavailable());

            let (mut hub, _desktop, _clock) = setup(false);
            hub.set_override_pid(Some(16912));
            assert!(!hub.poll_snapshot().frames_unavailable());
        }

        /// A hub that tracks a game on a virtual display, with a scripted service.
        fn with_service() -> (Hub, ScriptedClient, Arc<Desktop>, Arc<MockClock>) {
            let (mut hub, desktop, clock) = setup(true);
            let client = ScriptedClient::default();
            client.0.lock().unwrap().frames = running(frames(0.0, 60, 16.0));
            hub.virtual_frames = Some(VirtualDisplayFrames::new(Box::new(client.clone())));
            hub.set_override_pid(Some(19920));
            (hub, client, desktop, clock)
        }

        #[test]
        fn the_service_supplies_the_frames_presentmon_lacks() {
            let (mut hub, client, _desktop, clock) = with_service();
            let snap = hub.poll_snapshot();
            assert_eq!(snap.frames.unwrap().fps, 62.5);
            let game = snap.game.unwrap();
            assert!(game.virtual_display);
            assert_eq!(game.graphics_api, GraphicsApi::Dxgi);
            assert_eq!(hub.drain_frame_batches()[0].samples.len(), 60);
            clock.advance_ms(100);
            assert_eq!(hub.poll_frames_only().unwrap().samples.len(), 60);
            assert_eq!(hub.ring_buffer().len(), 120);
            assert_eq!(snap.frames.unwrap().one_pct_low_fps, None, "60 frames");

            // Frames from the graph's faster path count for the 1 % low too.
            client.0.lock().unwrap().frames = running(frames(960.0, 60, 16.0));
            clock.advance_ms(100);
            hub.poll_frames_only();
            clock.advance_ms(100);
            client.0.lock().unwrap().frames = running(Vec::new());
            let stats = hub.poll_snapshot().frames.unwrap();
            assert_eq!(stats.one_pct_low_fps, Some(62.5));

            // The service loses its capture: FPS goes away, the game stays.
            client.0.lock().unwrap().frames = None;
            clock.advance_ms(3_000);
            let snap = hub.poll_snapshot();
            assert!(snap.game.is_some() && snap.frames_unavailable());
        }

        #[test]
        fn the_capture_ends_when_presentmon_has_frames_or_tracking_stops() {
            type Leave = fn(&mut Hub, &Desktop);
            let ways: [(&str, Leave); 4] = [
                ("moved to a real monitor", |h, d| {
                    *d.fills_virtual_display.lock().unwrap() = false;
                    h.update_virtual_display(Some(19920), true);
                }),
                ("game closed", |h, _| h.update_virtual_display(None, false)),
                ("Tuning only", |h, _| h.set_tuning_only(true)),
                ("PresentMon update", |h, _| h.set_presentmon_paused(true)),
            ];
            for (why, leave) in ways {
                let (mut hub, client, desktop, _clock) = with_service();
                hub.poll_snapshot();
                assert_eq!(client.0.lock().unwrap().stops, 0, "{why}");
                leave(&mut hub, &desktop);
                assert_eq!(client.0.lock().unwrap().stops, 1, "{why}");
                assert!(!hub.on_virtual_display() && hub.ring_buffer().is_empty());
            }
        }

        #[test]
        fn a_stray_presentmon_frame_or_a_minimised_game_keeps_the_capture() {
            let (mut hub, client, desktop, _clock) = with_service();
            hub.poll_snapshot();
            hub.update_virtual_display(Some(19920), true);
            assert!(hub.on_virtual_display());
            *desktop.fills_virtual_display.lock().unwrap() = false;
            hub.update_virtual_display(Some(19920), false);
            assert!(hub.on_virtual_display());
            assert_eq!(client.0.lock().unwrap().stops, 0);
        }

        #[test]
        fn a_game_on_a_normal_display_never_asks_the_service() {
            let (mut hub, _desktop, _clock) = setup(false);
            let client = ScriptedClient::default();
            hub.virtual_frames = Some(VirtualDisplayFrames::new(Box::new(client.clone())));
            hub.set_override_pid(Some(19920));
            hub.poll_snapshot();
            hub.poll_frames_only();
            assert!(client.0.lock().unwrap().reads.is_empty());
        }

        #[test]
        fn brief_presentmon_disconnect_keeps_live_tracked_game() {
            let (mut hub, _desktop, _clock) = setup(false);
            hub.active_game = Some(WatchedGame {
                pid: 19920,
                exe_name: "Game.exe".into(),
            });
            // Force PresentMon disconnected while the tracked game process is still alive.
            hub.set_presentmon_paused(true);
            let snap = hub.poll_snapshot();
            assert_eq!(
                snap.game.as_ref().map(|g| g.pid),
                Some(19920),
                "losing PresentMon while the game is still alive must not drop it"
            );
        }
    }
}
