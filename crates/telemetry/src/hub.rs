//! Unified telemetry hub aggregating NVML GPU stats, two-tier CPU/RAM sensors, foreground-game
//! tracking, PresentMon frame telemetry, and the per-frame ring buffer (AGENTS.md §3.B).

use std::path::PathBuf;
use std::sync::Arc;

use millivolt_shared::{
    ClientKind, Clock, CpuSensorProvider, FrameBatch, GameInfo, GraphicsApi, PIPE_NAME,
    PresentMonStatus, ProfileId, SafetyState, SystemClock, TelemetrySnapshot, TelemetrySource,
};
use millivolt_win32::window::detect_graphics_api_from_modules;

use crate::cpu::{PdhCpuSensorProvider, PipeServiceCpuClient, TieredCpuSensorProvider};
use crate::game_watcher::{
    ForegroundWindowProvider, GameWatcher, GameWatcherConfig, Win32ForegroundProvider,
};
use crate::nvml::{GpuTelemetryReader, NvmlGpuReader};
use crate::presentmon::ffi::NativePresentMonBackend;
use crate::presentmon::{PresentMonBackend, PresentMonClient};
use crate::ring_buffer::{DEFAULT_RING_CAPACITY, FrameRingBuffer};

/// Optional read-only module-based Graphics API enrichment (H1-compliant).
pub trait GraphicsApiEnricher: Send + Sync {
    fn detect_api(&self, pid: u32) -> Option<GraphicsApi>;
}

/// Real Win32 `CreateToolhelp32Snapshot(TH32CS_SNAPMODULE)` read-only API enricher.
#[derive(Clone, Copy, Debug, Default)]
pub struct Win32GraphicsApiEnricher;

impl GraphicsApiEnricher for Win32GraphicsApiEnricher {
    fn detect_api(&self, pid: u32) -> Option<GraphicsApi> {
        detect_graphics_api_from_modules(pid)
    }
}

/// Configuration for building a live [`TelemetryHub`].
#[derive(Clone, Debug)]
pub struct LiveTelemetryConfig {
    pub gpu_index: u32,
    pub pipe_name: String,
    pub client_kind: ClientKind,
    pub use_service_cpu_sensors: bool,
    pub override_pid: Option<u32>,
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
            override_pid: None,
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
    pending_batches: Vec<FrameBatch>,
    last_pid: Option<u32>,
    cached_enriched_api: Option<(u32, Option<GraphicsApi>)>,
    active_profile: Option<ProfileId>,
    safety: SafetyState,
}

impl LiveTelemetryHub {
    /// Construct a production Windows telemetry hub (NVML + Tiered PawnIO/PDH + PresentMon + Watcher).
    pub fn new_live(config: LiveTelemetryConfig) -> Self {
        let clock = Arc::new(SystemClock);
        let gpu = NvmlGpuReader::open(config.gpu_index);
        let pdh = PdhCpuSensorProvider::new();
        let svc_client = config.use_service_cpu_sensors.then(|| {
            PipeServiceCpuClient::new(config.pipe_name, config.client_kind, Arc::clone(&clock))
        });
        let cpu = TieredCpuSensorProvider::new(pdh, svc_client);

        let mut watcher = GameWatcher::new(
            Win32ForegroundProvider,
            Arc::clone(&clock),
            GameWatcherConfig::default(),
        );
        if let Some(pid) = config.override_pid {
            watcher.set_override_pid(Some(pid));
        }

        let pm_backend = NativePresentMonBackend::new(config.presentmon_dll_override);
        let presentmon = PresentMonClient::new(pm_backend, Arc::clone(&clock));

        TelemetryHub::new(
            gpu,
            cpu,
            watcher,
            presentmon,
            Win32GraphicsApiEnricher,
            clock,
            config.ring_capacity,
        )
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
            pending_batches: Vec::new(),
            last_pid: None,
            cached_enriched_api: None,
            active_profile: None,
            safety: SafetyState::Normal,
        }
    }

    pub fn set_override_pid(&mut self, pid: Option<u32>) {
        self.watcher.set_override_pid(pid);
    }

    pub fn set_service_state(&mut self, active_profile: Option<ProfileId>, safety: SafetyState) {
        self.active_profile = active_profile;
        self.safety = safety;
    }

    pub fn ring_buffer(&self) -> &FrameRingBuffer {
        &self.ring_buffer
    }

    pub fn gpu_reader(&self) -> &G {
        &self.gpu
    }

    fn resolve_graphics_api(&mut self, pid: u32, pm_api: GraphicsApi) -> GraphicsApi {
        // PresentMon ETW distinguishes DXGI vs D3D9. When it reports DXGI or Unknown, enrich via
        // read-only module enumeration (cached per PID so we don't rescan every tick).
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
        let timestamp_ms = self.clock.now_unix_ms();
        let gpu = self.gpu.read_gpu();
        let cpu = self.cpu.read_cpu_stats();
        let mem = self.cpu.read_mem_stats();

        let watched = self.watcher.poll();
        let target_pid = watched.as_ref().map(|w| w.pid);

        if target_pid != self.last_pid {
            self.ring_buffer.clear();
            self.cached_enriched_api = None;
            self.last_pid = target_pid;
        }

        let pm_out = self.presentmon.poll(target_pid);
        if let Some(batch) = pm_out.batch {
            self.ring_buffer.push_slice(&batch.samples);
            self.pending_batches.push(batch);
        }

        let game = watched.map(|w| {
            let graphics_api = self.resolve_graphics_api(w.pid, pm_out.graphics_api);
            GameInfo {
                pid: w.pid,
                exe_name: w.exe_name,
                graphics_api,
                present_mode: pm_out.present_mode,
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
            safety: self.safety.clone(),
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

    struct StubPm;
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
        let pm = PresentMonClient::new(StubPm, Arc::clone(&clock));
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
        assert_eq!(hub.ring_buffer().len(), 2);
        assert_eq!(hub.ring_buffer().min_max_frametime_ms(), Some((6.9, 18.2)));

        let batches = hub.drain_frame_batches();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].samples.len(), 2);
        assert!(hub.drain_frame_batches().is_empty());
    }
}
