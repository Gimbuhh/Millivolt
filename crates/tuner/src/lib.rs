#![forbid(unsafe_code)]

//! Pinned, SHA-256-verified wrapper around `simple-nvidia-undervolt.exe` (AGENTS.md §5.A, H5, H6).

pub mod active;
pub mod argv;
pub mod runner;
pub mod verify;

pub use active::*;
pub use argv::*;
pub use runner::*;
pub use verify::*;

/// Pinned upstream release version verified in M0 (§9 V-6).
pub const PINNED_TUNER_VERSION: &str = "1.0.10";

/// Verified SHA-256 of `simple-nvidia-undervolt.exe` v1.0.10 (§9 V-6).
pub const PINNED_TUNER_SHA256: &str =
    "9af50e576732e2ad21b3bdf52dcaf0245bfded56c0ac49eb199eb747bf62bb40";

/// Upstream Task Scheduler logon task name for cleanup sweeps (§9 O-1, `Persistence.cs:16`).
pub const UPSTREAM_LOGON_TASK_NAME: &str = "simple-nvidia-undervolt";
