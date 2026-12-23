//! Thin safe wrappers over Win32 APIs (DACLs, named pipes, SCM, Session 0 / retargeted-SYSTEM
//! process launch, Event Log TDR subscription, display-adapter reload notifications, and Windows
//! service lifecycle).
//!
//! Every `unsafe` block carries an explicit `// SAFETY:` comment.

pub mod acl;
pub mod authenticode;
pub mod autostart;
pub mod bench_window;
pub mod display_reload;
pub mod dwm;
pub mod error;
pub mod etw;
pub mod file_dialog;
pub mod hotkey;
pub mod http;
pub mod job;
pub mod jump_list;
pub mod monitor;
pub mod nvapi;
pub mod nvml;
pub mod pawnio;
pub mod pdh;
pub mod pipe;
pub mod power;
pub mod process;
pub mod registry;
pub mod service;
pub mod shell;
pub mod single_instance;
pub mod tdr;
pub mod time;
pub mod tray_menu;
pub mod window;

pub use error::Win32Error;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

pub(crate) fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn to_wide_str(s: &str) -> Vec<u16> {
    to_wide_null(OsStr::new(s))
}
