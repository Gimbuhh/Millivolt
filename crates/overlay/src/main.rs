#![windows_subsystem = "windows"]

//! `millivolt-overlay.exe` — injection-free native Win32 DirectComposition HUD renderer
//!.
//!
//! Runs unprivileged in the user session. Communicates exclusively via inherited anonymous
//! `stdin`/`stdout` pipes; registers no global hotkeys; never talks to `hw-service`, the
//! network, or PresentMon directly.

use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use millivolt_overlay::geometry::{
    WindowPlacement, compute_window_placement, is_attached_bar, oled_pixel_shift_offset,
};
use millivolt_overlay::graph::GraphCursor;
use millivolt_overlay::pipe::{
    HandshakeError, InboundPipeMessage, StdinCommandReader, WakeEvent, emit_stdout_event,
    perform_handshake,
};
use millivolt_overlay::renderer::{DCompRenderer, HudFrame, RenderError};
use millivolt_overlay::scene::Fonts;
use millivolt_overlay::scheduler::{RenderScheduler, ScheduleDecision};
use millivolt_overlay::stacking::Stacking;
use millivolt_overlay::window::{OverlayWindow, WindowEvent, drain_window_events};
use millivolt_shared::{
    FrameRingBuffer, MonitorSelection, OverlayCommand, OverlayErrorCode, OverlayEvent,
    OverlayLayout, SystemClock, TelemetrySnapshot,
};
use millivolt_win32::monitor::{
    MonitorDescriptor, ScreenRect, enumerate_monitors, resolve_monitor,
};
use millivolt_win32::window::WindowedArea;
use tracing::{error, info, warn};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::WindowsAndMessaging::{
    MWMO_ALERTABLE, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
};

struct ComGuard;

impl ComGuard {
    fn init() -> Self {
        // SAFETY: Standard STA COM initialization for DirectComposition/Direct2D/DirectWrite.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        Self
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: Balances `CoInitializeEx` on this thread.
        unsafe {
            CoUninitialize();
        }
    }
}

fn init_logging() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let log_dir = base.join("Millivolt").join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("millivolt-overlay.log")
        // Two weeks of daily files; older ones are deleted at start and at each rollover.
        .max_log_files(14)
        .build(&log_dir)
        .ok()?;
    let (non_blocking, guard) = tracing_appender::non_blocking(appender);
    let _ = tracing_subscriber::fmt()
        .with_writer(move || millivolt_shared::log_privacy::LogWriter(non_blocking.clone()))
        .with_ansi(false)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();
    Some(guard)
}

/// Whether the overlay goes into the window of a game that runs in one. **Main display** follows
/// the game's window to any display. A display chosen by its number, or beside the game, stays the
/// overlay's place unless the game is there.
fn goes_into(layout: &OverlayLayout, window: &WindowedArea) -> bool {
    match layout.monitor {
        MonitorSelection::Primary => true,
        MonitorSelection::Index { .. } => resolve_monitor(&enumerate_monitors(), layout.monitor)
            .is_some_and(|(monitor, _)| monitor.monitor_rect == window.monitor),
        MonitorSelection::Dock { .. } => false,
    }
}

fn resolve_placement(
    layout: &OverlayLayout,
    dpi_override: Option<u32>,
    window: Option<WindowedArea>,
    fonts: &Fonts,
) -> WindowPlacement {
    let monitors = enumerate_monitors();
    if let Some(window) = window
        && let Some(monitor) = monitors.iter().find(|m| m.monitor_rect == window.monitor)
    {
        return compute_window_placement(layout, *monitor, window.area, None, fonts);
    }
    let (monitor, rect) = resolve_monitor(&monitors, layout.monitor).unwrap_or_else(|| {
        let fallback = MonitorDescriptor {
            index: 0,
            is_primary: true,
            monitor_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            dpi: 96,
        };
        (fallback, fallback.monitor_rect)
    });
    compute_window_placement(layout, monitor, rect, dpi_override, fonts)
}

/// How long the overlay keeps pace with the screen after the game's window last moved.
const FOLLOW_FOR: Duration = Duration::from_millis(250);

/// Sleep until the next look at the game's window. While that window is being moved, Windows'
/// timers are too coarse and the overlay would trail behind it, so it waits for the screen's next
/// picture instead.
fn wait_for_next_look(wake: &WakeEvent, timeout_ms: u32, following: bool) {
    // SAFETY: `DwmFlush` has no preconditions.
    if !following || unsafe { DwmFlush() }.is_err() {
        wait_for_events(&[wake.raw()], timeout_ms);
    }
}

fn wait_for_events(handles: &[HANDLE], timeout_ms: u32) {
    // SAFETY: `handles` contains valid kernel handles (`WakeEvent` and optionally swapchain waitable).
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(
            Some(handles),
            timeout_ms,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE | MWMO_ALERTABLE,
        );
    }
}

/// Wait for the swapchain's frame-latency waitable object without blocking pipe wakeups or Win32
/// messages. Returns `true` if the waitable became signaled and we should proceed to render.
fn wait_for_swapchain_slot(waitable: HANDLE, wake: HANDLE) -> bool {
    let handles = [waitable, wake];
    // SAFETY: Both handles are valid kernel objects (`IDXGISwapChain2` waitable + `WakeEvent`).
    let res = unsafe {
        MsgWaitForMultipleObjectsEx(
            Some(&handles),
            100,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE | MWMO_ALERTABLE,
        )
    };
    if res == windows::Win32::Foundation::WAIT_TIMEOUT {
        warn!("swapchain frame-latency waitable timed out after 100 ms");
    }
    res == WAIT_OBJECT_0
}

fn main() {
    millivolt_shared::log_privacy::install_panic_log("overlay");
    let _log_guard = init_logging();
    let version = env!("CARGO_PKG_VERSION");

    // 1. Mandatory protocol handshake on inherited stdin/stdout anonymous pipes.
    {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut reader = stdin.lock();
        let mut writer = stdout.lock();
        if let Err(err) = perform_handshake(&mut reader, &mut writer, version) {
            match err {
                HandshakeError::HubDisconnected => {
                    info!("hub disconnected before handshake; exiting cleanly");
                    return;
                }
                other => {
                    error!(error = %other, "overlay pipe handshake failed");
                    drop(_log_guard);
                    std::process::exit(2);
                }
            }
        }
    }

    // 2. Initialize Per-Monitor DPI v2 + COM STA.
    OverlayWindow::init_dpi_awareness();
    let _com = ComGuard::init();

    let wake = match WakeEvent::new() {
        Ok(w) => Arc::new(w),
        Err(msg) => {
            error!(error = %msg, "failed creating wake event");
            emit_stdout_event(&OverlayEvent::Error {
                code: OverlayErrorCode::Internal,
                message: msg,
            });
            drop(_log_guard);
            std::process::exit(1);
        }
    };

    let pipe_reader = match StdinCommandReader::spawn(Arc::clone(&wake)) {
        Ok(r) => r,
        Err(msg) => {
            error!(error = %msg, "failed spawning stdin reader");
            emit_stdout_event(&OverlayEvent::Error {
                code: OverlayErrorCode::Internal,
                message: msg,
            });
            drop(_log_guard);
            std::process::exit(1);
        }
    };

    let fonts = match Fonts::new() {
        Ok(fonts) => Rc::new(fonts),
        Err(err) => {
            error!(error = %err, "loading the overlay fonts failed");
            emit_stdout_event(&OverlayEvent::Error {
                code: OverlayErrorCode::GraphicsInitFailed,
                message: err.to_string(),
            });
            drop(_log_guard);
            std::process::exit(1);
        }
    };

    let mut layout = OverlayLayout::classic_compact();
    let mut dpi_override: Option<u32> = None;
    let mut placement = resolve_placement(&layout, dpi_override, None, &fonts);

    let window = match OverlayWindow::create(placement) {
        Ok(w) => w,
        Err(msg) => {
            error!(error = %msg, "OverlayWindow::create failed");
            emit_stdout_event(&OverlayEvent::Error {
                code: OverlayErrorCode::GraphicsInitFailed,
                message: msg,
            });
            drop(_log_guard);
            std::process::exit(1);
        }
    };

    let mut renderer = Some(
        match DCompRenderer::new(window.hwnd(), placement.canvas(), Rc::clone(&fonts)) {
            Ok(r) => r,
            Err(err) => {
                error!(error = %err, "DCompRenderer::new failed");
                emit_stdout_event(&OverlayEvent::Error {
                    code: OverlayErrorCode::GraphicsInitFailed,
                    message: err.to_string(),
                });
                drop(_log_guard);
                std::process::exit(1);
            }
        },
    );

    emit_stdout_event(&OverlayEvent::Ready {
        width: placement.width,
        height: placement.height,
        dpi: placement.dpi,
        monitor_index: placement.monitor_index,
    });
    info!(
        width = placement.width,
        height = placement.height,
        dpi = placement.dpi,
        monitor = placement.monitor_index,
        "millivolt-overlay ready"
    );

    let clock = Arc::new(SystemClock);
    let mut scheduler = RenderScheduler::new(clock, &layout, false);
    let mut snapshot: Option<TelemetrySnapshot> = None;
    let mut last_snapshot_at: Option<Instant> = None;
    let mut ring = FrameRingBuffer::default();
    let mut ring_pid: Option<u32> = None;
    let mut graph_cursor = GraphCursor::default();
    let started_at = Instant::now();
    let mut last_pixel_shift = (0.0f32, 0.0f32);
    let mut frames_presented: u64 = 0;
    let mut running = true;
    let mut stacking = Stacking::default();
    // What the hub asks for. The overlay still hides while its game's window is gone.
    let mut wanted = false;
    // The inside of the game's window, if the overlay goes there.
    let mut game_area: Option<WindowedArea> = None;
    let mut game_moved_at: Option<Instant> = None;

    while running {
        if window.pump_messages() {
            break;
        }

        // Handle DPI and monitor hot-plug notifications from `wnd_proc`.
        for wev in drain_window_events() {
            match wev {
                WindowEvent::Quit => {
                    running = false;
                }
                WindowEvent::DpiChanged(new_dpi) => {
                    dpi_override = Some(new_dpi);
                    if apply_geometry_update(
                        &window,
                        &mut renderer,
                        &layout,
                        dpi_override,
                        game_area,
                        &fonts,
                        last_pixel_shift,
                        &mut placement,
                    ) {
                        scheduler.mark_dirty();
                    }
                }
                WindowEvent::DisplayChanged => {
                    dpi_override = None;
                    if apply_geometry_update(
                        &window,
                        &mut renderer,
                        &layout,
                        dpi_override,
                        game_area,
                        &fonts,
                        last_pixel_shift,
                        &mut placement,
                    ) {
                        scheduler.mark_dirty();
                    }
                }
            }
        }
        if !running {
            break;
        }

        // Drain all queued hub commands from `stdin`.
        while let Some(msg) = pipe_reader.try_recv() {
            match msg {
                InboundPipeMessage::HubDisconnected => {
                    info!("hub pipe closed (EOF); shutting down overlay cleanly");
                    running = false;
                    break;
                }
                InboundPipeMessage::ReadError(err) => {
                    warn!(error = %err, "pipe read error; shutting down overlay");
                    emit_stdout_event(&OverlayEvent::Error {
                        code: OverlayErrorCode::Internal,
                        message: format!("pipe read error: {err}"),
                    });
                    running = false;
                    break;
                }
                InboundPipeMessage::Command(cmd) => match cmd {
                    OverlayCommand::Hello { .. } => {
                        // Ignore duplicate Hello after handshake.
                    }
                    OverlayCommand::Shutdown => {
                        info!("received Shutdown command");
                        running = false;
                        break;
                    }
                    OverlayCommand::Visibility { visible } => wanted = visible,
                    OverlayCommand::Stacking { game_window } => {
                        stacking.set_game(game_window.map(|w| w as isize));
                    }
                    OverlayCommand::Layout { layout: new_layout } => {
                        if let Err(err) = new_layout.validate() {
                            warn!(error = %err, "rejecting invalid overlay layout");
                            emit_stdout_event(&OverlayEvent::Error {
                                code: OverlayErrorCode::InvalidLayout,
                                message: err.to_string(),
                            });
                            continue;
                        }
                        layout = *new_layout;
                        dpi_override = None;
                        let _ = apply_geometry_update(
                            &window,
                            &mut renderer,
                            &layout,
                            dpi_override,
                            game_area,
                            &fonts,
                            last_pixel_shift,
                            &mut placement,
                        );
                        scheduler.apply_layout(&layout);
                    }
                    OverlayCommand::Snapshot { snapshot: snap } => {
                        let snap_pid = snap.game.as_ref().map(|g| g.pid);
                        if snap_pid != ring_pid {
                            ring.clear();
                            ring_pid = snap_pid;
                            graph_cursor.reset();
                        }
                        snapshot = Some(*snap);
                        last_snapshot_at = Some(Instant::now());
                        scheduler.mark_dirty();
                    }
                    OverlayCommand::FrameBatch { batch, history } => {
                        if history || ring_pid != Some(batch.pid) {
                            ring.clear();
                            ring_pid = Some(batch.pid);
                            graph_cursor.reset();
                        }
                        let presents: Vec<f64> = batch.samples.iter().map(|s| s.t_ms).collect();
                        let arrival_local_ms = started_at.elapsed().as_secs_f64() * 1_000.0;
                        if graph_cursor.observe(&presents, arrival_local_ms) {
                            ring.clear();
                        }
                        ring.push_slice(&batch.samples);
                        if layout.sections.frametime_graph.enabled {
                            scheduler.mark_dirty();
                        }
                    }
                },
            }
        }
        if !running {
            break;
        }

        // The hub decides whether the overlay shows, but a game that closes takes it along
        // before the hub's next reading.
        let mut show = wanted && !stacking.game_gone();
        if show {
            let area = stacking
                .windowed_area()
                .filter(|window| goes_into(&layout, window));
            if area != game_area {
                if area.is_some() && game_area.is_some() {
                    game_moved_at = Some(Instant::now());
                }
                game_area = area;
                dpi_override = None;
                if apply_geometry_update(
                    &window,
                    &mut renderer,
                    &layout,
                    dpi_override,
                    game_area,
                    &fonts,
                    last_pixel_shift,
                    &mut placement,
                ) {
                    scheduler.mark_dirty();
                }
            }
            show = game_area.is_none() || !placement.too_small();
        }
        if show && !scheduler.is_visible() {
            // In its place before it shows.
            stacking.reset();
        }
        if show {
            // Also raises the overlay again when a game that is topmost itself gets the focus.
            stacking.update(window.hwnd());
        }
        if show != scheduler.is_visible() {
            window.set_visible(show);
            scheduler.set_visible(show);
        }

        if scheduler.is_visible()
            && layout.sections.frametime_graph.enabled
            && graph_cursor.has_runway()
        {
            scheduler.mark_dirty();
        }

        let current_shift =
            oled_pixel_shift_offset(layout.oled_pixel_shift, started_at.elapsed().as_secs());
        if current_shift != last_pixel_shift {
            last_pixel_shift = current_shift;
            if is_attached_bar(&layout) {
                scheduler.mark_dirty();
            } else {
                move_window(&window, &layout, placement, current_shift);
            }
        }

        const STALE_TELEMETRY_TIMEOUT: Duration = Duration::from_secs(5);
        if snapshot.is_some()
            && last_snapshot_at.is_some_and(|t| t.elapsed() >= STALE_TELEMETRY_TIMEOUT)
        {
            snapshot = None;
            last_snapshot_at = None;
            ring.clear();
            ring_pid = None;
            graph_cursor.reset();
            scheduler.mark_dirty();
        }

        let stale_wait_ms = if scheduler.is_visible() {
            last_snapshot_at.map(|t| {
                STALE_TELEMETRY_TIMEOUT
                    .saturating_sub(t.elapsed())
                    .as_millis()
                    .clamp(1, u128::from(u32::MAX)) as u32
            })
        } else {
            None
        };

        let longest_wait = if wanted {
            stacking.longest_wait_ms().unwrap_or(INFINITE)
        } else {
            INFINITE
        }
        .min(stale_wait_ms.unwrap_or(INFINITE));
        let following = scheduler.is_visible()
            && game_moved_at.is_some_and(|moved| moved.elapsed() < FOLLOW_FOR);
        match scheduler.evaluate() {
            ScheduleDecision::SleepUntilEvent => {
                // Hidden or idle: zero DXGI presents, wait purely on wake_event + Win32 input.
                // If OLED pixel-shift is enabled while visible, wake at most once every 30 s.
                let timeout = if scheduler.is_visible() && layout.oled_pixel_shift {
                    30_000
                } else {
                    INFINITE
                };
                wait_for_next_look(&wake, timeout.min(longest_wait), following);
            }
            ScheduleDecision::WaitMs(ms) => {
                wait_for_next_look(&wake, ms.min(longest_wait), following);
            }
            ScheduleDecision::PresentNow => {
                let Some(active_renderer) = renderer.as_mut() else {
                    break;
                };
                if !wait_for_swapchain_slot(active_renderer.waitable_handle(), wake.raw()) {
                    // Woken early by pipe/window message or timeout — loop back to handle messages.
                    continue;
                }
                let present_local_ms = started_at.elapsed().as_secs_f64() * 1_000.0;
                let present_head_ms =
                    graph_cursor.step(present_local_ms, active_renderer.graph_margin_ms());
                match active_renderer.render_frame(HudFrame {
                    layout: &layout,
                    snapshot: snapshot.as_ref(),
                    ring: &ring,
                    graph_t_head_ms: present_head_ms,
                    now_local_ms: present_local_ms,
                    content_dx: if is_attached_bar(&layout) {
                        current_shift.0
                    } else {
                        0.0
                    },
                }) {
                    Ok(()) => {
                        frames_presented = frames_presented.saturating_add(1);
                        scheduler.record_presented();
                    }
                    Err(RenderError::DeviceLost(detail)) => {
                        warn!(detail = %detail, "DXGI device lost; recreating renderer in place");
                        emit_stdout_event(&OverlayEvent::Error {
                            code: OverlayErrorCode::GraphicsDeviceLost,
                            message: detail,
                        });
                        if let Err(rec_err) = DCompRenderer::recreate_in_place(
                            &mut renderer,
                            window.hwnd(),
                            placement.canvas(),
                            Rc::clone(&fonts),
                        ) {
                            error!(error = %rec_err, "renderer recreation failed");
                            emit_stdout_event(&OverlayEvent::Error {
                                code: OverlayErrorCode::GraphicsInitFailed,
                                message: rec_err.to_string(),
                            });
                            break;
                        }
                        emit_stdout_event(&OverlayEvent::Ready {
                            width: placement.width,
                            height: placement.height,
                            dpi: placement.dpi,
                            monitor_index: placement.monitor_index,
                        });
                        scheduler.mark_dirty();
                    }
                    Err(RenderError::Graphics(detail)) => {
                        error!(detail = %detail, "render_frame error");
                        emit_stdout_event(&OverlayEvent::Error {
                            code: OverlayErrorCode::Internal,
                            message: detail,
                        });
                        break;
                    }
                }
            }
        }
    }

    window.set_visible(false);
    emit_stdout_event(&OverlayEvent::Exited { frames_presented });
    info!(frames_presented, "millivolt-overlay exited cleanly");
}

/// Put the window where `placement` says, moved by the burn-in shift unless it is an attached
/// bar, which shifts its content instead.
fn move_window(
    window: &OverlayWindow,
    layout: &OverlayLayout,
    placement: WindowPlacement,
    pixel_shift: (f32, f32),
) -> bool {
    let target = if layout.oled_pixel_shift && !is_attached_bar(layout) {
        placement.shifted(pixel_shift)
    } else {
        placement
    };
    window
        .apply_placement(target)
        .inspect_err(|err| warn!(error = %err, "SetWindowPos failed during geometry update"))
        .is_ok()
}

/// Returns whether the overlay has to be drawn again.
#[allow(clippy::too_many_arguments)]
fn apply_geometry_update(
    window: &OverlayWindow,
    renderer: &mut Option<DCompRenderer>,
    layout: &OverlayLayout,
    dpi_override: Option<u32>,
    game_area: Option<WindowedArea>,
    fonts: &Rc<Fonts>,
    pixel_shift: (f32, f32),
    current: &mut WindowPlacement,
) -> bool {
    let next = resolve_placement(layout, dpi_override, game_area, fonts);
    // Also when nothing else changed: the layout may have turned the burn-in shift on or off.
    if !move_window(window, layout, next, pixel_shift) || next == *current {
        return false;
    }
    let moved_only =
        next.canvas() == current.canvas() && next.monitor_index == current.monitor_index;
    if moved_only {
        *current = next;
        return false;
    }
    let resize_res = match renderer.as_mut() {
        Some(r) => r.resize(next.canvas()),
        None => Err(RenderError::DeviceLost("renderer absent".into())),
    };
    if let Err(err) = resize_res {
        warn!(error = %err, "swapchain resize failed; attempting in-place recreate");
        if let Err(rec) = DCompRenderer::recreate_in_place(
            renderer,
            window.hwnd(),
            next.canvas(),
            Rc::clone(fonts),
        ) {
            error!(error = %rec, "renderer recreate failed after resize");
            return false;
        }
    }
    *current = next;
    emit_stdout_event(&OverlayEvent::GeometryChanged {
        width: next.width,
        height: next.height,
        dpi: next.dpi,
        monitor_index: next.monitor_index,
    });
    true
}
