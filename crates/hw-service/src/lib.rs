#![forbid(unsafe_code)]

//! Millivolt privileged hardware service (`millivolt-hw-service`).
//!
//! Sole owner of GPU tuning execution, Daily persistence, Safe Mode state machine,
//! and writes to `%ProgramData%\Millivolt\` (AGENTS.md §3.C, §5, §7).

pub mod components;
pub mod cpu_sensors;
pub mod engine;
pub mod server;
pub mod storage;
