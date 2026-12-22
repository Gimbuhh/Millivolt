//! Control of a named event-tracing (ETW) session another process started.

use windows::Win32::Foundation::{ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND};
use windows::Win32::System::Diagnostics::Etw::{
    CONTROLTRACE_HANDLE, ControlTraceW, EVENT_TRACE_CONTROL, EVENT_TRACE_CONTROL_FLUSH,
    EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_PROPERTIES,
};
use windows::core::PCWSTR;

use crate::{Win32Error, to_wide_str};

/// Windows allows session and log file names of up to 1024 characters each.
const NAME_CHARS: usize = 1024;

#[repr(C)]
struct SessionProperties {
    base: EVENT_TRACE_PROPERTIES,
    session_name: [u16; NAME_CHARS],
    log_file_name: [u16; NAME_CHARS],
}

/// Hand the session's buffered events to its consumer now, instead of when a buffer fills or
/// Windows' own flush (about once a second) comes round. `false` if no such session runs.
pub fn flush_trace_session(name: &str) -> Result<bool, Win32Error> {
    control(name, EVENT_TRACE_CONTROL_FLUSH)
}

/// Stop the session. `false` if no such session runs.
pub fn stop_trace_session(name: &str) -> Result<bool, Win32Error> {
    control(name, EVENT_TRACE_CONTROL_STOP)
}

fn control(name: &str, code: EVENT_TRACE_CONTROL) -> Result<bool, Win32Error> {
    let wide = to_wide_str(name);
    let mut props = Box::new(SessionProperties {
        base: EVENT_TRACE_PROPERTIES::default(),
        session_name: [0; NAME_CHARS],
        log_file_name: [0; NAME_CHARS],
    });
    props.base.Wnode.BufferSize = size_of::<SessionProperties>() as u32;
    props.base.LoggerNameOffset = std::mem::offset_of!(SessionProperties, session_name) as u32;
    props.base.LogFileNameOffset = std::mem::offset_of!(SessionProperties, log_file_name) as u32;
    // SAFETY: `wide` is null-terminated and outlives the call. `props` is one allocation of
    // `Wnode.BufferSize` bytes, and both name offsets point at buffers inside it.
    let rc = unsafe {
        ControlTraceW(
            CONTROLTRACE_HANDLE::default(),
            PCWSTR(wide.as_ptr()),
            (&raw mut *props).cast::<EVENT_TRACE_PROPERTIES>(),
            code,
        )
    };
    match rc {
        ERROR_SUCCESS => Ok(true),
        ERROR_WMI_INSTANCE_NOT_FOUND => Ok(false),
        other => Err(Win32Error::Api {
            api: "ControlTraceW",
            message: format!("Win32 error {}", other.0),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_session_is_reported_as_missing() {
        let name = format!("MillivoltNoSuchSession{}", std::process::id());
        assert!(!flush_trace_session(&name).unwrap());
        assert!(!stop_trace_session(&name).unwrap());
    }
}
