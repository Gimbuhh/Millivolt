#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

//! Millivolt desktop app (`millivolt.exe`): a GPUI window and tray icon on top of the shared
//! `millivolt-desktop-core` backend (telemetry hub, overlay supervisor, hotkeys, `hw-service`
//! bridge, loopback WebSocket API). Closing the window destroys it while the backend keeps
//! running in the tray; minimizing keeps it on the taskbar normally.
//!
//! Flags:
//! - `--reset-to-stock`: headless one-shot escape that sends `ResetToStock` to `hw-service`,
//!   shows the result in a message box and exits (the "Reset GPU to Stock" jump list task on
//!   Millivolt's taskbar entry, registered at every start, so the card can always be returned to stock).
//! - `--quit`: ask a running instance to exit cleanly (used by the installer and uninstaller),
//!   then exit. Exit code 0 whether or not one was running.
//! - `--clear-jump-list`: remove Millivolt's custom taskbar jump list (used by the uninstaller
//!   before removing `millivolt.exe`), then exit without creating logs.
//! - `--minimized` / `--tray`: start in the tray without opening the window (autostart).
//! - `--mock` (or `MILLIVOLT_MOCK=1`): mock service and animated mock telemetry, with its own
//!   settings and layouts in `%LOCALAPPDATA%\Millivolt\mock\`.

mod alpine;
mod auto_tune;
mod benchmark;
mod components;
mod file_recovery;
mod live;
mod overlay_page;
mod overlay_preview;
mod settings;
mod shell;
mod sidebar;
mod slider;
mod stress;
mod text_field;
mod theme;
mod titlebar;
mod trace;
mod track_record;
mod tuning;
mod view;
mod widgets;

use millivolt_desktop_core::LaunchOptions;
use millivolt_desktop_core::service_bridge::{LiveServiceBridge, ServiceBackend};
use millivolt_desktop_core::storage::DesktopPaths;
use millivolt_shared::{GpuSelector, ServiceRequest, ServiceResponse};
use millivolt_win32::hotkey::is_shift_held;
use millivolt_win32::jump_list::{self, JumpTask};
use millivolt_win32::shell::{MessageKind, message_box};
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
    if args.iter().any(|a| a == "--quit") {
        std::process::exit(request_quit());
    }
    if args.iter().any(|a| a == "--clear-jump-list") {
        std::process::exit(clear_jump_list());
    }

    let paths = DesktopPaths::default_user_dir();
    let _log_guard = init_logging(&paths);
    millivolt_shared::log_privacy::install_panic_log("desktop");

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

    if !options.mock_mode {
        register_jump_list();
    }

    if let Err(err) = shell::run(options, primary) {
        error!(error = %err, "Millivolt terminated with error");
        std::process::exit(1);
    }
}

/// `millivolt.exe --quit`: signal the running instance (if any) and wait briefly for it to exit.
fn request_quit() -> i32 {
    match single_instance::request_quit(SINGLE_INSTANCE_ID) {
        Ok(true) => {
            // Wait (bounded) until the primary instance has released its mutex.
            if single_instance::wait_for_exit(
                SINGLE_INSTANCE_ID,
                // Allow benchmark restoration (45 s) and desktop worker shutdown (5 s).
                std::time::Duration::from_secs(55),
            ) {
                0
            } else {
                eprintln!("Millivolt did not exit within 10 s");
                1
            }
        }
        Ok(false) => 0,
        Err(err) => {
            eprintln!("Millivolt --quit failed: {err}");
            1
        }
    }
}

/// `millivolt.exe --clear-jump-list`: delete Millivolt's custom jump list from the shell store.
/// Runs before logging or single-instance setup so uninstalling never recreates `%LOCALAPPDATA%\Millivolt`.
fn clear_jump_list() -> i32 {
    if let Err(err) = jump_list::delete_user_tasks() {
        eprintln!("Millivolt --clear-jump-list failed: {err}");
        return 1;
    }
    0
}

/// (Re-)register the "Reset GPU to Stock" jump list task for this executable, off the UI thread.
/// Committing replaces the previous list, so an exe moved by an upgrade is picked up next start.
fn register_jump_list() {
    std::thread::spawn(|| {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                error!(error = %err, "jump list: could not resolve millivolt.exe path");
                return;
            }
        };
        let tasks = [JumpTask {
            title: "Reset GPU to Stock",
            arguments: "--reset-to-stock",
            description: "Return the GPU to stock clocks and voltages now",
        }];
        match jump_list::set_user_tasks(&exe, &tasks) {
            Ok(()) => info!("registered the Reset GPU to Stock jump list task"),
            Err(err) => error!(error = %err, "jump list registration failed"),
        }
    });
}

/// `millivolt.exe --reset-to-stock`: returns the process exit code. Release builds have no
/// console, so the outcome is shown in a message box (and echoed to stderr for debug builds).
fn reset_to_stock() -> i32 {
    let bridge = LiveServiceBridge::default_pipe();
    let failure = match bridge.send(ServiceRequest::ResetToStock {
        gpu: GpuSelector::Index(0),
    }) {
        Ok(ServiceResponse::Ok { .. }) => {
            message_box(
                "Millivolt",
                "Your GPU is back at stock clocks and voltages.",
                MessageKind::Info,
            );
            return 0;
        }
        Ok(ServiceResponse::Error { error }) => format!("The reset failed: {error}"),
        Ok(other) => format!("The service gave an unexpected answer: {other:?}"),
        Err(err) => format!(
            "Couldn't reach the Millivolt service, so nothing was changed ({err}). Make sure \
             the Millivolt Hardware Service is running, or reinstall Millivolt."
        ),
    };
    eprintln!("Millivolt reset-to-stock: {failure}");
    message_box("Millivolt — GPU not reset", &failure, MessageKind::Error);
    1
}

fn init_logging(paths: &DesktopPaths) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let _ = paths.ensure_dirs();
    let file_appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("millivolt-desktop.log")
        // Two weeks of daily files; older ones are deleted at start and at each rollover.
        .max_log_files(14)
        .build(paths.logs_dir())
        .ok()?;
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tokio_tungstenite=warn,tungstenite=warn"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(move || {
                    millivolt_shared::log_privacy::LogWriter(non_blocking.clone())
                }),
        )
        .try_init();
    Some(guard)
}
