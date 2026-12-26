//! Secured loopback-only WebSocket API server (`127.0.0.1:0`, typed allowlisted actions only).
//!
//! Security guarantees:
//! - Binds `127.0.0.1:0` (loopback ephemeral port only).
//! - Rejects ANY upgrade request carrying an `Origin` header (`403 Forbidden`).
//! - Requires `Authorization: Bearer <token>` verified via constant-time compare (`401 Unauthorized`).
//! - 256-bit CSPRNG token regenerated every startup and written to `%LOCALAPPDATA%\Millivolt\api.json`
//!   (never logged).
//! - 64 KiB max frame/message size (`WS_MAX_MESSAGE_BYTES`) enforced at the WS transport layer.
//! - Per-connection token-bucket rate limiter.
//! - Strictly allowlisted typed actions only (`WsClientMessage`, `deny_unknown_fields`).
//!
//! Replies (`ack`, `error`, `profile_list`) come in request order; `state_sync` is pushed at
//! connect and whenever it changes, `telemetry` only after `subscribe_telemetry`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use millivolt_shared::{
    GpuSelector, WS_API_PROTOCOL_VERSION, WS_MAX_MESSAGE_BYTES, WsApiFile, WsClientMessage,
    WsErrorCode, WsFavorite, WsServerMessage,
};
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_tungstenite::accept_hdr_async_with_config;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tracing::{debug, info, warn};

use crate::core::{AppCore, CoreEvent, StateSyncSummary};

const RATE_LIMIT_BURST: f64 = 30.0;
const RATE_LIMIT_PER_SEC: f64 = 15.0;
/// Cap pushed WebSocket telemetry at ~1 Hz (950 ms tolerates slight timer jitter on 2 Hz / 4 Hz
/// hub loops so Stream Deck keys and dials tick smoothly once per second instead of 2–4×/s).
const TELEMETRY_PUSH_INTERVAL: Duration = Duration::from_millis(950);

fn should_push_telemetry(last_sent: Option<Instant>, now: Instant) -> bool {
    last_sent.is_none_or(|prev| now.saturating_duration_since(prev) >= TELEMETRY_PUSH_INTERVAL)
}

/// Running loopback WebSocket server handle. Dropping or calling `shutdown` stops the server and
/// removes `api.json`.
pub struct WsServerHandle {
    pub addr: SocketAddr,
    #[cfg(test)]
    token: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
    core: Arc<AppCore>,
}

impl WsServerHandle {
    #[cfg(test)]
    pub(crate) fn token_for_test(&self) -> &str {
        &self.token
    }

    pub fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.core.paths().remove_api_file();
    }
}

impl Drop for WsServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.core.paths().remove_api_file();
    }
}

/// Generate a fresh 256-bit cryptographically random lowercase hex bearer token (64 chars).
pub fn generate_bearer_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("CSPRNG failure: {e}"))?;
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

/// Constant-time verification of `Authorization: Bearer <token>`.
pub fn verify_bearer_header(header_value: &str, expected_token: &str) -> bool {
    let Some(provided) = header_value.strip_prefix("Bearer ") else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected_token.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    bool::from(a.ct_eq(b))
}

/// Bind `127.0.0.1:0`, publish `api.json`, and spawn the WebSocket accept loop on Tokio.
pub async fn start_ws_server(core: Arc<AppCore>) -> Result<WsServerHandle> {
    let token = generate_bearer_token()?;
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("failed binding loopback WebSocket listener on 127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    core.set_ws_port(addr.port());
    let api_file = WsApiFile {
        port: addr.port(),
        token: token.clone(),
        pid: std::process::id(),
        protocol_version: WS_API_PROTOCOL_VERSION,
    };
    core.paths().write_api_file(&api_file)?;
    // NEVER log the bearer token.
    info!(
        port = addr.port(),
        "Loopback WebSocket API listening on 127.0.0.1"
    );

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
    let token_arc = Arc::new(token.clone());
    let connections = Arc::new(tokio::sync::Semaphore::new(16));
    let core_accept = Arc::clone(&core);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    break;
                }
                accept_res = listener.accept() => {
                    match accept_res {
                        Ok((stream, peer)) => {
                            let Ok(permit) = connections.clone().try_acquire_owned() else {continue};
                            let core_conn = Arc::clone(&core_accept);
                            let expected = Arc::clone(&token_arc);
                            tokio::spawn(async move {
                                let _permit = permit;
                                handle_connection(stream, peer, core_conn, expected).await;
                            });
                        }
                        Err(err) => {
                            warn!(error = %err, "WS accept error");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
    });

    Ok(WsServerHandle {
        addr,
        #[cfg(test)]
        token,
        shutdown_tx: Some(shutdown_tx),
        core,
    })
}

async fn handle_connection(
    stream: TcpStream,
    peer: SocketAddr,
    core: Arc<AppCore>,
    expected_token: Arc<String>,
) {
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(WS_MAX_MESSAGE_BYTES);
    cfg.max_frame_size = Some(WS_MAX_MESSAGE_BYTES);

    let handshake = accept_hdr_async_with_config(
        stream,
        |req: &Request, response: Response| -> std::result::Result<Response, ErrorResponse> {
            // Reject ANY handshake carrying an Origin header (blocks cross-site browser access).
            if req.headers().contains_key(header::ORIGIN) {
                return Err(http_error(
                    StatusCode::FORBIDDEN,
                    "Origin header is forbidden on Millivolt loopback API",
                ));
            }

            // Require Authorization: Bearer <token> via constant-time compare.
            let auth_ok = req
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|raw| verify_bearer_header(raw, &expected_token));

            if !auth_ok {
                return Err(http_error(
                    StatusCode::UNAUTHORIZED,
                    "Missing or invalid Bearer token",
                ));
            }

            Ok(response)
        },
        Some(cfg),
    );
    let Ok(ws_res) = tokio::time::timeout(Duration::from_secs(5), handshake).await else {
        return;
    };

    let mut ws = match ws_res {
        Ok(ws) => ws,
        Err(err) => {
            debug!(%peer, error = %err, "WS handshake rejected");
            return;
        }
    };

    adjust_clients(&core, 1).await;
    let mut events_rx = core.subscribe();
    let mut subscribed_telemetry = false;
    let mut last_telemetry_sent: Option<Instant> = None;
    let mut limiter = TokenBucket::new(RATE_LIMIT_BURST, RATE_LIMIT_PER_SEC);

    // Push immediate StateSync upon authenticated connection; later ones only when they differ.
    let mut last_sync = summary_to_ws_msg(core.state_sync_summary());
    if send_json(&mut ws, &last_sync).await.is_err() {
        adjust_clients(&core, -1).await;
        return;
    }

    loop {
        tokio::select! {
            incoming = ws.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > WS_MAX_MESSAGE_BYTES {
                            let _ = send_json(&mut ws, &WsServerMessage::Error {
                                code: WsErrorCode::InvalidMessage,
                                message: "message exceeds 64 KiB limit".into(),
                            }).await;
                            let _ = ws.close(None).await;
                            break;
                        }
                        if !limiter.allow() {
                            let _ = send_json(&mut ws, &WsServerMessage::Error {
                                code: WsErrorCode::RateLimited,
                                message: "per-connection rate limit exceeded".into(),
                            }).await;
                            continue;
                        }
                        let was_subscribed = subscribed_telemetry;
                        let reply =
                            dispatch_ws_text(&core, text.to_string(), &mut subscribed_telemetry)
                                .await;
                        if subscribed_telemetry && !was_subscribed {
                            last_telemetry_sent = None;
                        }
                        if send_json(&mut ws, &reply).await.is_err() {
                            break;
                        }
                        // Discard events queued during the operation and publish one fresh snapshot.
                        events_rx = core.subscribe();
                        let sync = summary_to_ws_msg(core.state_sync_summary());
                        if sync != last_sync {
                            last_sync = sync;
                            if send_json(&mut ws, &last_sync).await.is_err() {break;}
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        let _ = send_json(&mut ws, &WsServerMessage::Error {
                            code: WsErrorCode::InvalidMessage,
                            message: "binary frames are not supported; send UTF-8 JSON".into(),
                        }).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ws.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(err)) => {
                        debug!(%peer, error = %err, "WS connection closed with error");
                        break;
                    }
                    Some(Ok(Message::Frame(_))) => {}
                }
            }
            ev = events_rx.recv() => {
                match ev {
                    Ok(CoreEvent::StateChanged(_)) => {
                        let sync = summary_to_ws_msg(core.state_sync_summary());
                        if sync != last_sync {
                            last_sync = sync;
                            if send_json(&mut ws, &last_sync).await.is_err() {
                                break;
                            }
                        }
                    }
                    // Capture progress (waiting, recording, elapsed) is part of the state. A
                    // client that fell behind may have missed a state change: send the current
                    // state, so a profile switch is never left unconfirmed.
                    Ok(CoreEvent::BenchChanged)
                    | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let sync = summary_to_ws_msg(core.state_sync_summary());
                        if sync != last_sync {
                            last_sync = sync;
                            if send_json(&mut ws, &last_sync).await.is_err() {
                                break;
                            }
                        }
                    }
                    Ok(CoreEvent::Telemetry(snap)) => {
                        let now = Instant::now();
                        if subscribed_telemetry && should_push_telemetry(last_telemetry_sent, now) {
                            last_telemetry_sent = Some(now);
                            if send_json(&mut ws, &WsServerMessage::Telemetry { snapshot: snap })
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    Ok(CoreEvent::ActionFailed(_) | CoreEvent::PresentModeChanged(_) | CoreEvent::ComponentsChanged) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }

    adjust_clients(&core, -1).await;
}

/// Counts a client in or out. That also checks Stream Deck's install (the registry and its
/// files), so it runs on a blocking thread, never on the network tasks.
async fn adjust_clients(core: &Arc<AppCore>, delta: isize) {
    let core = Arc::clone(core);
    let _ = tokio::task::spawn_blocking(move || core.adjust_ws_clients(delta)).await;
}

async fn dispatch_ws_text(
    core: &Arc<AppCore>,
    text: String,
    subscribed_telemetry: &mut bool,
) -> WsServerMessage {
    let msg: WsClientMessage = match serde_json::from_str(&text) {
        Ok(m) => m,
        Err(err) => {
            let code = if err.to_string().contains("unknown variant") {
                WsErrorCode::UnknownAction
            } else {
                WsErrorCode::InvalidMessage
            };
            return WsServerMessage::Error {
                code,
                message: format!("invalid request: {err}"),
            };
        }
    };

    if let WsClientMessage::SubscribeTelemetry { enabled } = msg {
        *subscribed_telemetry = enabled;
        return WsServerMessage::Ack {
            action: "subscribe_telemetry".into(),
            ok: true,
        };
    }

    let core = Arc::clone(core);
    match tokio::task::spawn_blocking(move || dispatch_ws_blocking(&core, msg)).await {
        Ok(reply) => reply,
        Err(err) => WsServerMessage::Error {
            code: WsErrorCode::ActionFailed,
            message: format!("internal task failure: {err}"),
        },
    }
}

fn dispatch_ws_blocking(core: &Arc<AppCore>, msg: WsClientMessage) -> WsServerMessage {
    match msg {
        WsClientMessage::ToggleOverlay {} | WsClientMessage::CycleOverlayMode { .. }
            if core.tuning_only() =>
        {
            WsServerMessage::Error {
                code: WsErrorCode::ActionFailed,
                message: "Tuning only is on.".into(),
            }
        }
        WsClientMessage::SubscribeTelemetry { .. } => WsServerMessage::Ack {
            action: "subscribe_telemetry".into(),
            ok: true,
        },
        WsClientMessage::ApplyProfile { profile_id } => {
            match core.apply_profile_by_id_for_ws(&profile_id) {
                Ok(_) => WsServerMessage::Ack {
                    action: "apply_profile".into(),
                    ok: true,
                },
                Err(err) => WsServerMessage::Error {
                    code: match err {
                        millivolt_shared::ServiceError::Validation { .. }
                            if core.profile_for_apply(&profile_id).is_none() =>
                        {
                            WsErrorCode::UnknownProfile
                        }
                        _ => WsErrorCode::ActionFailed,
                    },
                    message: err.to_string(),
                },
            }
        }
        WsClientMessage::ResetToStock {} => match core.reset_to_stock_for_ws(GpuSelector::Index(0))
        {
            Ok(_) => WsServerMessage::Ack {
                action: "reset_to_stock".into(),
                ok: true,
            },
            Err(err) => WsServerMessage::Error {
                code: WsErrorCode::ActionFailed,
                message: err.to_string(),
            },
        },
        WsClientMessage::ToggleOverlay {} => {
            core.toggle_overlay();
            WsServerMessage::Ack {
                action: "toggle_overlay".into(),
                ok: true,
            }
        }
        WsClientMessage::CycleOverlayMode { skip } => {
            core.cycle_overlay_mode(skip);
            WsServerMessage::Ack {
                action: "cycle_overlay_mode".into(),
                ok: true,
            }
        }
        WsClientMessage::CycleOverlayPreset {} => {
            core.cycle_overlay_preset();
            WsServerMessage::Ack {
                action: "cycle_overlay_preset".into(),
                ok: true,
            }
        }
        WsClientMessage::StartBenchmarkCapture {} => WsServerMessage::Ack {
            action: "start_benchmark_capture".into(),
            ok: core.start_benchmark_capture(),
        },
        WsClientMessage::StopBenchmarkCapture {} => WsServerMessage::Ack {
            action: "stop_benchmark_capture".into(),
            ok: core.stop_benchmark_capture(),
        },
        WsClientMessage::ToggleBenchmarkCapture {} => WsServerMessage::Ack {
            action: "toggle_benchmark_capture".into(),
            ok: core.toggle_benchmark_capture(),
        },
        WsClientMessage::ListProfiles {} => WsServerMessage::ProfileList {
            groups: core.ws_profile_groups(),
        },
    }
}

fn summary_to_ws_msg(summary: StateSyncSummary) -> WsServerMessage {
    WsServerMessage::StateSync {
        tuning_only: summary.tuning_only,
        overlay_visible: summary.overlay_visible,
        active_overlay_preset_id: summary.active_overlay_preset_id,
        active_profile: summary.active_profile,
        profile_known: summary.profile_known,
        capture_active: summary.capture_active,
        safety: summary.safety,
        overlay_visibility_mode: summary.overlay_visibility_mode,
        active_overlay_preset_name: summary.active_overlay_preset_name,
        active_profile_label: summary.active_profile_label,
        favorites: summary
            .favorites
            .into_iter()
            .map(|f| WsFavorite {
                slot: f.slot,
                profile_id: f.profile_id,
                label: f.label,
            })
            .collect(),
        capture: summary.capture,
        capture_result: summary.capture_result,
        stress_active: summary.stress_active,
        profiles_rev: summary.profiles_rev,
    }
}

async fn send_json(
    ws: &mut tokio_tungstenite::WebSocketStream<TcpStream>,
    msg: &WsServerMessage,
) -> Result<()> {
    let text = serde_json::to_string(msg)?;
    ws.send(Message::Text(text.into())).await?;
    Ok(())
}

fn http_error(status: StatusCode, body: &'static str) -> ErrorResponse {
    let mut resp = ErrorResponse::new(Some(body.to_string()));
    *resp.status_mut() = status;
    resp
}

struct TokenBucket {
    capacity: f64,
    tokens: f64,
    refill_per_sec: f64,
    last: Instant,
}

impl TokenBucket {
    fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self {
            capacity,
            tokens: capacity,
            refill_per_sec,
            last: Instant::now(),
        }
    }

    fn allow(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::AppCoreConfig;
    use crate::storage::DesktopPaths;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    async fn spawn_test_server(tag: &str) -> (WsServerHandle, Arc<AppCore>, std::path::PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("millivolt-ws-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = AppCore::new(AppCoreConfig::headless_test(DesktopPaths::from_root(
            dir.clone(),
        )));
        let handle = start_ws_server(Arc::clone(&core)).await.unwrap();
        (handle, core, dir)
    }

    fn ws_request(addr: SocketAddr, token: Option<&str>, origin: Option<&str>) -> Request {
        let mut req = format!("ws://{addr}/").into_client_request().unwrap();
        if let Some(tok) = token {
            req.headers_mut().insert(
                header::AUTHORIZATION,
                format!("Bearer {tok}").parse().unwrap(),
            );
        }
        if let Some(orig) = origin {
            req.headers_mut()
                .insert(header::ORIGIN, orig.parse().unwrap());
        }
        req
    }

    #[tokio::test]
    async fn rejects_any_origin_header_even_with_valid_token() {
        let (handle, _core, dir) = spawn_test_server("origin").await;
        for origin in ["http://localhost:1420", "https://evil.example", "null"] {
            let req = ws_request(handle.addr, Some(handle.token_for_test()), Some(origin));
            let err = connect_async(req).await.unwrap_err();
            match err {
                tokio_tungstenite::tungstenite::Error::Http(resp) => {
                    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
                }
                other => panic!("expected HTTP 403 for Origin={origin}, got {other:?}"),
            }
        }
        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_missing_and_invalid_tokens() {
        let (handle, _core, dir) = spawn_test_server("auth").await;

        // Missing Authorization header
        let err_missing = connect_async(ws_request(handle.addr, None, None))
            .await
            .unwrap_err();
        assert!(matches!(
            err_missing,
            tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status() == StatusCode::UNAUTHORIZED
        ));

        // Wrong token
        let err_wrong = connect_async(ws_request(handle.addr, Some("0".repeat(64).as_str()), None))
            .await
            .unwrap_err();
        assert!(matches!(
            err_wrong,
            tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status() == StatusCode::UNAUTHORIZED
        ));

        // Wrong auth scheme (Basic instead of Bearer)
        let mut bad_scheme = format!("ws://{}/", handle.addr)
            .into_client_request()
            .unwrap();
        bad_scheme.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Basic {}", handle.token_for_test())
                .parse()
                .unwrap(),
        );
        let err_scheme = connect_async(bad_scheme).await.unwrap_err();
        assert!(matches!(
            err_scheme,
            tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status() == StatusCode::UNAUTHORIZED
        ));

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_oversized_frame_over_64kib() {
        let (handle, _core, dir) = spawn_test_server("oversize").await;
        let req = ws_request(handle.addr, Some(handle.token_for_test()), None);
        let (mut ws, _) = connect_async(req).await.unwrap();

        // Drain initial StateSync
        let _ = ws.next().await.unwrap().unwrap();

        let huge = "a".repeat(WS_MAX_MESSAGE_BYTES + 1024);
        let _ = ws.send(Message::Text(huge.into())).await;

        // Server enforces max_message_size = 64 KiB and closes the connection.
        let closed = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(item) = ws.next().await {
                match item {
                    Ok(Message::Close(_)) | Err(_) => return true,
                    _ => {}
                }
            }
            true
        })
        .await
        .unwrap();
        assert!(closed);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_unknown_actions_and_extra_fields_and_executes_allowlisted_actions() {
        let (handle, core, dir) = spawn_test_server("actions").await;
        let req = ws_request(handle.addr, Some(handle.token_for_test()), None);
        let (mut ws, _) = connect_async(req).await.unwrap();

        // 1. Initial StateSync arrives immediately.
        let first = ws.next().await.unwrap().unwrap();
        let sync: WsServerMessage = serde_json::from_str(first.to_text().unwrap()).unwrap();
        assert!(matches!(sync, WsServerMessage::StateSync { .. }));

        // 2. Unknown action is rejected with WsErrorCode::UnknownAction.
        ws.send(Message::Text(
            r#"{"action":"exec_shell","cmd":"whoami"}"#.into(),
        ))
        .await
        .unwrap();
        let resp = ws.next().await.unwrap().unwrap();
        let parsed: WsServerMessage = serde_json::from_str(resp.to_text().unwrap()).unwrap();
        assert!(matches!(
            parsed,
            WsServerMessage::Error {
                code: WsErrorCode::UnknownAction,
                ..
            }
        ));

        // 3. Known action with unknown extra field is rejected.
        ws.send(Message::Text(
            r#"{"action":"reset_to_stock","evil":"--flag"}"#.into(),
        ))
        .await
        .unwrap();
        let resp = ws.next().await.unwrap().unwrap();
        let parsed: WsServerMessage = serde_json::from_str(resp.to_text().unwrap()).unwrap();
        assert!(matches!(
            parsed,
            WsServerMessage::Error {
                code: WsErrorCode::InvalidMessage,
                ..
            }
        ));

        // 4. Allowlisted actions mutate AppCore and return Ack.
        let initial_vis = core.snapshot().overlay_visible;
        ws.send(Message::Text(r#"{"action":"toggle_overlay"}"#.into()))
            .await
            .unwrap();
        let mut saw_ack = false;
        for _ in 0..3 {
            let msg = ws.next().await.unwrap().unwrap();
            let parsed: WsServerMessage = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if matches!(parsed, WsServerMessage::Ack { ref action, ok: true } if action == "toggle_overlay")
            {
                saw_ack = true;
                break;
            }
        }
        assert!(saw_ack);
        assert_eq!(core.snapshot().overlay_visible, !initial_vis);

        // Apply vetted profile by ProfileId
        ws.send(Message::Text(
            r#"{"action":"apply_profile","profile_id":"rtx50-gddr7-power-2-moderate"}"#.into(),
        ))
        .await
        .unwrap();
        let mut applied_ack = false;
        for _ in 0..3 {
            let msg = ws.next().await.unwrap().unwrap();
            let parsed: WsServerMessage = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if matches!(parsed, WsServerMessage::Ack { ref action, ok: true } if action == "apply_profile")
            {
                applied_ack = true;
                break;
            }
        }
        assert!(applied_ack);
        assert_eq!(
            core.state_sync_summary()
                .active_profile
                .as_ref()
                .map(|p| p.as_str()),
            Some("rtx50-gddr7-power-2-moderate")
        );

        // Start/stop benchmark capture
        ws.send(Message::Text(
            r#"{"action":"start_benchmark_capture"}"#.into(),
        ))
        .await
        .unwrap();
        let _ = ws.next().await;
        let _ = ws.next().await;
        assert!(core.snapshot().capture_active);

        ws.send(Message::Text(
            r#"{"action":"stop_benchmark_capture"}"#.into(),
        ))
        .await
        .unwrap();
        let _ = ws.next().await;
        let _ = ws.next().await;
        assert!(!core.snapshot().capture_active);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Next message that isn't a pushed `state_sync` or `telemetry`.
    async fn next_reply(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> WsServerMessage {
        loop {
            let msg = ws.next().await.unwrap().unwrap();
            let parsed: WsServerMessage = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if !matches!(
                parsed,
                WsServerMessage::StateSync { .. } | WsServerMessage::Telemetry { .. }
            ) {
                return parsed;
            }
        }
    }

    #[tokio::test]
    async fn v2_lists_profiles_toggles_capture_and_syncs_names() {
        let (handle, core, dir) = spawn_test_server("v2").await;
        let req = ws_request(handle.addr, Some(handle.token_for_test()), None);
        let (mut ws, _) = connect_async(req).await.unwrap();

        // The first state_sync carries the v2 fields.
        let first = ws.next().await.unwrap().unwrap();
        let sync: serde_json::Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
        assert_eq!(sync["type"], "state_sync");
        assert!(sync["profile_known"].is_boolean());
        assert_eq!(sync["tuning_only"], false);
        core.set_tuning_only(true).unwrap();
        let update = ws.next().await.unwrap().unwrap();
        let paused: serde_json::Value = serde_json::from_str(update.to_text().unwrap()).unwrap();
        assert_eq!(paused["tuning_only"], true);
        assert_eq!(paused["overlay_visibility_mode"], "off");
        core.set_tuning_only(false).unwrap();
        for key in [
            "overlay_visibility_mode",
            "active_overlay_preset_name",
            "favorites",
            "capture",
            "stress_active",
        ] {
            assert!(sync.get(key).is_some(), "state_sync lacks {key}");
        }
        assert!(
            !sync["active_overlay_preset_name"]
                .as_str()
                .unwrap()
                .is_empty()
        );

        use millivolt_shared::OverlayVisibilityMode::{AlwaysOn, InGamesOnly, Off};
        core.set_overlay_visibility_mode(Off);
        for expected in [InGamesOnly, AlwaysOn, Off] {
            ws.send(Message::Text(r#"{"action":"cycle_overlay_mode"}"#.into()))
                .await
                .unwrap();
            assert!(
                matches!(next_reply(&mut ws).await, WsServerMessage::Ack { action, ok: true } if action == "cycle_overlay_mode")
            );
            assert_eq!(core.snapshot().overlay_visibility_mode, expected);
            assert_eq!(core.snapshot().settings.overlay_visibility_mode, expected);
        }
        assert_eq!(core.press_overlay_shortcut(), AlwaysOn);
        core.set_overlay_shortcut(millivolt_shared::OverlayShortcut::Cycle { skip: Some(Off) })
            .unwrap();
        assert_eq!(core.press_overlay_shortcut(), InGamesOnly);
        ws.send(Message::Text(
            r#"{"action":"cycle_overlay_mode","skip":"always_on"}"#.into(),
        ))
        .await
        .unwrap();
        assert!(matches!(
            next_reply(&mut ws).await,
            WsServerMessage::Ack { ok: true, .. }
        ));
        assert_eq!(core.snapshot().overlay_visibility_mode, Off);
        assert_eq!(core.press_overlay_shortcut(), InGamesOnly);
        assert_eq!(core.press_overlay_shortcut(), AlwaysOn);
        assert!(!core.toggle_overlay());
        assert!(core.toggle_overlay());
        assert_eq!(core.snapshot().overlay_visibility_mode, AlwaysOn);

        // list_profiles answers with the detected family's twelve presets, by name.
        ws.send(Message::Text(r#"{"action":"list_profiles"}"#.into()))
            .await
            .unwrap();
        match next_reply(&mut ws).await {
            WsServerMessage::ProfileList { groups } => {
                let presets = groups.last().unwrap();
                assert_eq!(presets.profiles.len(), 12);
                assert_eq!(presets.profiles[0].label, "Efficiency · Gentle");
                assert!(
                    presets
                        .profiles
                        .iter()
                        .all(|p| core.resolve_profile(&p.profile_id).is_some())
                );
            }
            other => panic!("expected profile_list, got {other:?}"),
        }

        // Extra fields stay forbidden on the new actions too.
        ws.send(Message::Text(
            r#"{"action":"list_profiles","family":"x"}"#.into(),
        ))
        .await
        .unwrap();
        assert!(matches!(
            next_reply(&mut ws).await,
            WsServerMessage::Error {
                code: WsErrorCode::InvalidMessage,
                ..
            }
        ));

        // toggle_benchmark_capture starts a quick capture, like the shortcut.
        ws.send(Message::Text(
            r#"{"action":"toggle_benchmark_capture"}"#.into(),
        ))
        .await
        .unwrap();
        assert!(matches!(
            next_reply(&mut ws).await,
            WsServerMessage::Ack { ref action, ok: true } if action == "toggle_benchmark_capture"
        ));
        assert!(core.snapshot().capture_active);
        assert!(core.stop_benchmark_capture());

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rate_limits_burst_flood() {
        let (handle, _core, dir) = spawn_test_server("ratelimit").await;
        let req = ws_request(handle.addr, Some(handle.token_for_test()), None);
        let (mut ws, _) = connect_async(req).await.unwrap();
        let _ = ws.next().await.unwrap().unwrap(); // initial StateSync

        for _ in 0..45 {
            ws.send(Message::Text(
                r#"{"action":"subscribe_telemetry","enabled":false}"#.into(),
            ))
            .await
            .unwrap();
        }

        let mut saw_rate_limit = false;
        for _ in 0..45 {
            let msg = ws.next().await.unwrap().unwrap();
            let parsed: WsServerMessage = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            if matches!(
                parsed,
                WsServerMessage::Error {
                    code: WsErrorCode::RateLimited,
                    ..
                }
            ) {
                saw_rate_limit = true;
                break;
            }
        }
        assert!(saw_rate_limit);

        handle.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_push_throttles_hub_ticks_to_one_hz() {
        let t0 = Instant::now();
        assert!(
            should_push_telemetry(None, t0),
            "first snapshot sends immediately"
        );
        assert!(!should_push_telemetry(
            Some(t0),
            t0 + Duration::from_millis(250)
        ));
        assert!(!should_push_telemetry(
            Some(t0),
            t0 + Duration::from_millis(500)
        ));
        assert!(!should_push_telemetry(
            Some(t0),
            t0 + Duration::from_millis(750)
        ));
        // 995 ms (2 Hz with slight timer jitter) still lands cleanly on the 1 Hz cadence.
        assert!(should_push_telemetry(
            Some(t0),
            t0 + Duration::from_millis(995)
        ));
        assert!(should_push_telemetry(Some(t0), t0 + Duration::from_secs(1)));
    }
}
