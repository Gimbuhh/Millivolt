/// Errors produced by `crates/win32`.
#[derive(Debug, thiserror::Error)]
pub enum Win32Error {
    #[error("Win32 API '{api}' failed: {message}")]
    Api { api: &'static str, message: String },
    #[error("service '{service}' is not running (no active PID)")]
    ServiceNotRunning { service: String },
    #[error("pipe server PID mismatch: pipe reported PID {pipe_pid}, SCM reported PID {scm_pid}")]
    ServerPidMismatch { pipe_pid: u32, scm_pid: u32 },
    #[error("process timed out after {timeout_secs}s and was terminated")]
    ProcessTimeout { timeout_secs: u64 },
    #[error("no active interactive console session available")]
    NoActiveConsoleSession,
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}
