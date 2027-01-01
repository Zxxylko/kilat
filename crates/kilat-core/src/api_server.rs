//! Ultra-lightweight Local REST + WebSocket API (`127.0.0.1:<port>`) & HMAC-SHA256 Webhook dispatcher.
//!
//! Security guardrails:
//! - Strictly binds to loopback (`127.0.0.1`) — never exposes plaintext HTTP to LAN/Wi-Fi.
//! - Requires `Authorization: Bearer <256-bit Keychain token>` verified in constant time (`subtle`).
//! - Hides previews & messages for Touch ID-locked chats (`chat.locked == true`).
//! - Outbound webhooks require `https://` (or loopback `http://127.0.0.1` / `localhost`) and carry
//!   `X-Kilat-Signature: sha256=<HMAC-SHA256 hex>` so remote servers can verify authenticity.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message as WsMsg, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use tokio::sync::{broadcast, Mutex as AsyncMutex};
use zeroize::Zeroizing;

use crate::error::KilatError;
use crate::whatsapp::WhatsAppEngine;

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
struct ApiState {
    engine: Arc<WhatsAppEngine>,
    token: Arc<Zeroizing<String>>,
    events_tx: broadcast::Sender<String>,
}

pub struct LocalApiServer {
    shutdown: AsyncMutex<Option<tokio::sync::oneshot::Sender<()>>>,
    events_tx: broadcast::Sender<String>,
}

impl LocalApiServer {
    pub fn new() -> Self {
        let (events_tx, _) = broadcast::channel(64);
        Self {
            shutdown: AsyncMutex::new(None),
            events_tx,
        }
    }

    pub fn publish_event(&self, payload_json: &str) {
        let _ = self.events_tx.send(payload_json.to_string());
    }

    pub async fn stop(&self) {
        if let Some(tx) = self.shutdown.lock().await.take() {
            let _ = tx.send(());
        }
    }

    pub async fn start(
        &self,
        engine: Arc<WhatsAppEngine>,
        port: u16,
        token: Zeroizing<String>,
    ) -> Result<(), KilatError> {
        self.stop().await;

        let addr = SocketAddr::from(([127, 0, 0, 1], port.max(1024)));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal menjalankan Local API di {addr}: {e}"),
            })?;

        let state = ApiState {
            engine,
            token: Arc::new(token),
            events_tx: self.events_tx.clone(),
        };

        let app = Router::new()
            .route("/v1/status", get(handle_status))
            .route("/v1/chats", get(handle_list_chats))
            .route("/v1/chats/:jid/messages", get(handle_list_messages))
            .route("/v1/messages/send", post(handle_send_message))
            .route("/v1/search", get(handle_search))
            .route("/v1/events", get(handle_ws_events))
            .with_state(state);

        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.shutdown.lock().await = Some(tx);

        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });

        Ok(())
    }
}

impl Default for LocalApiServer {
    fn default() -> Self {
        Self::new()
    }
}

fn verify_bearer(headers: &HeaderMap, expected: &str) -> bool {
    let Some(raw) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ").map(str::trim) else {
        return false;
    };
    if provided.len() != expected.len() || provided.is_empty() {
        return false;
    }
    provided.as_bytes().ct_eq(expected.as_bytes()).into()
}

fn unauthorized() -> impl IntoResponse {
    (
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({ "error": "unauthorized" })),
    )
}

async fn handle_status(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    let snap = state.engine.snapshot();
    let cfg = state.engine.settings();
    Json(serde_json::json!({
        "phase": snap.phase,
        "connected": snap.phase == "connected",
        "account_jid": snap.account_jid,
        "push_name": snap.push_name,
        "ghost_mode": cfg.ghost_mode,
        "anti_delete_enabled": cfg.anti_delete_enabled,
        "synced_chats": snap.synced_chats,
    }))
    .into_response()
}

async fn handle_list_chats(State(state): State<ApiState>, headers: HeaderMap) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    match state.engine.list_chats() {
        Ok(chats) => {
            let safe: Vec<_> = chats
                .into_iter()
                .map(|c| {
                    serde_json::json!({
                        "jid": c.jid,
                        "title": if c.locked { "Chat Terkunci" } else { c.title.as_str() },
                        "is_group": c.is_group,
                        "unread_count": c.unread_count,
                        "last_message_at": c.last_message_at,
                        "last_preview": if c.locked { None } else { c.last_preview },
                        "pinned": c.pinned,
                        "archived": c.archived,
                        "muted": c.muted,
                        "locked": c.locked,
                    })
                })
                .collect();
            Json(serde_json::json!({ "chats": safe })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct MessagesQuery {
    limit: Option<u32>,
    before_ts: Option<i64>,
}

async fn handle_list_messages(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(jid): Path<String>,
    Query(q): Query<MessagesQuery>,
) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    if state.engine.is_chat_locked(&jid) {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "chat locked with Touch ID" })),
        )
            .into_response();
    }
    match state.engine.list_messages(&jid, q.limit.unwrap_or(50), q.before_ts) {
        Ok(msgs) => {
            let rows: Vec<_> = msgs
                .into_iter()
                .map(|m| {
                    serde_json::json!({
                        "id": m.id,
                        "chat_jid": m.chat_jid,
                        "sender_jid": m.sender_jid,
                        "sender_name": m.sender_name,
                        "is_from_me": m.is_from_me,
                        "body_text": m.body_text,
                        "timestamp": m.timestamp,
                        "status": m.status,
                        "is_edited": m.is_edited,
                        "quoted_id": m.quoted_id,
                    })
                })
                .collect();
            Json(serde_json::json!({ "messages": rows })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SendMessageReq {
    to: String,
    text: String,
    reply_to_id: Option<String>,
    reply_sender_jid: Option<String>,
    reply_text: Option<String>,
    send_at_ms: Option<i64>,
}

async fn handle_send_message(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Json(req): Json<SendMessageReq>,
) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    if let Some(send_at) = req.send_at_ms {
        match state.engine.schedule_message(&req.to, &req.text, send_at) {
            Ok(sched) => {
                return (
                    StatusCode::ACCEPTED,
                    Json(serde_json::json!({
                        "scheduled": true,
                        "id": sched.id,
                        "chat_jid": sched.chat_jid,
                        "send_at_ms": sched.send_at_ms
                    })),
                )
                    .into_response();
            }
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": e.to_string() })),
                )
                    .into_response();
            }
        }
    }

    let res = if let Some(ref qid) = req.reply_to_id {
        state
            .engine
            .send_reply(
                &req.to,
                &req.text,
                qid,
                req.reply_sender_jid.as_deref().unwrap_or(""),
                req.reply_text.as_deref().unwrap_or(""),
            )
            .await
    } else {
        state.engine.send_text(&req.to, &req.text).await
    };

    match res {
        Ok(m) => Json(serde_json::json!({
            "id": m.id,
            "chat_jid": m.chat_jid,
            "timestamp": m.timestamp,
            "status": m.status
        }))
        .into_response(),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    limit: Option<u32>,
}

async fn handle_search(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Query(q): Query<SearchQuery>,
) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    match state.engine.search_messages(&q.q, q.limit.unwrap_or(30)) {
        Ok(hits) => {
            let safe: Vec<_> = hits
                .into_iter()
                .filter(|h| !state.engine.is_chat_locked(&h.chat_jid))
                .map(|h| {
                    serde_json::json!({
                        "message_id": h.message_id,
                        "chat_jid": h.chat_jid,
                        "chat_title": h.chat_title,
                        "sender_name": h.sender_name,
                        "body_text": h.body_text,
                        "timestamp": h.timestamp,
                    })
                })
                .collect();
            Json(serde_json::json!({ "hits": safe })).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

async fn handle_ws_events(
    State(state): State<ApiState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    if !verify_bearer(&headers, state.token.as_str()) {
        return unauthorized().into_response();
    }
    let rx = state.events_tx.subscribe();
    ws.on_upgrade(move |socket| ws_event_pump(socket, rx))
        .into_response()
}

async fn ws_event_pump(mut socket: WebSocket, mut rx: broadcast::Receiver<String>) {
    loop {
        match rx.recv().await {
            Ok(json) => {
                if socket.send(WsMsg::Text(json)).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[derive(Serialize)]
pub struct WebhookEnvelope<'a> {
    pub event: &'a str,
    pub timestamp_ms: i64,
    pub data: serde_json::Value,
}

pub fn validate_webhook_url(raw: &str) -> Result<String, KilatError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(KilatError::ValidationError {
            detail: "URL Webhook tidak boleh kosong".into(),
        });
    }
    let lower = trimmed.to_ascii_lowercase();
    let ok_https = lower.starts_with("https://");
    let ok_loopback = lower.starts_with("http://127.0.0.1:")
        || lower.starts_with("http://localhost:")
        || lower == "http://127.0.0.1"
        || lower == "http://localhost";
    if !ok_https && !ok_loopback {
        return Err(KilatError::InsecureTransport {
            detail: "Webhook eksternal wajib memakai https:// (TLS 1.3)".into(),
        });
    }
    Ok(trimmed.to_string())
}

pub fn sign_webhook_hmac(secret: &str, raw_body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .expect("HMAC accepts keys of any length");
    mac.update(raw_body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

pub fn dispatch_webhook_async(url: String, secret: String, event: &'static str, data: serde_json::Value) {
    let Ok(clean_url) = validate_webhook_url(&url) else {
        return;
    };
    let body = serde_json::to_vec(&WebhookEnvelope {
        event,
        timestamp_ms: crate::wa_store::now_ms(),
        data,
    })
    .unwrap_or_default();
    let signature = if secret.trim().is_empty() {
        String::new()
    } else {
        sign_webhook_hmac(secret.trim(), &body)
    };
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(6)))
            .build()
            .new_agent();
        let mut req = agent
            .post(&clean_url)
            .header("Content-Type", "application/json")
            .header("User-Agent", "Kilat-Webhook/1.1");
        if !signature.is_empty() {
            req = req.header("X-Kilat-Signature", &signature);
        }
        let _ = req.send(&body[..]);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_hmac_and_https_validation() {
        assert!(validate_webhook_url("https://example.com/hook").is_ok());
        assert!(validate_webhook_url("http://127.0.0.1:5678/webhook").is_ok());
        assert!(validate_webhook_url("http://evil.com/hook").is_err());

        let sig1 = sign_webhook_hmac("secret123", br#"{"ok":true}"#);
        let sig2 = sign_webhook_hmac("secret123", br#"{"ok":true}"#);
        let sig3 = sign_webhook_hmac("other", br#"{"ok":true}"#);
        assert!(sig1.starts_with("sha256="));
        assert_eq!(sig1, sig2);
        assert_ne!(sig1, sig3);
    }

    #[test]
    fn bearer_constant_time_check() {
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer abc123".parse().unwrap());
        assert!(verify_bearer(&headers, "abc123"));
        assert!(!verify_bearer(&headers, "abc124"));
        assert!(!verify_bearer(&headers, "abc12"));
    }
}
