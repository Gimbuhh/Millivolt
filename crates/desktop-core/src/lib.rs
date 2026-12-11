#![forbid(unsafe_code)]

//! UI-agnostic Millivolt desktop backend (§3.B, §8.C).
//!
//! Owns the telemetry hub, the `millivolt-overlay.exe` supervisor, Win32 `RegisterHotKey`
//! hotkeys (H2), the `hw-service` bridge, per-user storage, and the secured `127.0.0.1`
//! WebSocket API. It has no UI dependency: the GPUI desktop app (`apps/desktop`) only renders its
//! state and forwards user actions, and `millivolt-cli` can drive the same pieces headless.
//! Runs strictly as the standard (non-elevated) user (H4).

pub mod core;
pub mod overlay_supervisor;
pub mod service_bridge;
pub mod storage;
pub mod track_record;
pub mod tray_model;
pub mod trend;
pub mod ws_server;

/// Launch options parsed from CLI arguments / environment variables.
#[derive(Clone, Copy, Debug, Default)]
pub struct LaunchOptions {
    pub mock_mode: bool,
    pub start_minimized: bool,
    pub shift_held_at_start: bool,
}
