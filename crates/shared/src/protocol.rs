//! Named-pipe wire protocol between user-session clients and `millivolt-hw-service` (AGENTS.md §6, §7.A).
//!
//! Framing: `u32` little-endian length prefix + UTF-8 JSON body; max body 64 KiB; one request -> one response.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

use crate::telemetry::CpuSensorReading;
use crate::types::{
    ApplyMode, ClientKind, ComponentId, GpuSelector, ReferenceCurveDocument, ServiceState,
    TunerApplyResult, TunerStatus, TuningProfile,
};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const PIPE_NAME: &str = r"\\.\pipe\Millivolt.Service";
pub const SERVICE_NAME: &str = "MillivoltHwService";
pub const SERVICE_DISPLAY_NAME: &str = "Millivolt Hardware Service";

/// Request envelope sent by clients over `\\.\pipe\Millivolt.Service` (H5: strictly typed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ServiceRequest {
    Hello {
        protocol_version: u32,
        client: ClientKind,
    },
    GetState,
    ApplyProfile {
        profile: TuningProfile,
        mode: ApplyMode,
    },
    ResetToStock {
        gpu: GpuSelector,
    },
    CaptureReferenceCurve {
        gpu: GpuSelector,
    },
    GetTunerStatus {
        gpu: GpuSelector,
    },
    SkipNextAutoApply,
    SetAutoApply {
        enabled: bool,
        logon_delay_s: u32,
        on_resume: bool,
    },
    EnterSafeMode,
    ClearSafeMode,
    // Milestone 2: privileged CPU sensors via PawnIO.
    ReadCpuSensors,
    // Reserved for Milestone 5 (return ServiceError::NotImplemented until M5).
    GetComponentStatuses,
    InstallComponent {
        component: ComponentId,
    },
}

impl ServiceRequest {
    /// Returns true if this request mutates hardware or service state and therefore requires
    /// the client to be in the active interactive console session (AGENTS.md §7.A).
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::ApplyProfile { .. }
                | Self::ResetToStock { .. }
                | Self::CaptureReferenceCurve { .. }
                | Self::SkipNextAutoApply
                | Self::SetAutoApply { .. }
                | Self::EnterSafeMode
                | Self::ClearSafeMode
                | Self::InstallComponent { .. }
        )
    }
}

/// Response envelope returned by `millivolt-hw-service`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServiceResponse {
    HelloAck {
        protocol_version: u32,
        service_version: String,
    },
    State {
        state: Box<ServiceState>,
    },
    ApplyResult {
        result: Box<TunerApplyResult>,
        state: Box<ServiceState>,
    },
    TunerStatus {
        status: Box<TunerStatus>,
    },
    ReferenceCurve {
        curve: Box<ReferenceCurveDocument>,
    },
    CpuSensors {
        reading: CpuSensorReading,
    },
    Ok {
        state: Box<ServiceState>,
    },
    Error {
        error: ServiceError,
    },
}

/// Typed error returned over the pipe (no raw stack traces or arbitrary shell strings).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ServiceError {
    #[error("protocol handshake required before sending requests")]
    HandshakeRequired,
    #[error("protocol version mismatch: client={client}, server={server}")]
    ProtocolVersionMismatch { client: u32, server: u32 },
    #[error("unauthorized session: mutating requests require the active console session")]
    UnauthorizedSession,
    #[error("validation error: {message}")]
    Validation { message: String },
    #[error("protected storage is insecure: {reason}")]
    StorageInsecure { reason: String },
    #[error("tuner binary failed integrity verification: {reason}")]
    TunerIntegrityFailed { reason: String },
    #[error("reference curve capture refused while a non-stock profile is active")]
    ReferenceCaptureRequiresStock,
    #[error("active curve read-back did not match applied tuning: {detail}")]
    ApplyMismatch { detail: String },
    #[error("safe mode is active; clear safe mode before applying profiles")]
    SafeModeActive,
    #[error("tuner execution failed: {message}")]
    TunerFailed { message: String },
    #[error("state persistence error: {message}")]
    Persistence { message: String },
    #[error("request not implemented in this milestone: {feature}")]
    NotImplemented { feature: String },
    #[error("internal error: {message}")]
    Internal { message: String },
}

/// Low-level framing errors for length-prefixed JSON frames.
#[derive(Debug, thiserror::Error)]
pub enum FramingError {
    #[error("frame size {size} exceeds maximum {max} bytes")]
    FrameTooLarge { size: usize, max: usize },
    #[error("empty frame (0 bytes)")]
    EmptyFrame,
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json codec error: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, FramingError> {
    let body = serde_json::to_vec(value)?;
    if body.is_empty() {
        return Err(FramingError::EmptyFrame);
    }
    if body.len() > MAX_FRAME_BYTES {
        return Err(FramingError::FrameTooLarge {
            size: body.len(),
            max: MAX_FRAME_BYTES,
        });
    }
    let len = body.len() as u32;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn decode_frame<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, FramingError> {
    if bytes.len() < 4 {
        return Err(FramingError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "truncated frame header",
        )));
    }
    let len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 {
        return Err(FramingError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FramingError::FrameTooLarge {
            size: len,
            max: MAX_FRAME_BYTES,
        });
    }
    if bytes.len() < 4 + len {
        return Err(FramingError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "truncated frame payload",
        )));
    }
    let value = serde_json::from_slice(&bytes[4..4 + len])?;
    Ok(value)
}

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), FramingError> {
    let frame = encode_frame(value)?;
    writer.write_all(&frame)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
) -> Result<T, FramingError> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header)?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 {
        return Err(FramingError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FramingError::FrameTooLarge {
            size: len,
            max: MAX_FRAME_BYTES,
        });
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let value = serde_json::from_slice(&body)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trips_request_and_response() {
        let req = ServiceRequest::Hello {
            protocol_version: PROTOCOL_VERSION,
            client: ClientKind::Cli,
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &req).unwrap();
        let decoded: ServiceRequest = read_frame(&mut Cursor::new(&buf)).unwrap();
        assert_eq!(req, decoded);
    }

    #[test]
    fn rejects_oversized_frame_header() {
        let oversized = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes();
        let err = read_frame::<_, ServiceRequest>(&mut Cursor::new(oversized)).unwrap_err();
        assert!(matches!(err, FramingError::FrameTooLarge { .. }));
    }

    #[test]
    fn rejects_zero_length_frame() {
        let zero = 0u32.to_le_bytes();
        let err = read_frame::<_, ServiceRequest>(&mut Cursor::new(zero)).unwrap_err();
        assert!(matches!(err, FramingError::EmptyFrame));
    }

    #[test]
    fn rejects_unknown_request_variant() {
        let bad = br#"{"op":"exec_shell","cmd":"whoami"}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        let err = read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).unwrap_err();
        assert!(matches!(err, FramingError::Json(_)));
    }

    #[test]
    fn rejects_unknown_field_in_tuning_profile() {
        let bad = br#"{"op":"apply_profile","mode":"session","profile":{"id":"p1","name":"P1","curve":{"kind":"stock"},"extra_cli":"--evil"}}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        let err = read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).unwrap_err();
        assert!(matches!(err, FramingError::Json(_)));
    }
}
