//! Named-pipe wire protocol between user-session clients and `millivolt-hw-service`.
//!
//! Framing: `u32` little-endian length prefix + UTF-8 JSON body; max body 64 KiB; one request -> one response.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

use crate::components::ComponentsOverview;
use crate::telemetry::{CpuSensorReading, GameFrames};
use crate::types::{
    ApplyMode, ClientKind, ComponentId, GpuSelector, ReferenceCurveDocument, ServiceState,
    TunerApplyResult, TunerStatus, TuningProfile,
};

/// v2 (M5): asynchronous Component Manager requests (`InstallComponent` returns
/// `ComponentOperationStarted`), `RollbackComponent`, `RefreshComponentManifest`, and
/// `ServiceState::component_activity`.
/// v3 (M6): `VerifyActiveTuning` (→ `TuningVerified`), `ServiceState::last_driver_reset_unix_s`
/// and `ServiceState::previous_boot_clean` for the benchmark engine's crash detection.
/// v4 (1.0.1): `RemoveComponent`, `ComponentOperation::Remove` and `InstallPhase::Removing`.
/// v5 (1.1.0): `InstallCpuSensors`, `ComponentOperation::InstallCpuSensors` and
/// `ComponentsOverview::cpu_sensors_after_restart`.
/// v6 (1.1.0): GetReferenceCurve reads the stored curve without recapturing it.
/// v7 (1.2.0): typed AdaptiveV1 requests and active profiles.
/// v8 (1.3.0): `ReadGameFrames` for games on a virtual display.
/// v9 (1.3.1): `DismissFileRecovery` and `ServiceState::file_recovery`.
pub const PROTOCOL_VERSION: u32 = 9;
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const PIPE_NAME: &str = r"\\.\pipe\Millivolt.Service";
pub const SERVICE_NAME: &str = "MillivoltHwService";
pub const SERVICE_DISPLAY_NAME: &str = "Millivolt Hardware Service";

/// Request envelope sent by clients over `\\.\pipe\Millivolt.Service` (strictly typed).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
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
    /// Apply `profile` only if the service's `tuning_revision` still equals `expected_revision`.
    ApplyProfileIfRevision {
        profile: Box<TuningProfile>,
        mode: ApplyMode,
        expected_revision: u64,
    },
    /// Reset `gpu` to Stock only if the service's `tuning_revision` still equals
    /// `expected_revision`.
    ResetToStockIfRevision {
        gpu: GpuSelector,
        expected_revision: u64,
    },
    CaptureReferenceCurve {
        gpu: GpuSelector,
    },
    GetReferenceCurve {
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
    // Milestone 5: vetted Component Manager. Only typed IDs cross the boundary:
    // URLs, hashes and versions always come from the signed manifest inside the service.
    GetComponentStatuses,
    /// Starts installing the manifest-pinned version on a worker thread; progress is reported via
    /// `ServiceState::component_activity` and `GetComponentStatuses`.
    InstallComponent {
        component: ComponentId,
    },
    /// Restores the kept previous version of a component.
    RollbackComponent {
        component: ComponentId,
    },
    /// Uninstalls an optional component (`ComponentId::removable`) on a worker thread, like
    /// `InstallComponent`. Removing the PawnIO driver removes the PawnIO modules first.
    RemoveComponent {
        component: ComponentId,
    },
    /// Installs PawnIO CPU sensors in one go: the PawnIO driver (when it is missing or not
    /// working), then the PawnIO modules. When the driver's setup asks for a restart, the modules
    /// install at the service's first check after it (`cpu_sensors_after_restart`). An empty
    /// struct variant, so `deny_unknown_fields` rejects any extra key (a unit variant wouldn't).
    InstallCpuSensors {},
    /// Fetches the latest signed manifest from Millivolt's GitHub Releases.
    RefreshComponentManifest,
    /// Turns automatic installation of vetted tuner / PawnIO-module updates on or off
    /// (→ `ComponentStatuses`).
    SetAutoUpdate {
        enabled: bool,
    },
    // Milestone 6: benchmark engine.
    /// Reads the live curve (`status`) and compares it with what the service applied for the
    /// current `active_tuning` (→ `TuningVerified`). A mismatch sets `ApplyMismatch`.
    VerifyActiveTuning {
        gpu: GpuSelector,
    },
    /// Frames of the game `pid` since the last request on this connection (→ `GameFrames`), for a
    /// game on a virtual display, where the PresentMon Service has none. The first request starts
    /// the service's frame capture. It ends when the connection closes or asks for another game.
    ReadGameFrames {
        pid: u32,
    },
    /// The user has read what was restored or lost (`ServiceState::file_recovery`), so it is
    /// forgotten. An empty struct variant, like `InstallCpuSensors`.
    DismissFileRecovery {},
}

impl ServiceRequest {
    /// Returns true if this request mutates hardware or service state and therefore requires
    /// the client to be in the active interactive console session.
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            Self::ApplyProfile { .. }
                | Self::ApplyProfileIfRevision { .. }
                | Self::ResetToStock { .. }
                | Self::ResetToStockIfRevision { .. }
                | Self::CaptureReferenceCurve { .. }
                | Self::SkipNextAutoApply
                | Self::SetAutoApply { .. }
                | Self::EnterSafeMode
                | Self::ClearSafeMode
                | Self::InstallComponent { .. }
                | Self::RollbackComponent { .. }
                | Self::RemoveComponent { .. }
                | Self::InstallCpuSensors {}
                | Self::RefreshComponentManifest
                | Self::SetAutoUpdate { .. }
                | Self::VerifyActiveTuning { .. }
                | Self::ReadGameFrames { .. }
                | Self::DismissFileRecovery {}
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
    GameFrames {
        frames: GameFrames,
    },
    ComponentStatuses {
        overview: Box<ComponentsOverview>,
    },
    ComponentOperationStarted {
        overview: Box<ComponentsOverview>,
    },
    /// Result of `VerifyActiveTuning`: whether the GPU still carries the recorded tuning.
    TuningVerified {
        matched: bool,
        detail: Option<String>,
        state: Box<ServiceState>,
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
    #[error("another component operation is already running")]
    ComponentBusy,
    #[error("component {component:?} is installed by the desktop app, not by hw-service")]
    ComponentNotServiceManaged { component: ComponentId },
    #[error("component operation failed: {message}")]
    ComponentFailed { message: String },
    #[error("tuning changed since revision {expected} (current revision is {current})")]
    StaleTuningRevision { expected: u64, current: u64 },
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
    fn component_requests_are_mutating_and_carry_only_typed_ids() {
        let install = ServiceRequest::InstallComponent {
            component: ComponentId::PawnIoDriver,
        };
        assert!(install.is_mutating());
        assert!(ServiceRequest::RefreshComponentManifest.is_mutating());
        assert!(ServiceRequest::InstallCpuSensors {}.is_mutating());
        assert!(ServiceRequest::SetAutoUpdate { enabled: false }.is_mutating());
        assert!(
            ServiceRequest::RemoveComponent {
                component: ComponentId::PawnIoDriver
            }
            .is_mutating()
        );
        assert!(!ServiceRequest::GetComponentStatuses.is_mutating());
        let mut buf = Vec::new();
        write_frame(&mut buf, &install).unwrap();
        let decoded: ServiceRequest = read_frame(&mut Cursor::new(&buf)).unwrap();
        assert_eq!(decoded, install);

        // A URL smuggled next to the typed id is rejected by the decoder.
        let bad = br#"{"op":"install_component","component":"pawn_io_driver","url":"https://evil.com/x.exe"}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        assert!(read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).is_err());

        // Remove carries the typed id only, too: no uninstall command or path.
        let bad =
            br#"{"op":"remove_component","component":"pawn_io_driver","command":"uninstall.exe"}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        assert!(read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).is_err());

        // Installing CPU sensors takes no arguments at all.
        let bad = br#"{"op":"install_cpu_sensors","component":"pawn_io_driver"}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        assert!(read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).is_err());
    }

    #[test]
    fn a_full_frame_response_fits_and_the_request_carries_only_a_process_id() {
        use crate::telemetry::{FrameCaptureState, FrameSample, GraphicsApi, MAX_GAME_FRAMES};
        let sample = FrameSample {
            t_ms: 1.0 / 3.0 * 1e10,
            frametime_ms: 1.0 / 3.0,
        };
        let full = ServiceResponse::GameFrames {
            frames: GameFrames {
                state: FrameCaptureState::Running,
                graphics_api: GraphicsApi::Dxgi,
                samples: vec![sample; MAX_GAME_FRAMES],
            },
        };
        assert!(encode_frame(&full).is_ok());

        // It starts a process, so it needs the console session like every other change.
        assert!(ServiceRequest::ReadGameFrames { pid: 1 }.is_mutating());
        let bad = br#"{"op":"read_game_frames","pid":1,"args":"--output_file x"}"#;
        let mut frame = (bad.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(bad);
        assert!(read_frame::<_, ServiceRequest>(&mut Cursor::new(frame)).is_err());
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
