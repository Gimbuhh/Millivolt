#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

//! Millivolt desktop app (`millivolt.exe`): a GPUI window and tray icon on top of the shared
//! `millivolt-desktop-core` backend (telemetry hub, overlay supervisor, hotkeys, `hw-service`
//! bridge, loopback WebSocket API). The window is destroyed when closed or minimized; the
//! backend keeps running in the tray (AGENTS.md §8.C).
//!
//! Flags:
//! - `--reset-to-stock`: headless one-shot escape that sends `ResetToStock` to `hw-service` and
//!   exits (Start-menu "Reset GPU to Stock" shortcut, §5.C.6, H8).
//! - `--minimized` / `--tray`: start in the tray without opening the window (autostart).
//! - `--mock` (or `MILLIVOLT_MOCK=1`): mock service and animated mock telemetry, with its own
//!   settings and layouts in `%LOCALAPPDATA%\Millivolt\mock\`.

mod overlay_page;
mod overlay_preview;
mod settings;
mod shell;
mod sidebar;
mod slider;
mod text_field;
mod theme;
mod titlebar;
mod tuning;
mod view;
mod widgets;

use millivolt_desktop_core::LaunchOptions;
use millivolt_desktop_core::service_bridge::{LiveServiceBridge, ServiceBackend};
use millivolt_desktop_core::storage::DesktopPaths;
use millivolt_shared::{GpuSelector, ServiceRequest, ServiceResponse};
use millivolt_win32::hotkey::is_shift_held;
use millivolt_win32::single_instance::{self, SingleInstance};
use tracing::{error, info};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::*;

/// Single-instance identity: a second launch asks the running app to show its window.
const SINGLE_INSTANCE_ID: &str = "Millivolt.Desktop";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Runs before the single-instance check so it works while the tray app is running.
    if args.iter().any(|a| a == "--reset-to-stock") {
        std::process::exit(reset_to_stock());
    }

    let paths = DesktopPaths::default_user_dir();
    let _log_guard = init_logging(&paths);

    let primary = match single_instance::acquire(SINGLE_INSTANCE_ID) {
        Ok(SingleInstance::Primary(p)) => p,
        Ok(SingleInstance::AlreadyRunning) => {
            info!("Millivolt already running; asked it to show its window");
            return;
        }
        Err(err) => {
            error!(error = %err, "single-instance check failed");
            std::process::exit(1);
        }
    };

    let mock_env = std::env::var("MILLIVOLT_MOCK")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let options = LaunchOptions {
        mock_mode: mock_env || args.iter().any(|a| a == "--mock"),
        start_minimized: args.iter().any(|a| a == "--minimized" || a == "--tray"),
        shift_held_at_start: is_shift_held(),
    };
    info!(
        mock_mode = options.mock_mode,
        start_minimized = options.start_minimized,
        shift_held = options.shift_held_at_start,
        "Starting Millivolt"
    );

    if let Err(err) = shell::run(options, primary) {
        error!(error = %err, "Millivolt terminated with error");
        std::process::exit(1);
    }
}

/// `millivolt.exe --reset-to-stock`: returns the process exit code.
fn reset_to_stock() -> i32 {
    let bridge = LiveServiceBridge::default_pipe();
    match bridge.send(ServiceRequest::ResetToStock {
        gpu: GpuSelector::Index(0),
    }) {
        Ok(ServiceResponse::Ok { .. }) => 0,
        Ok(ServiceResponse::Error { error }) => {
            eprintln!("Millivolt reset-to-stock failed: {error}");
            1
        }
        Ok(other) => {
            eprintln!("Millivolt reset-to-stock unexpected response: {other:?}");
            1
        }
        Err(err) => {
            eprintln!("Millivolt reset-to-stock could not reach hw-service: {err}");
            1
        }
    }
}

fn init_logging(paths: &DesktopPaths) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let _ = paths.ensure_dirs();
    let file_appender = tracing_appender::rolling::daily(paths.logs_dir(), "millivolt-desktop.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tokio_tungstenite=warn,tungstenite=warn"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(non_blocking),
        )
        .try_init();
    Some(guard)
}
