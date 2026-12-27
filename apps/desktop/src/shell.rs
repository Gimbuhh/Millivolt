//! Application shell: tray icon, window create/destroy lifecycle, and the bridge that
//! carries backend events, tray clicks and second-launch requests onto GPUI's main thread.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context as _, Result};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{
    AnyWindowHandle, App, Bounds, DisplayId, GraphicalEnvironment, Pixels, QuitMode,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowOptions,
    WindowingRequest, point, prelude::*, px, size,
};
use millivolt_desktop_core::LaunchOptions;
use millivolt_desktop_core::core::{AppCore, AppCoreConfig, CoreEvent, TrayVisualState};
use millivolt_desktop_core::tray_model::{
    self, TrayShellAction, tray_menu_entries, tray_tooltip_for_summary,
};
use millivolt_desktop_core::ws_server::start_ws_server;
use millivolt_shared::SavedWindowBounds;
use millivolt_win32::single_instance::PrimaryInstance;
use millivolt_win32::tray_menu::show_tray_context_menu;
use tokio::sync::broadcast::error::RecvError;
use tracing::{info, warn};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::view::{MainView, NavTab};

const ICON_STOCK_PNG: &[u8] = include_bytes!("../icons/tray-stock.png");
const ICON_UNDERVOLT_PNG: &[u8] = include_bytes!("../icons/tray-undervolt.png");
const ICON_BENCHMARK_PNG: &[u8] = include_bytes!("../icons/tray-benchmark.png");
const ICON_SAFEMODE_PNG: &[u8] = include_bytes!("../icons/tray-safemode.png");

const DEFAULT_WINDOW_WIDTH: f32 = 1280.0;
const DEFAULT_WINDOW_HEIGHT: f32 = 820.0;
const MIN_WINDOW_WIDTH: f32 = 900.0;
const MIN_WINDOW_HEIGHT: f32 = 620.0;

/// Everything that must be handled on the GPUI main thread.
enum UiEvent {
    Core(CoreEvent),
    Tray(TrayIconEvent),
    /// A second launch asked us to show the window.
    Activate,
    /// `millivolt.exe --quit` (installer/uninstaller) asked us to exit.
    Quit,
}

struct Shell {
    core: Arc<AppCore>,
    tray: TrayIcon,
    tray_state: TrayVisualState,
    window: Option<WindowHandle<MainView>>,
    opening: bool,
    /// Read by the event-forwarding thread: telemetry is dropped while no window exists, so
    /// the main thread never wakes for it in the tray.
    window_open: Arc<AtomicBool>,
}

pub fn run(options: LaunchOptions, mut single_instance: PrimaryInstance) -> Result<()> {
    let core = AppCore::new(AppCoreConfig::production(options.mock_mode));
    {
        // Driver-change awareness reads NVML once at start-up, off the UI thread.
        let core = Arc::clone(&core);
        std::thread::spawn(move || core.check_driver());
    }

    // Holding Shift while the tray app starts at logon sends SkipNextAutoApply.
    if options.shift_held_at_start {
        info!("Shift key held during startup -> requesting SkipNextAutoApply from hw-service");
        if let Err(err) = core.skip_next_auto_apply() {
            warn!(error = %err, "Shift-startup SkipNextAutoApply could not reach hw-service");
        }
    }

    let (tx, mut rx) = unbounded::<UiEvent>();
    let window_open = Arc::new(AtomicBool::new(false));

    spawn_ws_server(Arc::clone(&core))?;
    spawn_core_event_forwarder(&core, tx.clone(), Arc::clone(&window_open))?;
    {
        let tx = tx.clone();
        single_instance.listen_for_quit(move || {
            let _ = tx.unbounded_send(UiEvent::Quit);
        })?;
    }
    {
        let tx = tx.clone();
        single_instance.listen_for_activation(move || {
            let _ = tx.unbounded_send(UiEvent::Activate);
        })?;
    }

    let start_minimized = options.start_minimized;
    let mut app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    if start_minimized {
        // No graphics device while only the tray icon exists. A windowed GPUI app keeps a
        // thread waking at every display refresh (359 times a second on the reference PC).
        app = app.with_windowing(WindowingRequest::Headless);
    }
    app.run(move |cx: &mut App| {
        // Grayscale antialiasing: ClearType assumes an RGB-stripe subpixel layout and fringes
        // on QD-OLED/WOLED panels; grayscale also matches the overlay's text.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        crate::theme::init_ui_font(cx);
        let summary = core.state_sync_summary();
        let tray = match TrayIconBuilder::new()
            .with_icon(tray_icon_for_state(summary.tray_state))
            .with_tooltip(tray_tooltip_for_summary(&summary))
            .with_menu_on_left_click(false)
            .build()
        {
            Ok(tray) => tray,
            Err(err) => {
                warn!(error = %err, "failed to create tray icon");
                cx.quit();
                return;
            }
        };
        let tray_tx = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            let _ = tray_tx.unbounded_send(UiEvent::Tray(event));
        }));

        let shell = Rc::new(RefCell::new(Shell {
            core: Arc::clone(&core),
            tray,
            tray_state: summary.tray_state,
            window: None,
            opening: false,
            window_open: Arc::clone(&window_open),
        }));

        {
            let shell = Rc::clone(&shell);
            cx.on_window_closed(move |cx, closed_id| {
                let mut sh = shell.borrow_mut();
                let ours = sh.window.map(|h| AnyWindowHandle::from(h).window_id());
                if ours == Some(closed_id) {
                    sh.window = None;
                    sh.window_open.store(false, Ordering::SeqCst);
                    info!("Main window closed -> destroyed (tray-first)");
                    // The window is gone, so release the graphics device and its vsync
                    // thread until the next window opens.
                    cx.request_windowing(WindowingRequest::Headless)
                        .detach_and_log_err(cx);
                }
            })
            .detach();
        }

        if !start_minimized {
            open_main_window(&shell, cx);
        }

        let shell_for_events = Rc::clone(&shell);
        cx.spawn(async move |cx| {
            while let Some(event) = rx.next().await {
                handle_ui_event(&shell_for_events, event, cx);
            }
        })
        .detach();
    });

    Ok(())
}

fn handle_ui_event(shell: &Rc<RefCell<Shell>>, event: UiEvent, cx: &mut gpui::AsyncApp) {
    match event {
        UiEvent::Activate => cx.update(|cx| open_main_window(shell, cx)),
        UiEvent::Quit => {
            info!("quit requested by another process (installer)");
            flush_open_window_bounds(shell, cx);
            let core = Arc::clone(&shell.borrow().core);
            core.shutdown();
            cx.update(|cx| cx.quit());
        }
        UiEvent::Tray(TrayIconEvent::Click {
            button,
            button_state: MouseButtonState::Up,
            ..
        }) => match button {
            MouseButton::Left => cx.update(|cx| open_main_window(shell, cx)),
            MouseButton::Right => {
                let core = Arc::clone(&shell.borrow().core);
                let entries = tray_menu_entries(&core.state_sync_summary());
                // Shown outside any `cx.update` borrow: the menu runs a modal message loop that
                // keeps dispatching GPUI window messages.
                match show_tray_context_menu(&entries) {
                    Ok(Some(id)) => match tray_model::handle_tray_menu_choice(&core, id) {
                        TrayShellAction::None => {}
                        TrayShellAction::OpenWindow => cx.update(|cx| open_main_window(shell, cx)),
                        TrayShellAction::OpenUpdates => {
                            cx.update(|cx| open_main_window_on(shell, Some(NavTab::Components), cx))
                        }
                        TrayShellAction::Quit => {
                            flush_open_window_bounds(shell, cx);
                            core.shutdown();
                            cx.update(|cx| cx.quit());
                        }
                    },
                    Ok(None) => {}
                    Err(err) => warn!(error = %err, "failed to show tray menu"),
                }
            }
            MouseButton::Middle => {}
        },
        UiEvent::Tray(_) => {}
        UiEvent::Core(event) => {
            if matches!(event, CoreEvent::ActionFailed(_)) {
                cx.update(|cx| open_main_window(shell, cx));
            }
            if let CoreEvent::StateChanged(summary) = &event {
                let mut sh = shell.borrow_mut();
                if sh.tray_state != summary.tray_state {
                    sh.tray_state = summary.tray_state;
                    let _ = sh
                        .tray
                        .set_icon(Some(tray_icon_for_state(summary.tray_state)));
                }
                let _ = sh.tray.set_tooltip(Some(tray_tooltip_for_summary(summary)));
            }
            let window = shell.borrow().window;
            if let Some(handle) = window {
                let _ = handle.update(cx, |view, _window, cx| match event {
                    CoreEvent::ActionFailed(message) => {
                        view.toast_error = Some(message);
                        cx.notify();
                    }
                    CoreEvent::Telemetry(snap) => view.set_telemetry(*snap, cx),
                    CoreEvent::StateChanged(_)
                    | CoreEvent::PresentModeChanged(_)
                    | CoreEvent::ComponentsChanged => view.refresh(cx),
                    CoreEvent::BenchChanged => view.refresh_bench(cx),
                });
            }
        }
    }
}

/// Focus the window if it exists, otherwise build a fresh one (nothing is kept in memory
/// while the app lives in the tray).
fn open_main_window(shell: &Rc<RefCell<Shell>>, cx: &mut App) {
    open_main_window_on(shell, None, cx);
}

/// [`open_main_window`], then switch to `tab` (if given).
fn open_main_window_on(shell: &Rc<RefCell<Shell>>, tab: Option<NavTab>, cx: &mut App) {
    let (existing, core) = {
        let sh = shell.borrow();
        if sh.opening {
            return;
        }
        (sh.window, Arc::clone(&sh.core))
    };
    if let Some(handle) = existing {
        let _ = handle.update(cx, |view, window, cx| {
            if let Some(tab) = tab {
                view.switch_tab(tab, cx);
            }
            window.activate_window();
        });
        return;
    }

    shell.borrow_mut().opening = true;
    let started = Instant::now();
    let mica = millivolt_win32::dwm::supports_mica();
    let (display_id, window_bounds) = restored_window_options(core.window_bounds().as_ref(), cx);
    let display = cx
        .displays()
        .into_iter()
        .find(|display| Some(display.id()) == display_id)
        .or_else(|| cx.primary_display());
    let mut minimum = size(px(MIN_WINDOW_WIDTH), px(MIN_WINDOW_HEIGHT));
    if let Some(display) = display {
        let visible = display.visible_bounds().size;
        minimum.width = minimum.width.min(visible.width);
        minimum.height = minimum.height.min(visible.height);
    }
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        titlebar: Some(TitlebarOptions {
            title: Some("Millivolt".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_background: if mica {
            WindowBackgroundAppearance::MicaBackdrop
        } else {
            WindowBackgroundAppearance::Opaque
        },
        window_min_size: Some(minimum),
        focus: true,
        // Created hidden: GPUI would otherwise show the HWND before the backdrop is set and the
        // first frame is drawn, and for a few frames it is see-through. `activate_window`
        // below shows it once there is something to show.
        show: false,
        ..Default::default()
    };
    // Attach the graphics device first if the app went headless in the tray.
    let windowing = cx
        .graphical_environment()
        .is_none()
        .then(|| cx.request_windowing(WindowingRequest::Windowed(GraphicalEnvironment::detect())));
    let shell = Rc::clone(shell);
    cx.spawn(async move |cx| {
        if let Some(windowing) = windowing
            && let Err(err) = windowing.await
        {
            warn!(error = %err, "failed to attach graphics for the Millivolt window");
        }
        let task = cx.update(|cx| {
            cx.open_window(options, move |window, cx| {
                cx.new(|cx| MainView::new(core, mica, window, cx))
            })
        });
        let result = task.await;
        let mut sh = shell.borrow_mut();
        sh.opening = false;
        match result {
            Ok(handle) => {
                // `open_window` draws the first frame before returning; only now is it shown.
                info!(
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "Main window revealed after first paint"
                );
                sh.window = Some(handle);
                sh.window_open.store(true, Ordering::SeqCst);
                drop(sh);
                let _ = handle.update(cx, |view, window, cx| {
                    if let Some(tab) = tab {
                        view.switch_tab(tab, cx);
                    }
                    window.activate_window();
                });
            }
            Err(err) => warn!(error = %err, "failed to open Millivolt window"),
        }
    })
    .detach();
}

fn flush_open_window_bounds(shell: &Rc<RefCell<Shell>>, cx: &mut gpui::AsyncApp) {
    if let Some(handle) = shell.borrow().window {
        let _ = handle.update(cx, |view, window, cx| {
            view.save_window_bounds_now(window, cx);
        });
    }
}

/// Snapshot the main window's current position, size, maximized state, and display UUID.
/// Returns `None` while the window is hidden or minimized so transient pre-reveal or
/// iconic states never overwrite valid saved bounds.
pub(crate) fn capture_window_bounds(window: &Window, cx: &App) -> Option<SavedWindowBounds> {
    let hwnd = crate::view::hwnd_of(window);
    if !millivolt_win32::window::is_window_visible(hwnd)
        || millivolt_win32::window::is_window_minimized(hwnd)
    {
        return None;
    }
    let (rect, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(r) => (r, false),
        WindowBounds::Maximized(r) | WindowBounds::Fullscreen(r) => (r, true),
    };
    let width = f32::from(rect.size.width).round();
    let height = f32::from(rect.size.height).round();
    if width < 200.0 || height < 200.0 {
        return None;
    }
    let display_uuid = window
        .display(cx)
        .and_then(|d| d.uuid().ok())
        .map(|u| u.to_string());
    Some(SavedWindowBounds {
        x: f32::from(rect.origin.x).round() as i32,
        y: f32::from(rect.origin.y).round() as i32,
        width: width as u32,
        height: height as u32,
        maximized,
        display_uuid,
    })
}

#[derive(Clone, Debug)]
struct DisplayGeometry {
    id: DisplayId,
    uuid: Option<String>,
    bounds: Bounds<Pixels>,
    visible: Bounds<Pixels>,
}

fn restored_window_options(
    saved: Option<&SavedWindowBounds>,
    cx: &App,
) -> (Option<DisplayId>, WindowBounds) {
    let initial = || {
        let mut size = size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT));
        let bounds = if let Some(display) = cx.primary_display() {
            let area = display.visible_bounds();
            size.width = size.width.min(area.size.width);
            size.height = size.height.min(area.size.height);
            Bounds::centered_at(area.center(), size)
        } else {
            Bounds::centered(None, size, cx)
        };
        (None, WindowBounds::Windowed(bounds))
    };
    let Some(saved) = saved else {
        return initial();
    };
    let primary_id = cx.primary_display().map(|d| d.id());
    let displays: Vec<DisplayGeometry> = cx
        .displays()
        .into_iter()
        .map(|d| DisplayGeometry {
            id: d.id(),
            uuid: d.uuid().ok().map(|u| u.to_string()),
            bounds: d.bounds(),
            visible: d.visible_bounds(),
        })
        .collect();
    let primary_idx = primary_id.and_then(|pid| displays.iter().position(|d| d.id == pid));
    resolve_restored_window(saved, &displays, primary_idx).unwrap_or_else(initial)
}

/// Resolve saved bounds against the currently connected displays so the restored window is
/// placed on its original monitor when still attached, or centered with its saved size on the
/// primary monitor if that monitor was disconnected or rearranged.
fn resolve_restored_window(
    saved: &SavedWindowBounds,
    displays: &[DisplayGeometry],
    primary_idx: Option<usize>,
) -> Option<(Option<DisplayId>, WindowBounds)> {
    let saved_bounds = Bounds {
        origin: point(px(saved.x as f32), px(saved.y as f32)),
        size: size(px(saved.width as f32), px(saved.height as f32)),
    };
    let center = saved_bounds.center();

    let by_uuid = saved.display_uuid.as_deref().and_then(|uuid| {
        displays
            .iter()
            .find(|d| d.uuid.as_deref() == Some(uuid) && d.bounds.contains(&center))
    });
    let matched = by_uuid.or_else(|| displays.iter().find(|d| d.bounds.contains(&center)));

    if let Some(display) = matched {
        let rect = clamp_to_visible(saved_bounds, display.visible);
        let wb = if saved.maximized {
            WindowBounds::Maximized(rect)
        } else {
            WindowBounds::Windowed(rect)
        };
        return Some((Some(display.id), wb));
    }

    let fallback = primary_idx
        .and_then(|i| displays.get(i))
        .or_else(|| displays.first())?;
    let vis_w = f32::from(fallback.visible.size.width);
    let vis_h = f32::from(fallback.visible.size.height);
    let w = (saved.width as f32).clamp(MIN_WINDOW_WIDTH.min(vis_w), vis_w);
    let h = (saved.height as f32).clamp(MIN_WINDOW_HEIGHT.min(vis_h), vis_h);
    let rect = Bounds::centered_at(fallback.visible.center(), size(px(w), px(h)));
    let wb = if saved.maximized {
        WindowBounds::Maximized(rect)
    } else {
        WindowBounds::Windowed(rect)
    };
    Some((Some(fallback.id), wb))
}

fn clamp_to_visible(bounds: Bounds<Pixels>, visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let vis_left = f32::from(visible.origin.x);
    let vis_top = f32::from(visible.origin.y);
    let vis_w = f32::from(visible.size.width).max(1.0);
    let vis_h = f32::from(visible.size.height).max(1.0);

    let w = f32::from(bounds.size.width).clamp(MIN_WINDOW_WIDTH.min(vis_w), vis_w);
    let h = f32::from(bounds.size.height).clamp(MIN_WINDOW_HEIGHT.min(vis_h), vis_h);
    let max_x = (vis_left + vis_w - w).max(vis_left);
    let max_y = (vis_top + vis_h - h).max(vis_top);
    let x = f32::from(bounds.origin.x).clamp(vis_left, max_x);
    let y = f32::from(bounds.origin.y).clamp(vis_top, max_y);

    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(h)),
    }
}

/// The loopback WebSocket API on a small dedicated runtime (single-threaded is plenty for a
/// handful of local clients).
fn spawn_ws_server(core: Arc<AppCore>) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("building WebSocket runtime")?;
    std::thread::Builder::new()
        .name("ws-api".into())
        .spawn(move || {
            runtime.block_on(async move {
                match start_ws_server(Arc::clone(&core)).await {
                    Ok(server) => {
                        let mut rx = core.subscribe();
                        // Keep the server alive until the backend shuts down; lagging is harmless here.
                        while let Ok(_) | Err(RecvError::Lagged(_)) = rx.recv().await {}
                        server.shutdown();
                    }
                    Err(err) => warn!(error = %err, "Failed to start loopback WebSocket API"),
                }
            });
        })
        .context("spawning WebSocket thread")?;
    Ok(())
}

/// Forward backend broadcast events to the GPUI main thread.
fn spawn_core_event_forwarder(
    core: &AppCore,
    tx: UnboundedSender<UiEvent>,
    window_open: Arc<AtomicBool>,
) -> Result<()> {
    let mut rx = core.subscribe();
    std::thread::Builder::new()
        .name("core-events".into())
        .spawn(move || {
            loop {
                match rx.blocking_recv() {
                    Ok(CoreEvent::Telemetry(_) | CoreEvent::BenchChanged)
                        if !window_open.load(Ordering::SeqCst) => {}
                    Ok(event) => {
                        if tx.unbounded_send(UiEvent::Core(event)).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        })
        .context("spawning core event thread")?;
    Ok(())
}

fn tray_icon_for_state(state: TrayVisualState) -> Icon {
    let bytes = match state {
        TrayVisualState::Stock => ICON_STOCK_PNG,
        TrayVisualState::Undervolt => ICON_UNDERVOLT_PNG,
        TrayVisualState::Benchmark => ICON_BENCHMARK_PNG,
        TrayVisualState::SafeMode => ICON_SAFEMODE_PNG,
    };
    decode_icon(bytes).unwrap_or_else(|| {
        // Fallback: a plain 16×16 slate square so the tray entry is never missing.
        Icon::from_rgba([0x9B, 0xA5, 0xB5, 0xFF].repeat(16 * 16), 16, 16)
            .unwrap_or_else(|_| unreachable!("16x16 RGBA buffer has the right length"))
    })
}

fn decode_icon(png_bytes: &[u8]) -> Option<Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 0xFF])
            .collect(),
        _ => return None,
    };
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u64, uuid: &str, x: f32, y: f32, w: f32, h: f32) -> DisplayGeometry {
        DisplayGeometry {
            id: DisplayId::new(id),
            uuid: Some(uuid.into()),
            bounds: Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            visible: Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h - 48.0)),
            },
        }
    }

    #[test]
    fn restores_window_on_saved_secondary_monitor() {
        let displays = vec![
            display(1, "disp-primary", 0.0, 0.0, 2560.0, 1440.0),
            display(2, "disp-left", -1920.0, 0.0, 1920.0, 1080.0),
        ];
        let saved = SavedWindowBounds {
            x: -1700,
            y: 120,
            width: 1240,
            height: 820,
            maximized: false,
            display_uuid: Some("disp-left".into()),
        };
        let (did, wb) = resolve_restored_window(&saved, &displays, Some(0)).unwrap();
        assert_eq!(did, Some(DisplayId::new(2)));
        assert_eq!(
            wb,
            WindowBounds::Windowed(Bounds {
                origin: point(px(-1700.0), px(120.0)),
                size: size(px(1240.0), px(820.0)),
            })
        );
    }

    #[test]
    fn preserves_maximized_and_clamps_to_visible_work_area() {
        let displays = vec![display(1, "disp-primary", 0.0, 0.0, 1920.0, 1080.0)];
        let saved = SavedWindowBounds {
            x: 1000,
            y: 400,
            width: 1160,
            height: 780,
            maximized: true,
            display_uuid: Some("disp-primary".into()),
        };
        let (did, wb) = resolve_restored_window(&saved, &displays, Some(0)).unwrap();
        assert_eq!(did, Some(DisplayId::new(1)));
        let WindowBounds::Maximized(rect) = wb else {
            panic!("expected Maximized, got {wb:?}");
        };
        assert_eq!(rect.origin.x, px(760.0));
        assert_eq!(rect.origin.y, px(252.0));
        assert_eq!(rect.size, size(px(1160.0), px(780.0)));
    }

    #[test]
    fn centers_with_saved_size_on_primary_when_saved_monitor_is_disconnected() {
        let displays = vec![display(1, "disp-primary", 0.0, 0.0, 2560.0, 1440.0)];
        let saved = SavedWindowBounds {
            x: -1700,
            y: 120,
            width: 1300,
            height: 850,
            maximized: false,
            display_uuid: Some("disp-left".into()),
        };
        let (did, wb) = resolve_restored_window(&saved, &displays, Some(0)).unwrap();
        assert_eq!(did, Some(DisplayId::new(1)));
        let WindowBounds::Windowed(rect) = wb else {
            panic!("expected Windowed, got {wb:?}");
        };
        assert_eq!(rect.size, size(px(1300.0), px(850.0)));
        assert_eq!(rect.center(), displays[0].visible.center());
    }
}
