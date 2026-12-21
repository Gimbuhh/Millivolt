#![forbid(unsafe_code)]

//! Pinned, SHA-256-verified wrapper around `simple-nvidia-undervolt.exe`.

pub mod active;
pub mod argv;
pub mod runner;
pub mod verify;

pub use active::*;
pub use argv::*;
pub use runner::*;
pub use verify::*;

/// Pinned upstream release version, the one the installer bundles. It must match the
/// `simple_nvidia_undervolt` entry in `components-manifest.json`.
pub const PINNED_TUNER_VERSION: &str = "1.0.11";

/// Verified SHA-256 of `simple-nvidia-undervolt.exe` v1.0.11.
pub const PINNED_TUNER_SHA256: &str =
    "f77b9fe089f128002543a89594efff1924826a12c0cc3caa6f831925117c661f";

/// Upstream Task Scheduler logon task name for cleanup sweeps (upstream `Persistence.cs:16`).
pub const UPSTREAM_LOGON_TASK_NAME: &str = "simple-nvidia-undervolt";
