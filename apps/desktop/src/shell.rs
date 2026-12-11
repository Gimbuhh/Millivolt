//! Application shell: tray icon, window create/destroy lifecycle (§8.C), and the bridge that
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
    AnyWindowHandle, App, Bounds, QuitMode, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowOptions, prelude::*, px, size,
};
use millivolt_desktop_core::LaunchOptions;
use millivolt_desktop_core::core::{AppCore, AppCoreConfig, CoreEvent, TrayVisualState};
use millivolt_desktop_core::tray_model::{
    self, TrayShellAction, tray_menu_entries, tray_tooltip_for_summary,
};
use millivolt_desktop_core::ws_server::start_ws_server;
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

    // §5.C.6: Holding Shift while the tray app starts at logon sends SkipNextAutoApply.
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
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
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
                cx.on_window_closed(move |_cx, closed_id| {
                    let mut sh = shell.borrow_mut();
                    let ours = sh.window.map(|h| AnyWindowHandle::from(h).window_id());
                    if ours == Some(closed_id) {
                        sh.window = None;
                        sh.window_open.store(false, Ordering::SeqCst);
                        info!("Main window closed -> destroyed (tray-first)");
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

/// Focus the window if it exists, otherwise build a fresh one (§8.C: nothing is kept in memory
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
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1160.), px(780.)),
            cx,
        ))),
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
        window_min_size: Some(size(px(900.), px(620.))),
        focus: true,
        // Created hidden: GPUI would otherwise show the HWND before the backdrop is set and the
        // first frame is drawn, and for a few frames it is see-through. `activate_window`
        // below shows it once there is something to show.
        show: false,
        ..Default::default()
    };
    let task = cx.open_window(options, move |window, cx| {
        cx.new(|cx| MainView::new(core, mica, window, cx))
    });
    let shell = Rc::clone(shell);
    cx.spawn(async move |cx| {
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
