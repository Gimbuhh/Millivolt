#![forbid(unsafe_code)]

//! Millivolt privileged hardware service (`millivolt-hw-service`).
//!
//! Sole owner of GPU tuning execution, Daily persistence, Safe Mode state machine,
//! and writes to `%ProgramData%\Millivolt\`.

pub mod components;
pub mod cpu_sensors;
pub mod engine;
pub mod frame_capture;
pub mod server;
pub mod storage;
