//! Anonymous-pipe IPC reader/writer for `millivolt-overlay.exe`.
//!
//! - `stdin`: length-prefixed JSON [`OverlayCommand`] frames from the hub.
//! - `stdout`: length-prefixed JSON [`OverlayEvent`] frames back to the hub.
//! - Hub death closes the write end of `stdin`, causing `read_frame` to return EOF/`BrokenPipe`,
//!   which immediately signals the Win32 wake event so the overlay exits without lingering.

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

use millivolt_shared::{
    FramingError, OVERLAY_PROTOCOL_VERSION, OverlayCommand, OverlayErrorCode, OverlayEvent,
    read_frame, write_frame,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::core::PCWSTR;

/// Messages delivered from the background `stdin` reader thread to the Win32 render loop.
#[derive(Debug)]
pub enum InboundPipeMessage {
    Command(OverlayCommand),
    HubDisconnected,
    ReadError(String),
}

/// Errors occurring during initial `Hello` handshake.
#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error("hub closed pipe before handshake")]
    HubDisconnected,
    #[error("framing error during handshake: {0}")]
    Framing(#[from] FramingError),
    #[error("handshake required: first frame was not Hello")]
    HandshakeRequired,
    #[error("protocol version mismatch: hub={hub}, overlay={overlay}")]
    VersionMismatch { hub: u32, overlay: u32 },
}

/// Perform the mandatory `Hello` -> `HelloAck` handshake over generic `Read`/`Write` streams
/// (testable in-memory without spawning processes).
pub fn perform_handshake<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    overlay_version: &str,
) -> Result<(), HandshakeError> {
    let first: OverlayCommand = match read_frame(reader) {
        Ok(cmd) => cmd,
        Err(FramingError::Io(e))
            if matches!(
                e.kind(),
                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
            ) =>
        {
            return Err(HandshakeError::HubDisconnected);
        }
        Err(e) => return Err(HandshakeError::Framing(e)),
    };

    match first {
        OverlayCommand::Hello { protocol_version } => {
            if protocol_version != OVERLAY_PROTOCOL_VERSION {
                let _ = write_frame(
                    writer,
                    &OverlayEvent::Error {
                        code: OverlayErrorCode::ProtocolVersionMismatch,
                        message: format!(
                            "hub protocol v{protocol_version} != overlay protocol v{OVERLAY_PROTOCOL_VERSION}"
                        ),
                    },
                );
                return Err(HandshakeError::VersionMismatch {
                    hub: protocol_version,
                    overlay: OVERLAY_PROTOCOL_VERSION,
                });
            }
            write_frame(
                writer,
                &OverlayEvent::HelloAck {
                    protocol_version: OVERLAY_PROTOCOL_VERSION,
                    overlay_version: overlay_version.to_string(),
                },
            )?;
            Ok(())
        }
        _ => {
            let _ = write_frame(
                writer,
                &OverlayEvent::Error {
                    code: OverlayErrorCode::HandshakeRequired,
                    message: "first frame on overlay pipe must be Hello".into(),
                },
            );
            Err(HandshakeError::HandshakeRequired)
        }
    }
}

/// Owned Win32 auto-reset event handle used to wake `MsgWaitForMultipleObjectsEx` from the
/// background `stdin` reader thread.
pub struct WakeEvent {
    handle: HANDLE,
}

// SAFETY: Win32 event `HANDLE`s are kernel objects safe to signal (`SetEvent`) across threads.
unsafe impl Send for WakeEvent {}
// SAFETY: `SetEvent` is thread-safe by Win32 contract.
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    pub fn new() -> Result<Self, String> {
        // SAFETY: Creating an unnamed auto-reset event initially non-signaled.
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .map_err(|e| format!("CreateEventW failed: {e}"))?;
        Ok(Self { handle })
    }

    pub fn raw(&self) -> HANDLE {
        self.handle
    }

    pub fn signal(&self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is a valid event handle owned by `Self`.
            unsafe {
                let _ = SetEvent(self.handle);
            }
        }
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` was created by `CreateEventW` and is closed once on drop.
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Background reader draining length-prefixed [`OverlayCommand`]s from `stdin` and waking the UI loop.
pub struct StdinCommandReader {
    rx: Receiver<InboundPipeMessage>,
    _thread: JoinHandle<()>,
}

impl StdinCommandReader {
    /// Spawn a background reader thread on process `stdin`. Signals `wake` on every message or EOF.
    pub fn spawn(wake: std::sync::Arc<WakeEvent>) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<InboundPipeMessage>();
        let thread = thread::Builder::new()
            .name("millivolt-overlay-stdin".into())
            .spawn(move || {
                let stdin = io::stdin();
                let mut reader = stdin.lock();
                loop {
                    match read_frame::<_, OverlayCommand>(&mut reader) {
                        Ok(cmd) => {
                            let is_shutdown = matches!(cmd, OverlayCommand::Shutdown);
                            if tx.send(InboundPipeMessage::Command(cmd)).is_err() {
                                break;
                            }
                            wake.signal();
                            if is_shutdown {
                                break;
                            }
                        }
                        Err(FramingError::Io(e))
                            if matches!(
                                e.kind(),
                                io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe
                            ) =>
                        {
                            let _ = tx.send(InboundPipeMessage::HubDisconnected);
                            wake.signal();
                            break;
                        }
                        Err(e) => {
                            let _ = tx.send(InboundPipeMessage::ReadError(e.to_string()));
                            wake.signal();
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("failed to spawn stdin reader thread: {e}"))?;

        Ok(Self {
            rx,
            _thread: thread,
        })
    }

    pub fn try_recv(&self) -> Option<InboundPipeMessage> {
        self.rx.try_recv().ok()
    }
}

/// Emit a single framed [`OverlayEvent`] to `stdout` (best-effort if hub already closed).
pub fn emit_stdout_event(event: &OverlayEvent) {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    let _ = write_frame(&mut lock, event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn handshake_succeeds_on_matching_protocol_version() {
        let mut input = Vec::new();
        write_frame(
            &mut input,
            &OverlayCommand::Hello {
                protocol_version: OVERLAY_PROTOCOL_VERSION,
            },
        )
        .unwrap();
        let mut out = Vec::new();

        perform_handshake(&mut Cursor::new(input), &mut out, "0.1.0").unwrap();
        let ack: OverlayEvent = read_frame(&mut Cursor::new(out)).unwrap();
        assert_eq!(
            ack,
            OverlayEvent::HelloAck {
                protocol_version: OVERLAY_PROTOCOL_VERSION,
                overlay_version: "0.1.0".into(),
            }
        );
    }

    #[test]
    fn handshake_rejects_mismatched_version_and_emits_error_event() {
        let mut input = Vec::new();
        write_frame(
            &mut input,
            &OverlayCommand::Hello {
                protocol_version: 99,
            },
        )
        .unwrap();
        let mut out = Vec::new();

        let err = perform_handshake(&mut Cursor::new(input), &mut out, "0.1.0").unwrap_err();
        assert!(matches!(
            err,
            HandshakeError::VersionMismatch {
                hub: 99,
                overlay: OVERLAY_PROTOCOL_VERSION
            }
        ));
        let ev: OverlayEvent = read_frame(&mut Cursor::new(out)).unwrap();
        assert!(matches!(
            ev,
            OverlayEvent::Error {
                code: OverlayErrorCode::ProtocolVersionMismatch,
                ..
            }
        ));
    }

    #[test]
    fn handshake_detects_hub_disconnect_eof() {
        let mut out = Vec::new();
        let err =
            perform_handshake(&mut Cursor::new(Vec::<u8>::new()), &mut out, "0.1.0").unwrap_err();
        assert!(matches!(err, HandshakeError::HubDisconnected));
    }
}
