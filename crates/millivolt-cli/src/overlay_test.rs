//! `millivolt-cli overlay-test` — hub + hotkey owner (`RegisterHotKey` only, H2) + live
//! PresentMode / `Composed: Flip` diagnostics for `millivolt-overlay.exe` (AGENTS.md §3.B, §8.A).

use std::io::BufWriter;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args, ValueEnum};
use millivolt_shared::{
    ActiveTuningState, BarStyle, ClientKind, CurveSpec, FrameBatch, FrameSample, GameWindowState,
    GpuSelector, GraphCadenceHz, HotkeySpec, MonitorSelection, OVERLAY_PROTOCOL_VERSION,
    OverlayAnchor, OverlayCommand, OverlayEvent, OverlayLayout, PresentModeMonitor, ServiceClient,
    ServiceRequest, ServiceResponse, TelemetrySnapshot, TelemetrySource, UndervoltIndicator,
    find_built_in_overlay_preset, next_built_in_overlay_preset, read_frame, write_frame,
};
use millivolt_telemetry::{LiveTelemetryConfig, LiveTelemetryHub};
use millivolt_win32::hotkey::{HotkeyBinding, HotkeyListener};
use millivolt_win32::job::{KillOnCloseJob, ctrl_c_requested, install_ctrl_c_handler};
use millivolt_win32::window::{foreground_placement, fullscreen_monitors_of_process};

use crate::PipeServiceClient;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const HOTKEY_ID_TOGGLE: i32 = 1;
const HOTKEY_ID_CYCLE: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliBarStyle {
    Pill,
    Flush,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum CliAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Args, Debug, Clone)]
pub struct OverlayTestArgs {
    /// Built-in overlay preset (`classic-compact` or `top-bar`).
    #[arg(long, default_value = "classic-compact")]
    pub preset: String,

    /// Frametime graph presentation cadence in Hz (`60`, `30`, `15`, or `4`).
    #[arg(long, default_value_t = 60)]
    pub graph_hz: u32,

    /// Apply `WDA_EXCLUDEFROMCAPTURE` so OBS / Discord screen capture excludes the overlay.
    #[arg(long)]
    pub exclude_capture: bool,

    /// Global hotkey to toggle overlay visibility via Win32 `RegisterHotKey` (or `none` to disable).
    #[arg(long, default_value = "Ctrl+Shift+O")]
    pub hotkey: String,

    /// Global hotkey to cycle between `Classic Compact` and `Top Bar` presets (or `none` to disable).
    #[arg(long, default_value = "Ctrl+Shift+P")]
    pub cycle_hotkey: String,

    /// Target display: `primary`, `dock` (secondary monitor work area), or monitor index (`0`, `1`, ...).
    #[arg(long, default_value = "primary")]
    pub monitor: String,

    /// Run with animated mock telemetry & synthetic stutter spikes (no GPU, PresentMon, or service needed).
    #[arg(long)]
    pub mock: bool,

    /// Start with the frametime graph hidden (drops HUD cadence to 2-4 Hz text-only mode).
    #[arg(long)]
    pub no_graph: bool,

    /// Horizontal bar style for `top-bar` (`pill` floating capsule or `flush` compact edge bar).
    #[arg(long, value_enum, default_value_t = CliBarStyle::Pill)]
    pub bar_style: CliBarStyle,

    /// Optional anchor override (`top-left`, `top-center`, `top-right`, `bottom-left`, `bottom-center`, `bottom-right`).
    #[arg(long, value_enum)]
    pub anchor: Option<CliAnchor>,

    /// Disable the periodic +/- 2 DIP OLED anti-burn-in pixel shift (on by default).
    #[arg(long)]
    pub no_oled_shift: bool,

    /// Optional PID override for PresentMon tracking (bypasses foreground-game watcher).
    #[arg(long)]
    pub pid: Option<u32>,

    /// NVIDIA GPU index for NVML / hw-service queries (default 0).
    #[arg(long, default_value_t = 0)]
    pub gpu: u32,

    /// Skip `hw-service` queries (forces PDH CPU fallback and hides active undervolt cap).
    #[arg(long)]
    pub no_service: bool,

    /// Optional explicit path to `millivolt-overlay.exe` (defaults to sibling of `millivolt-cli.exe`).
    #[arg(long)]
    pub overlay_exe: Option<PathBuf>,

    /// Optional finite run duration in seconds before sending clean `Shutdown` (omit to run until Ctrl+C).
    #[arg(long)]
    pub duration_secs: Option<u64>,

    /// Print per-second frame-pipeline timing diagnostics (batches/s, frames/s, max gap, poll_snapshot ms).
    #[arg(long)]
    pub diag: bool,
}

/// Parse `--monitor <primary|dock|0|1|...>` into a typed [`MonitorSelection`].
pub fn parse_monitor_arg(raw: &str) -> Result<MonitorSelection> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "primary" {
        return Ok(MonitorSelection::Primary);
    }
    if lower == "dock" {
        return Ok(MonitorSelection::Dock {
            monitor_index: None,
        });
    }
    if let Some(rest) = lower.strip_prefix("dock:") {
        let idx: u32 = rest
            .parse()
            .with_context(|| format!("invalid dock monitor index in '--monitor {raw}'"))?;
        return Ok(MonitorSelection::Dock {
            monitor_index: Some(idx),
        });
    }
    if let Ok(idx) = lower.parse::<u32>() {
        return Ok(MonitorSelection::Index { index: idx });
    }
    bail!(
        "invalid --monitor '{raw}' (expected 'primary', 'dock', 'dock:<index>', or a monitor index like '0' or '1')"
    )
}

/// Build an [`OverlayLayout`] from CLI flags and a base preset.
pub fn build_layout_from_args(
    base: OverlayLayout,
    args: &OverlayTestArgs,
) -> Result<OverlayLayout> {
    let graph_hz = GraphCadenceHz::from_u32(args.graph_hz).ok_or_else(|| {
        anyhow::anyhow!(
            "invalid --graph-hz {} (allowed: 60, 30, 15, 4)",
            args.graph_hz
        )
    })?;
    let monitor = parse_monitor_arg(&args.monitor)?;

    let mut layout = base;
    layout.graph_hz = graph_hz;
    layout.monitor = monitor;
    layout.exclude_capture = args.exclude_capture;
    layout.oled_pixel_shift = !args.no_oled_shift;
    layout.sections.frametime_graph.enabled = !args.no_graph;
    layout.bar_style = match args.bar_style {
        CliBarStyle::Pill => BarStyle::FloatingPill,
        CliBarStyle::Flush => BarStyle::CompactFlush,
    };
    if let Some(anchor) = args.anchor {
        layout.anchor = match anchor {
            CliAnchor::TopLeft => OverlayAnchor::TopLeft,
            CliAnchor::TopCenter => OverlayAnchor::TopCenter,
            CliAnchor::TopRight => OverlayAnchor::TopRight,
            CliAnchor::BottomLeft => OverlayAnchor::BottomLeft,
            CliAnchor::BottomCenter => OverlayAnchor::BottomCenter,
            CliAnchor::BottomRight => OverlayAnchor::BottomRight,
        };
    }
    layout.validate()?;
    Ok(layout)
}

fn resolve_overlay_exe(explicit: Option<&PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.clone());
        }
        bail!("--overlay-exe path does not exist: {}", path.display());
    }
    let current = std::env::current_exe().context("failed to determine millivolt-cli path")?;
    if let Some(dir) = current.parent() {
        let sibling = dir.join("millivolt-overlay.exe");
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    bail!(
        "millivolt-overlay.exe not found next to {}; build it with `cargo build --bin millivolt-overlay` or pass --overlay-exe",
        current.display()
    )
}

struct OverlayProcess {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    events_rx: Receiver<OverlayEvent>,
    _job: Option<KillOnCloseJob>,
}

impl OverlayProcess {
    fn spawn(exe: &PathBuf) -> Result<Self> {
        let job = KillOnCloseJob::new().ok();
        let mut child = Command::new(exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .with_context(|| format!("failed to spawn {}", exe.display()))?;

        if let Some(ref j) = job {
            let _ = j.assign_child(&child);
        }

        let stdin_raw = child
            .stdin
            .take()
            .context("overlay child stdin handle missing")?;
        let mut stdout_raw = child
            .stdout
            .take()
            .context("overlay child stdout handle missing")?;
        let mut stdin = BufWriter::new(stdin_raw);

        // Mandatory protocol handshake (§3.B).
        write_frame(
            &mut stdin,
            &OverlayCommand::Hello {
                protocol_version: OVERLAY_PROTOCOL_VERSION,
            },
        )
        .context("failed sending OverlayCommand::Hello")?;

        let ack: OverlayEvent =
            read_frame(&mut stdout_raw).context("failed reading OverlayEvent::HelloAck")?;
        match ack {
            OverlayEvent::HelloAck {
                protocol_version,
                overlay_version,
            } => {
                if protocol_version != OVERLAY_PROTOCOL_VERSION {
                    bail!(
                        "overlay protocol mismatch: hub v{OVERLAY_PROTOCOL_VERSION}, overlay v{protocol_version}"
                    );
                }
                println!(
                    "Overlay connected: millivolt-overlay v{overlay_version} (protocol v{protocol_version})"
                );
            }
            OverlayEvent::Error { code, message } => {
                bail!("overlay rejected handshake ({code:?}): {message}");
            }
            other => bail!("unexpected overlay handshake reply: {other:?}"),
        }

        let (tx, rx) = mpsc::channel::<OverlayEvent>();
        thread::Builder::new()
            .name("millivolt-overlay-stdout".into())
            .spawn(move || {
                while let Ok(ev) = read_frame::<_, OverlayEvent>(&mut stdout_raw) {
                    let done = matches!(ev, OverlayEvent::Exited { .. });
                    if tx.send(ev).is_err() || done {
                        break;
                    }
                }
            })
            .context("failed spawning overlay event reader thread")?;

        Ok(Self {
            child,
            stdin,
            events_rx: rx,
            _job: job,
        })
    }

    fn send(&mut self, cmd: &OverlayCommand) -> Result<()> {
        write_frame(&mut self.stdin, cmd).context("failed writing frame to overlay stdin")
    }

    /// Forward a `FrameBatch` in chunks of at most 256 samples so large backlogs never exceed
    /// the 64 KiB pipe frame limit.
    fn send_frame_batch(&mut self, batch: FrameBatch) -> Result<()> {
        const MAX_SAMPLES_PER_IPC_FRAME: usize = 256;
        if batch.samples.len() <= MAX_SAMPLES_PER_IPC_FRAME {
            return self.send(&OverlayCommand::FrameBatch { batch });
        }
        for chunk in batch.samples.chunks(MAX_SAMPLES_PER_IPC_FRAME) {
            self.send(&OverlayCommand::FrameBatch {
                batch: FrameBatch {
                    pid: batch.pid,
                    samples: chunk.to_vec(),
                },
            })?;
        }
        Ok(())
    }

    fn try_recv_event(&self) -> Option<OverlayEvent> {
        self.events_rx.try_recv().ok()
    }

    fn shutdown(mut self) -> Option<u64> {
        let _ = self.send(&OverlayCommand::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut presented = None;
        while Instant::now() < deadline {
            match self.events_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(OverlayEvent::Exited { frames_presented }) => {
                    presented = Some(frames_presented);
                    break;
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        let _ = self.child.wait();
        presented
    }
}

/// Animated synthetic telemetry source for `--mock` mode (no GPU/PresentMon/service required).
struct AnimatedMockSource {
    base: millivolt_shared::MockTelemetry,
    started: Instant,
    frame_idx: u64,
    t_ms: f64,
}

impl AnimatedMockSource {
    fn new() -> Self {
        Self {
            base: millivolt_shared::MockTelemetry::default(),
            started: Instant::now(),
            frame_idx: 0,
            t_ms: 0.0,
        }
    }

    fn poll_snapshot(&mut self) -> TelemetrySnapshot {
        let secs = self.started.elapsed().as_secs_f32();
        let wave = (secs * 0.7).sin();
        self.base.snapshot.timestamp_ms = self.started.elapsed().as_millis() as u64;
        self.base.snapshot.gpu.temp_c = Some(58.0 + wave * 3.0);
        self.base.snapshot.gpu.usage_pct = Some(94.0 + wave * 4.0);
        self.base.snapshot.gpu.clock_mhz = Some((2745.0 + wave * 30.0) as u32);
        self.base.snapshot.gpu.power_w = Some(218.0 + wave * 12.0);
        self.base.snapshot.cpu.temp_c = Some(60.0 + (secs * 0.5).cos() * 2.5);
        self.base.snapshot.cpu.usage_pct = Some(34.0 + wave * 6.0);
        self.base.snapshot.cpu.package_w = Some(68.0 + wave * 5.0);
        let fps = 180.0 + wave * 8.0;
        self.base.snapshot.frames = Some(millivolt_shared::FrameStats {
            fps,
            frametime_ms: 1000.0 / fps,
            one_pct_low_fps: Some(fps * 0.80),
        });
        self.base.poll_snapshot()
    }

    fn next_frame_batch(&mut self) -> FrameBatch {
        let target_t = self.started.elapsed().as_secs_f64() * 1_000.0;
        let mut samples = Vec::new();
        while self.t_ms < target_t && samples.len() < 32 {
            let phase = (self.frame_idx as f32) * 0.17;
            let ft = if self.frame_idx > 0 && self.frame_idx.is_multiple_of(180) {
                22.4 // ~1 Hz visible single-frame stutter spike at 180 FPS
            } else {
                5.55 + phase.sin() * 0.55
            };
            self.t_ms += f64::from(ft);
            samples.push(FrameSample {
                t_ms: self.t_ms,
                frametime_ms: ft,
            });
            self.frame_idx = self.frame_idx.saturating_add(1);
        }
        FrameBatch { pid: 4242, samples }
    }
}

struct ServiceUndervoltSnapshot {
    active_profile: Option<millivolt_shared::ProfileId>,
    indicator: Option<UndervoltIndicator>,
    safety: millivolt_shared::SafetyState,
}

/// Query active undervolt & safety state over an existing persistent `PipeServiceClient`.
fn query_service_undervolt_state(
    client: &mut PipeServiceClient,
    gpu_index: u32,
) -> Option<ServiceUndervoltSnapshot> {
    let state = match client.send(ServiceRequest::GetState).ok()? {
        ServiceResponse::State { state } => *state,
        _ => return None,
    };

    let (active_profile, mut indicator) = match &state.active_tuning {
        ActiveTuningState::Stock => (None, Some(UndervoltIndicator::Stock)),
        ActiveTuningState::SessionActive { profile_id }
        | ActiveTuningState::DailyActive { profile_id } => {
            let ind = if let Some(ref daily) = state.daily_profile
                && &daily.id == profile_id
            {
                indicator_from_curve(&daily.curve)
            } else {
                UndervoltIndicator::Profile {
                    profile_id: profile_id.clone(),
                }
            };
            (Some(profile_id.clone()), Some(ind))
        }
        ActiveTuningState::ApplyMismatch { profile_id, .. } => (
            Some(profile_id.clone()),
            Some(UndervoltIndicator::Profile {
                profile_id: profile_id.clone(),
            }),
        ),
    };

    // If a non-stock profile is active and we don't yet have a concrete cap voltage, query status.
    if matches!(indicator, Some(UndervoltIndicator::Profile { .. }))
        && let Ok(ServiceResponse::TunerStatus { status }) =
            client.send(ServiceRequest::GetTunerStatus {
                gpu: GpuSelector::Index(gpu_index),
            })
        && let Some((mv, _)) = status.tuning.operating_point()
    {
        indicator = Some(UndervoltIndicator::CappedMv { mv });
    }

    Some(ServiceUndervoltSnapshot {
        active_profile,
        indicator,
        safety: state.safety,
    })
}

fn indicator_from_curve(curve: &CurveSpec) -> UndervoltIndicator {
    match curve {
        CurveSpec::Stock => UndervoltIndicator::Stock,
        CurveSpec::Preset { preset_id } => UndervoltIndicator::CappedMv {
            mv: preset_id.definition().max_mv,
        },
        CurveSpec::Custom { max_mv, .. } => UndervoltIndicator::CappedMv { mv: *max_mv },
    }
}

pub fn run_overlay_test(args: &OverlayTestArgs, pipe_name: &str) -> Result<()> {
    let base_preset = find_built_in_overlay_preset(&args.preset).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown --preset '{}' (expected 'classic-compact' or 'top-bar')",
            args.preset
        )
    })?;
    let mut layout = build_layout_from_args(base_preset, args)?;

    let toggle_spec = HotkeySpec::parse_optional(&args.hotkey)
        .map_err(|e| anyhow::anyhow!("invalid --hotkey '{}': {e}", args.hotkey))?;
    let cycle_spec = HotkeySpec::parse_optional(&args.cycle_hotkey)
        .map_err(|e| anyhow::anyhow!("invalid --cycle-hotkey '{}': {e}", args.cycle_hotkey))?;

    let mut bindings = Vec::new();
    if let Some(ref spec) = toggle_spec {
        bindings.push(HotkeyBinding {
            id: HOTKEY_ID_TOGGLE,
            spec: spec.clone(),
        });
    }
    if let Some(ref spec) = cycle_spec
        && toggle_spec.as_ref() != Some(spec)
    {
        bindings.push(HotkeyBinding {
            id: HOTKEY_ID_CYCLE,
            spec: spec.clone(),
        });
    }

    let hotkeys = if bindings.is_empty() {
        None
    } else {
        match HotkeyListener::start(bindings) {
            Ok(listener) => Some(listener),
            Err(e) => {
                eprintln!(
                    "Warning: could not register global hotkey(s) ({e}); continuing without hotkeys."
                );
                None
            }
        }
    };

    let _ = install_ctrl_c_handler();
    let overlay_exe = resolve_overlay_exe(args.overlay_exe.as_ref())?;
    let mut overlay = OverlayProcess::spawn(&overlay_exe)?;

    overlay.send(&OverlayCommand::Layout {
        layout: Box::new(layout.clone()),
    })?;
    let mut visible = true;
    overlay.send(&OverlayCommand::Visibility { visible })?;

    println!(
        "Preset: {} ({:?}) | Graph: {} (enabled={}) | Monitor: {:?} | Exclude capture: {} | Mode: {}",
        layout.name,
        layout.orientation,
        layout.graph_hz,
        layout.sections.frametime_graph.enabled,
        layout.monitor,
        layout.exclude_capture,
        if args.mock { "MOCK" } else { "LIVE" }
    );
    if let Some(ref hk) = toggle_spec {
        println!("Hotkey [toggle overlay]: {hk} (Win32 RegisterHotKey)");
    }
    if let Some(ref hk) = cycle_spec {
        println!("Hotkey [cycle preset]  : {hk} (Win32 RegisterHotKey)");
    }
    println!("Press Ctrl+C in this console to stop cleanly.");

    let mut live_hub = (!args.mock).then(|| {
        LiveTelemetryHub::new_live(LiveTelemetryConfig {
            gpu_index: args.gpu,
            pipe_name: pipe_name.to_string(),
            client_kind: ClientKind::Cli,
            use_service_cpu_sensors: !args.no_service,
            override_pid: args.pid,
            ..Default::default()
        })
    });
    let mut mock_src = args.mock.then(AnimatedMockSource::new);
    let mut pm_monitor = PresentModeMonitor::default();

    // Poll `hw-service` on a background thread (~1 Hz) over a single persistent verified pipe
    // so SCM/pipe latency never stalls the 60 Hz frame loop and never spams hw-service logs.
    let service_stop = Arc::new(AtomicBool::new(false));
    let shared_service_state: Arc<Mutex<Option<ServiceUndervoltSnapshot>>> =
        Arc::new(Mutex::new(None));
    let service_poller = if !args.mock && !args.no_service {
        let stop = Arc::clone(&service_stop);
        let shared = Arc::clone(&shared_service_state);
        let pipe = pipe_name.to_string();
        let gpu = args.gpu;
        thread::Builder::new()
            .name("millivolt-cli-svc-poll".into())
            .spawn(move || {
                let mut client: Option<PipeServiceClient> = None;
                let mut reconnect_cooldown_ticks = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    if client.is_none() {
                        if reconnect_cooldown_ticks == 0 {
                            client = PipeServiceClient::connect(&pipe).ok();
                            if client.is_none() {
                                reconnect_cooldown_ticks = 5;
                            }
                        } else {
                            reconnect_cooldown_ticks -= 1;
                        }
                    }
                    if let Some(ref mut conn) = client {
                        if let Some(state) = query_service_undervolt_state(conn, gpu) {
                            if let Ok(mut guard) = shared.lock() {
                                *guard = Some(state);
                            }
                        } else {
                            client = None;
                            reconnect_cooldown_ticks = 5;
                        }
                    }
                    for _ in 0..10 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok()
    } else {
        None
    };

    let started = Instant::now();
    let mut next_snapshot = Instant::now();
    let mut next_frame = Instant::now();
    let mut next_status_print = Instant::now();
    let mut diag = args.diag.then(DiagTracker::new);
    let mut overlay_alive = true;

    while !ctrl_c_requested() && overlay_alive {
        if let Some(secs) = args.duration_secs
            && started.elapsed() >= Duration::from_secs(secs)
        {
            break;
        }

        // 1. Process global hotkeys (owned by hub, H2).
        if let Some(ref hk) = hotkeys {
            while let Some(id) = hk.try_recv() {
                match id {
                    HOTKEY_ID_TOGGLE => {
                        visible = !visible;
                        overlay.send(&OverlayCommand::Visibility { visible })?;
                        println!(
                            "[Hotkey] Overlay visibility -> {}",
                            if visible {
                                "VISIBLE"
                            } else {
                                "HIDDEN (0 presents)"
                            }
                        );
                    }
                    HOTKEY_ID_CYCLE => {
                        let next_base = next_built_in_overlay_preset(&layout.preset_id);
                        layout = build_layout_from_args(next_base, args)?;
                        overlay.send(&OverlayCommand::Layout {
                            layout: Box::new(layout.clone()),
                        })?;
                        println!(
                            "[Hotkey] Switched preset -> {} ({:?})",
                            layout.name, layout.orientation
                        );
                    }
                    _ => {}
                }
            }
        }

        // 2. Drain events from overlay stdout.
        while let Some(ev) = overlay.try_recv_event() {
            match ev {
                OverlayEvent::Ready {
                    width,
                    height,
                    dpi,
                    monitor_index,
                } => {
                    println!(
                        "[Overlay] Ready: {width}x{height} px @ {dpi} DPI (monitor #{monitor_index})"
                    );
                }
                OverlayEvent::GeometryChanged {
                    width,
                    height,
                    dpi,
                    monitor_index,
                } => {
                    println!(
                        "[Overlay] Geometry changed: {width}x{height} px @ {dpi} DPI (monitor #{monitor_index})"
                    );
                }
                OverlayEvent::Error { code, message } => {
                    eprintln!("[Overlay ERROR {code:?}] {message}");
                }
                OverlayEvent::Exited { frames_presented } => {
                    println!("[Overlay] Exited unexpectedly after {frames_presented} frames");
                    overlay_alive = false;
                }
                OverlayEvent::HelloAck { .. } => {}
            }
        }
        if !overlay_alive {
            break;
        }

        let now = Instant::now();

        // 3. Apply latest background hw-service undervolt/safety state (non-blocking).
        if let Some(ref mut hub) = live_hub
            && let Ok(mut guard) = shared_service_state.lock()
            && let Some(svc) = guard.take()
        {
            hub.set_service_state(svc.active_profile, svc.indicator, svc.safety);
        }

        // 4. Slow telemetry snapshot (2-4 Hz).
        if now >= next_snapshot {
            let snap_start = Instant::now();
            let snap = if let Some(ref mut hub) = live_hub {
                let s = hub.poll_snapshot();
                for batch in hub.drain_frame_batches() {
                    if let Some(ref mut d) = diag {
                        d.record_batch(&batch, true);
                    }
                    if visible && layout.sections.frametime_graph.enabled {
                        overlay.send_frame_batch(batch)?;
                    }
                }
                s
            } else if let Some(ref mut m) = mock_src {
                m.poll_snapshot()
            } else {
                unreachable!("either live_hub or mock_src is active");
            };
            if let Some(ref mut d) = diag {
                d.record_snapshot_duration(snap_start.elapsed());
            }

            let game_window = match snap.game.as_ref() {
                None => GameWindowState::Unknown,
                Some(_) if mock_src.is_some() => GameWindowState::FullscreenInFront,
                Some(game) => GameWindowState::classify(
                    game.pid,
                    foreground_placement().map(|f| (f.pid, f.monitor)),
                    &fullscreen_monitors_of_process(game.pid),
                ),
            };
            let mode_changed = pm_monitor.observe(&snap, visible, game_window, &layout);
            if overlay
                .send(&OverlayCommand::Snapshot {
                    snapshot: Box::new(snap.clone()),
                })
                .is_err()
            {
                break;
            }

            if mode_changed || now >= next_status_print {
                print_live_present_mode_line(&snap, pm_monitor.current(), visible, mode_changed);
                next_status_print = now + Duration::from_secs(2);
            }

            let snap_period =
                Duration::from_millis((1_000 / u64::from(layout.text_hz.clamp(2, 4))).max(250));
            next_snapshot = now + snap_period;
        }

        // 5. Fast frametime batch streaming (up to graph_hz) while visible & graph enabled.
        if visible && layout.sections.frametime_graph.enabled && now >= next_frame {
            let batch_opt = if let Some(ref mut hub) = live_hub {
                hub.poll_frames_only()
            } else {
                mock_src.as_mut().map(|m| m.next_frame_batch())
            };
            if let Some(batch) = batch_opt
                && !batch.samples.is_empty()
            {
                if let Some(ref mut d) = diag {
                    d.record_batch(&batch, false);
                }
                if overlay.send_frame_batch(batch).is_err() {
                    break;
                }
            }
            let frame_period =
                Duration::from_millis((1_000 / u64::from(layout.graph_hz.as_hz())).max(16));
            next_frame = now + frame_period;
        }

        if let Some(ref mut d) = diag {
            d.maybe_print(now);
        }

        // Sleep briefly until the next due event without busy-waiting.
        let mut wake_at = next_snapshot;
        if visible && layout.sections.frametime_graph.enabled && next_frame < wake_at {
            wake_at = next_frame;
        }
        let sleep_dur = wake_at
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(10));
        thread::sleep(sleep_dur.max(Duration::from_millis(2)));
    }

    service_stop.store(true, Ordering::Relaxed);
    if let Some(handle) = service_poller {
        let _ = handle.join();
    }
    let frames = overlay.shutdown();
    println!(
        "Overlay test stopped cleanly (frames presented: {}).",
        frames
            .map(|n| n.to_string())
            .unwrap_or_else(|| "unknown".into())
    );
    Ok(())
}

struct DiagTracker {
    next_print: Instant,
    snap_batches: u32,
    fast_batches: u32,
    frames: usize,
    max_gap_ms: u128,
    max_snap_ms: u128,
    last_batch_at: Option<Instant>,
    first_t_ms: Option<f64>,
    last_t_ms: Option<f64>,
}

impl DiagTracker {
    fn new() -> Self {
        Self {
            next_print: Instant::now() + Duration::from_secs(1),
            snap_batches: 0,
            fast_batches: 0,
            frames: 0,
            max_gap_ms: 0,
            max_snap_ms: 0,
            last_batch_at: None,
            first_t_ms: None,
            last_t_ms: None,
        }
    }

    fn record_batch(&mut self, batch: &FrameBatch, from_snapshot: bool) {
        if batch.samples.is_empty() {
            return;
        }
        let now = Instant::now();
        if let Some(prev) = self.last_batch_at {
            self.max_gap_ms = self.max_gap_ms.max(now.duration_since(prev).as_millis());
        }
        self.last_batch_at = Some(now);
        if from_snapshot {
            self.snap_batches += 1;
        } else {
            self.fast_batches += 1;
        }
        self.frames += batch.samples.len();
        if self.first_t_ms.is_none() {
            self.first_t_ms = batch.samples.first().map(|s| s.t_ms);
        }
        self.last_t_ms = batch.samples.last().map(|s| s.t_ms);
    }

    fn record_snapshot_duration(&mut self, dur: Duration) {
        self.max_snap_ms = self.max_snap_ms.max(dur.as_millis());
    }

    fn maybe_print(&mut self, now: Instant) {
        if now < self.next_print {
            return;
        }
        let silence_ms = self
            .last_batch_at
            .map(|t| t.elapsed().as_millis())
            .unwrap_or(0);
        let t_span = match (self.first_t_ms, self.last_t_ms) {
            (Some(a), Some(b)) => format!("{:.0}ms", b - a),
            _ => "n/a".into(),
        };
        println!(
            "[Diag] batches/s={}(snap={},fast={}) frames/s={} max_gap={}ms cur_silence={}ms t_span={} max_snap={}ms",
            self.snap_batches + self.fast_batches,
            self.snap_batches,
            self.fast_batches,
            self.frames,
            self.max_gap_ms,
            silence_ms,
            t_span,
            self.max_snap_ms
        );
        self.snap_batches = 0;
        self.fast_batches = 0;
        self.frames = 0;
        self.max_gap_ms = 0;
        self.max_snap_ms = 0;
        self.first_t_ms = None;
        self.last_t_ms = None;
        self.next_print = now + Duration::from_secs(1);
    }
}

fn print_live_present_mode_line(
    snap: &TelemetrySnapshot,
    pm: &millivolt_shared::OverlayPresentModeStatus,
    visible: bool,
    highlight_change: bool,
) {
    let prefix = if highlight_change {
        "[PresentMode*]"
    } else {
        "[PresentMode ]"
    };
    let vis = if visible { "ON " } else { "OFF" };
    let game = match &snap.game {
        Some(g) => format!("{} (PID {}, {})", g.exe_name, g.pid, g.graphics_api),
        None => "no foreground game".into(),
    };
    let fps = snap
        .frames
        .map(|f| format!("{:.1} FPS / {:.2} ms", f.fps, f.frametime_ms))
        .unwrap_or_else(|| "n/a".into());
    let mpo_tag = if snap.game.is_none() {
        "IDLE"
    } else if pm.mpo_active {
        "MPO OK"
    } else if pm.fallback_detected {
        "FALLBACK!"
    } else if pm.game_window == GameWindowState::Windowed {
        "WINDOWED (DWM-composed)"
    } else if pm.game_window == GameWindowState::Background {
        "NOT IN FRONT"
    } else {
        "CHECKING"
    };
    let uv = snap
        .undervolt_indicator
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "n/a".into());

    println!(
        "{prefix} HUD={vis} | {game} | Mode: {} [{mpo_tag}] | {fps} | UV: {uv}",
        pm.present_mode
    );
    if let Some(ref warn_msg) = pm.warning {
        println!("  WARNING: {warn_msg}");
        for suggestion in &pm.suggestions {
            println!("    -> Suggestion: {suggestion}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser, Debug)]
    struct TestCli {
        #[command(flatten)]
        args: OverlayTestArgs,
    }

    #[test]
    fn parses_all_required_overlay_test_flags() {
        let parsed = TestCli::try_parse_from([
            "overlay-test",
            "--preset",
            "top-bar",
            "--graph-hz",
            "30",
            "--exclude-capture",
            "--hotkey",
            "Alt+F10",
            "--monitor",
            "dock",
            "--mock",
        ])
        .unwrap();

        let base = find_built_in_overlay_preset(&parsed.args.preset).unwrap();
        let layout = build_layout_from_args(base, &parsed.args).unwrap();
        assert_eq!(layout.preset_id, "top-bar");
        assert_eq!(layout.graph_hz, GraphCadenceHz::Hz30);
        assert!(layout.exclude_capture);
        assert_eq!(
            layout.monitor,
            MonitorSelection::Dock {
                monitor_index: None
            }
        );
        assert!(parsed.args.mock);
        assert_eq!(
            HotkeySpec::parse(&parsed.args.hotkey).unwrap().display,
            "Alt+F10"
        );
    }

    #[test]
    fn monitor_arg_parser_handles_primary_dock_and_indices() {
        assert_eq!(
            parse_monitor_arg("primary").unwrap(),
            MonitorSelection::Primary
        );
        assert_eq!(
            parse_monitor_arg("dock").unwrap(),
            MonitorSelection::Dock {
                monitor_index: None
            }
        );
        assert_eq!(
            parse_monitor_arg("dock:1").unwrap(),
            MonitorSelection::Dock {
                monitor_index: Some(1)
            }
        );
        assert_eq!(
            parse_monitor_arg("2").unwrap(),
            MonitorSelection::Index { index: 2 }
        );
        assert!(parse_monitor_arg("bogus").is_err());
    }

    #[test]
    fn rejects_invalid_graph_hz() {
        let parsed = TestCli::try_parse_from(["overlay-test", "--graph-hz", "45"]).unwrap();
        let base = OverlayLayout::classic_compact();
        assert!(build_layout_from_args(base, &parsed.args).is_err());
    }
}
