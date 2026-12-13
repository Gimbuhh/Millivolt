//! Named-pipe connection loop enforcing `Hello` handshake, audit logging, and framing limits.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use millivolt_shared::{
    Clock, FramingError, GpuTuner, PROTOCOL_VERSION, PrivilegedCpuSensorReader, ServiceError,
    ServiceRequest, ServiceResponse, StorageAclVerifier, TdrEventSource, read_frame, write_frame,
};
use millivolt_win32::pipe::{NamedPipeListener, PipeClientIdentity};
use tracing::{info, warn};

use crate::engine::ServiceEngine;

/// Handle a single connected pipe stream (also reusable in unit tests over in-memory streams).
pub fn serve_connection<S, T, C, A, E>(
    stream: &mut S,
    identity: &PipeClientIdentity,
    engine: &Arc<Mutex<ServiceEngine<T, C, A, E>>>,
) where
    S: Read + Write,
    T: GpuTuner,
    C: Clock,
    A: StorageAclVerifier,
    E: TdrEventSource,
{
    serve_connection_inner(stream, identity, engine, None, false);
}

fn serve_connection_inner<S, T, C, A, E>(
    stream: &mut S,
    identity: &PipeClientIdentity,
    engine: &Arc<Mutex<ServiceEngine<T, C, A, E>>>,
    cpu_reader: Option<&Arc<dyn PrivilegedCpuSensorReader>>,
    live_console_check: bool,
) where
    S: Read + Write,
    T: GpuTuner,
    C: Clock,
    A: StorageAclVerifier,
    E: TdrEventSource,
{
    info!(
        client_pid = identity.pid,
        client_session = identity.session_id,
        console_session = identity.is_active_console_session,
        client_image = identity.image_path.as_deref().unwrap_or("<unknown>"),
        "accepted named-pipe connection"
    );

    // First frame MUST be `Hello` with matching `PROTOCOL_VERSION`.
    let first: ServiceRequest = match read_frame(stream) {
        Ok(req) => req,
        Err(e) => {
            warn!(client_pid = identity.pid, error = %e, "failed reading Hello frame");
            let _ = write_frame(
                stream,
                &ServiceResponse::Error {
                    error: framing_to_service_error(&e),
                },
            );
            return;
        }
    };

    match first {
        ServiceRequest::Hello {
            protocol_version,
            client,
        } => {
            if protocol_version != PROTOCOL_VERSION {
                warn!(
                    client_pid = identity.pid,
                    ?client,
                    client_version = protocol_version,
                    server_version = PROTOCOL_VERSION,
                    "protocol version mismatch; closing pipe"
                );
                let _ = write_frame(
                    stream,
                    &ServiceResponse::Error {
                        error: ServiceError::ProtocolVersionMismatch {
                            client: protocol_version,
                            server: PROTOCOL_VERSION,
                        },
                    },
                );
                return;
            }
            let ack = ServiceResponse::HelloAck {
                protocol_version: PROTOCOL_VERSION,
                service_version: env!("CARGO_PKG_VERSION").to_string(),
            };
            if let Err(e) = write_frame(stream, &ack) {
                warn!(client_pid = identity.pid, error = %e, "failed writing HelloAck");
                return;
            }
        }
        other => {
            warn!(
                client_pid = identity.pid,
                ?other,
                "rejected request before Hello handshake"
            );
            let _ = write_frame(
                stream,
                &ServiceResponse::Error {
                    error: ServiceError::HandshakeRequired,
                },
            );
            return;
        }
    }

    // Request/response loop until client closes the pipe or sends a malformed frame.
    loop {
        let req: ServiceRequest = match read_frame(stream) {
            Ok(req) => req,
            Err(FramingError::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                break;
            }
            Err(e) => {
                warn!(client_pid = identity.pid, error = %e, "invalid request frame; closing pipe");
                let _ = write_frame(
                    stream,
                    &ServiceResponse::Error {
                        error: framing_to_service_error(&e),
                    },
                );
                break;
            }
        };

        // Fast-path read-only CPU sensor reads directly without blocking behind slow tuner ops.
        let response = if matches!(req, ServiceRequest::ReadCpuSensors)
            && let Some(reader) = cpu_reader
        {
            ServiceResponse::CpuSensors {
                reading: reader.read_sensors(),
            }
        } else {
            let is_console = if live_console_check {
                millivolt_win32::process::active_console_session_id() == Some(identity.session_id)
            } else {
                identity.is_active_console_session
            };
            match engine.lock() {
                Ok(mut guard) => guard.handle_request(req, is_console),
                Err(_) => ServiceResponse::Error {
                    error: ServiceError::Internal {
                        message: "service engine lock poisoned".into(),
                    },
                },
            }
        };

        if let Err(e) = write_frame(stream, &response) {
            warn!(client_pid = identity.pid, error = %e, "failed writing response frame");
            break;
        }
    }
}

/// Accept connections on `pipe_name` until `shutdown` is set.
pub fn run_pipe_server<T, C, A, E>(
    pipe_name: &str,
    engine: Arc<Mutex<ServiceEngine<T, C, A, E>>>,
    shutdown: Arc<AtomicBool>,
) where
    T: GpuTuner + 'static,
    C: Clock + 'static,
    A: StorageAclVerifier + 'static,
    E: TdrEventSource + 'static,
{
    let mut listener = match NamedPipeListener::new(pipe_name) {
        Ok(l) => l,
        Err(e) => {
            warn!(pipe = pipe_name, error = %e, "failed to initialize named-pipe listener");
            return;
        }
    };

    let cpu_reader = engine.lock().ok().map(|g| g.cpu_reader());
    info!(pipe = pipe_name, "named-pipe server listening");
    while !shutdown.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok(mut conn) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                let identity = conn.identity().clone();
                let engine_ref = Arc::clone(&engine);
                let cpu_ref = cpu_reader.clone();
                // Handle each client on a short-lived worker thread so one slow client
                // cannot stall the accept loop.
                std::thread::spawn(move || {
                    serve_connection_inner(
                        &mut conn,
                        &identity,
                        &engine_ref,
                        cpu_ref.as_ref(),
                        true,
                    );
                });
            }
            Err(e) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                warn!(error = %e, "named-pipe accept error");
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
}

fn framing_to_service_error(err: &FramingError) -> ServiceError {
    ServiceError::Validation {
        message: err.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{
        ClientKind, MockAclVerifier, MockClock, MockTdrEvents, MockTuner, encode_frame,
    };
    use std::io::Cursor;

    struct DuplexBuf {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for DuplexBuf {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for DuplexBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn rejects_non_hello_first_frame_and_version_mismatch() {
        let dir = std::env::temp_dir().join(format!("mv_srv_test_{}", std::process::id()));
        let engine = Arc::new(Mutex::new(
            ServiceEngine::new(
                Arc::new(MockTuner::new()),
                Arc::new(MockClock::new(1000)),
                Arc::new(MockAclVerifier::healthy()),
                Arc::new(MockTdrEvents::new()),
                crate::storage::StateStorage::new(&dir),
            )
            .unwrap(),
        ));
        let ident = PipeClientIdentity {
            pid: 42,
            session_id: 1,
            image_path: Some("test.exe".into()),
            is_active_console_session: true,
        };

        // Case 1: GetState without Hello
        let mut buf = DuplexBuf {
            input: Cursor::new(encode_frame(&ServiceRequest::GetState).unwrap()),
            output: Vec::new(),
        };
        serve_connection(&mut buf, &ident, &engine);
        let resp: ServiceResponse = read_frame(&mut Cursor::new(&buf.output)).unwrap();
        assert!(matches!(
            resp,
            ServiceResponse::Error {
                error: ServiceError::HandshakeRequired
            }
        ));

        // Case 2: Wrong protocol version
        let bad_hello = ServiceRequest::Hello {
            protocol_version: 99,
            client: ClientKind::Cli,
        };
        let mut buf2 = DuplexBuf {
            input: Cursor::new(encode_frame(&bad_hello).unwrap()),
            output: Vec::new(),
        };
        serve_connection(&mut buf2, &ident, &engine);
        let resp2: ServiceResponse = read_frame(&mut Cursor::new(&buf2.output)).unwrap();
        assert!(matches!(
            resp2,
            ServiceResponse::Error {
                error: ServiceError::ProtocolVersionMismatch {
                    client: 99,
                    server: PROTOCOL_VERSION
                }
            }
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
