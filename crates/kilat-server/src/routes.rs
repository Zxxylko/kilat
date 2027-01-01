//! Axum HTTP & WebSocket handlers implementing Flows F01, F02, and F03.
//!
//! Strictly enforces zero-sensitive-logging (`rust-e2ee-security` Rule 3).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use futures_util::{SinkExt, StreamExt};
use kilat_proto::{
    b64_decode, b64_encode, login_challenge_bytes, normalize_and_validate_handle, ApiErrorResponse,
    ClientWsFrame, KeyPackageStatusResponse, LoginRequest, LoginResponse, MediaUploadResponse,
    RegisterRequest, RegisterResponse, ServerWsFrame, UploadKeyPackagesRequest,
    UploadKeyPackagesResponse, LOGIN_CHALLENGE_MAX_SKEW_MS, MAX_MEDIA_BYTES,
};
use rand::rngs::OsRng;
use rand::RngCore;
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::db::{now_ms, sha256_bytes, AuthContext, ServerDbError, StoredEnvelope};
use crate::state::{AppState, WS_CHANNEL_CAPACITY};

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/auth/register", post(register_handler))
        .route("/v1/auth/login", post(login_handler))
        .route("/v1/keys/packages", post(upload_key_packages_handler))
        .route("/v1/keys/status", get(key_package_status_handler))
        .route("/v1/keys/claim/:handle", get(claim_key_packages_handler))
        .route("/v1/users/:handle", get(get_public_profile_handler))
        .route(
            "/v1/media",
            post(upload_media_handler).layer(DefaultBodyLimit::max(MAX_MEDIA_BYTES + 1024)),
        )
        .route("/v1/media/:blob_id", get(download_media_handler))
        .route("/v1/ws", get(ws_upgrade_handler))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

fn api_err(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        Json(ApiErrorResponse {
            code: code.to_string(),
            message: message.into(),
        }),
    )
        .into_response()
}

fn map_db_err(err: ServerDbError) -> Response {
    match err {
        ServerDbError::HandleTaken => api_err(
            StatusCode::CONFLICT,
            "handle_taken",
            "handle is already registered",
        ),
        ServerDbError::UserNotFound => {
            api_err(StatusCode::NOT_FOUND, "user_not_found", "user not found")
        }
        ServerDbError::DeviceNotFound => api_err(
            StatusCode::NOT_FOUND,
            "device_not_found",
            "device not found",
        ),
        ServerDbError::Unauthorized => api_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "invalid or expired bearer token",
        ),
        ServerDbError::NoKeyPackagesAvailable => api_err(
            StatusCode::CONFLICT,
            "no_key_packages",
            "contact has no unused OpenMLS KeyPackages available",
        ),
        ServerDbError::RateLimited(msg) => {
            api_err(StatusCode::TOO_MANY_REQUESTS, "rate_limited", msg)
        }
        ServerDbError::QuotaExceeded(msg) => {
            api_err(StatusCode::PAYLOAD_TOO_LARGE, "quota_exceeded", msg)
        }
        ServerDbError::Validation(msg) => api_err(StatusCode::BAD_REQUEST, "bad_request", msg),
        ServerDbError::Sqlite(_) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_db_error",
            "internal database error",
        ),
    }
}

/// Generates a fresh 256-bit random bearer token and its SHA-256 hash.
/// The raw token is wrapped in `Zeroizing` and never stored on the server.
fn generate_session_token() -> (Zeroizing<String>, [u8; 32]) {
    let mut raw = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *raw);
    let token_str = Zeroizing::new(hex::encode(*raw));
    let token_hash = sha256_bytes(token_str.as_bytes());
    (token_str, token_hash)
}

fn authenticate_headers(state: &AppState, headers: &HeaderMap) -> Result<AuthContext, Response> {
    let Some(header_val) = headers.get(header::AUTHORIZATION) else {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "missing_auth",
            "missing Authorization Bearer header",
        ));
    };
    let Ok(header_str) = header_val.to_str() else {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "invalid_auth",
            "malformed Authorization header",
        ));
    };
    let Some(raw_token) = header_str.strip_prefix("Bearer ").map(str::trim) else {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "invalid_auth",
            "expected Bearer token",
        ));
    };
    if raw_token.is_empty() {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "invalid_auth",
            "empty Bearer token",
        ));
    }
    let token_hash = sha256_bytes(raw_token.as_bytes());
    state
        .db
        .authenticate_token_hash(&token_hash)
        .map_err(map_db_err)
}

// ============================================================================
// Flow F01: Auth & OpenMLS KeyPackage Endpoints
// ============================================================================

async fn register_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RegisterRequest>,
) -> Response {
    if !state.verify_invite_code(req.invite_code.as_deref()) {
        return api_err(
            StatusCode::FORBIDDEN,
            "invalid_invite_code",
            "valid server invite code is required for registration",
        );
    }
    let handle = match normalize_and_validate_handle(&req.handle) {
        Ok(h) => h,
        Err(e) => return api_err(StatusCode::BAD_REQUEST, "invalid_handle", e.to_string()),
    };
    let display_name = req.display_name.trim();
    let device_name = req.device_name.trim();
    if display_name.is_empty() || display_name.len() > 64 {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_display_name",
            "display_name must be 1..=64 chars",
        );
    }
    if device_name.is_empty() || device_name.len() > 64 {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_device_name",
            "device_name must be 1..=64 chars",
        );
    }
    let Ok(pub_vec) = b64_decode(&req.identity_pub) else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_identity_pub",
            "identity_pub must be valid base64",
        );
    };
    let Ok(pub_bytes): Result<[u8; 32], _> = pub_vec.try_into() else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_identity_pub",
            "identity_pub must be a 32-byte Ed25519 public key",
        );
    };
    if VerifyingKey::from_bytes(&pub_bytes).is_err() {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_identity_pub",
            "identity_pub is not a valid Ed25519 curve point",
        );
    }

    let (token, token_hash) = generate_session_token();
    match state.db.register_user_and_device(
        &handle,
        display_name,
        device_name,
        &pub_bytes,
        &token_hash,
    ) {
        Ok((user_id, device_id)) => {
            tracing::info!(user_id = %user_id, device_id = %device_id, handle = %handle, "registered account");
            (
                StatusCode::CREATED,
                Json(RegisterResponse {
                    user_id,
                    device_id,
                    token: (*token).clone(),
                }),
            )
                .into_response()
        }
        Err(e) => map_db_err(e),
    }
}

async fn login_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<LoginRequest>,
) -> Response {
    let skew = (now_ms() - req.timestamp).abs();
    if skew > LOGIN_CHALLENGE_MAX_SKEW_MS {
        return api_err(
            StatusCode::UNAUTHORIZED,
            "timestamp_skew",
            "login challenge timestamp outside 5-minute window",
        );
    }
    let Ok(sig_vec) = b64_decode(&req.signature) else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_signature",
            "signature must be base64",
        );
    };
    let Ok(sig_bytes): Result<[u8; 64], _> = sig_vec.try_into() else {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_signature",
            "Ed25519 signature must be 64 bytes",
        );
    };
    let (user_id, pub_bytes) = match state.db.lookup_device_identity(&req.device_id) {
        Ok(v) => v,
        Err(e) => return map_db_err(e),
    };
    let Ok(verifying_key) = VerifyingKey::from_bytes(&pub_bytes) else {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "key_error",
            "stored device public key invalid",
        );
    };
    let sig = Signature::from_bytes(&sig_bytes);
    let challenge = login_challenge_bytes(&req.device_id, req.timestamp);
    if verifying_key.verify(&challenge, &sig).is_err() {
        return api_err(
            StatusCode::UNAUTHORIZED,
            "signature_mismatch",
            "Ed25519 signature verification failed",
        );
    }

    let (token, token_hash) = generate_session_token();
    if let Err(e) = state
        .db
        .rotate_device_token_checked(&req.device_id, req.timestamp, &token_hash)
    {
        return map_db_err(e);
    }
    (
        StatusCode::OK,
        Json(LoginResponse {
            user_id,
            device_id: req.device_id,
            token: (*token).clone(),
        }),
    )
        .into_response()
}

async fn upload_key_packages_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<UploadKeyPackagesRequest>,
) -> Response {
    let auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if req.packages.is_empty() || req.packages.len() > 100 {
        return api_err(
            StatusCode::BAD_REQUEST,
            "invalid_batch_size",
            "packages batch must contain 1..=100 KeyPackages",
        );
    }
    let mut decoded = Vec::with_capacity(req.packages.len());
    for encoded in &req.packages {
        let Ok(bytes) = b64_decode(encoded) else {
            return api_err(
                StatusCode::BAD_REQUEST,
                "invalid_base64",
                "KeyPackage must be valid base64",
            );
        };
        decoded.push(bytes);
    }
    match state.db.insert_key_packages(&auth.device_id, &decoded) {
        Ok((uploaded, available_total)) => (
            StatusCode::OK,
            Json(UploadKeyPackagesResponse {
                uploaded,
                available_total,
            }),
        )
            .into_response(),
        Err(e) => map_db_err(e),
    }
}

async fn key_package_status_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    match state.db.count_available_key_packages(&auth.device_id) {
        Ok(available) => (
            StatusCode::OK,
            Json(KeyPackageStatusResponse { available }),
        )
            .into_response(),
        Err(e) => map_db_err(e),
    }
}

async fn claim_key_packages_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(raw_handle): AxumPath<String>,
) -> Response {
    let auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let handle = match normalize_and_validate_handle(&raw_handle) {
        Ok(h) => h,
        Err(e) => return api_err(StatusCode::BAD_REQUEST, "invalid_handle", e.to_string()),
    };
    match state.db.claim_key_packages_for_handle(&auth.user_id, &handle) {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(e) => map_db_err(e),
    }
}

async fn get_public_profile_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(raw_handle): AxumPath<String>,
) -> Response {
    let _auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let handle = match normalize_and_validate_handle(&raw_handle) {
        Ok(h) => h,
        Err(e) => return api_err(StatusCode::BAD_REQUEST, "invalid_handle", e.to_string()),
    };
    match state.db.get_public_profile(&handle) {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(e) => map_db_err(e),
    }
}

// ============================================================================
// Flow F03: Zero-Knowledge Encrypted Media Blob Endpoints
// ============================================================================

async fn upload_media_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    if body.is_empty() {
        return api_err(
            StatusCode::BAD_REQUEST,
            "empty_blob",
            "encrypted media blob cannot be empty",
        );
    }
    if body.len() > MAX_MEDIA_BYTES {
        return api_err(
            StatusCode::PAYLOAD_TOO_LARGE,
            "blob_too_large",
            "encrypted media blob exceeds 50 MiB limit",
        );
    }

    let blob_id = Uuid::new_v4().to_string();
    let sha256_hex = hex::encode(sha256_bytes(&body));
    let storage_path = match state.blobs.put_ciphertext(&blob_id, &body).await {
        Ok(p) => p,
        Err(_) => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage_error",
                "failed to persist encrypted media blob",
            )
        }
    };
    if let Err(e) = state.db.record_media_blob(
        &blob_id,
        &auth.user_id,
        &sha256_hex,
        body.len(),
        &storage_path,
    ) {
        state.blobs.delete_ciphertext(&storage_path).await;
        return map_db_err(e);
    }

    (
        StatusCode::CREATED,
        Json(MediaUploadResponse {
            blob_id,
            sha256: sha256_hex,
            size: body.len(),
        }),
    )
        .into_response()
}

async fn download_media_handler(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(blob_id): AxumPath<String>,
) -> Response {
    let _auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let meta = match state.db.get_media_blob(&blob_id) {
        Ok(Some(m)) => m,
        Ok(None) => return api_err(StatusCode::NOT_FOUND, "blob_not_found", "media blob not found"),
        Err(e) => return map_db_err(e),
    };
    match state.blobs.get_ciphertext(&meta.storage_path).await {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CACHE_CONTROL, "private, no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => api_err(
            StatusCode::NOT_FOUND,
            "blob_missing",
            "encrypted blob missing from storage",
        ),
    }
}

// ============================================================================
// Flow F02: Real-Time WebSocket Relay & Offline Queue Flush
// ============================================================================

fn envelope_to_deliver_frame(env: StoredEnvelope) -> ServerWsFrame {
    ServerWsFrame::Deliver {
        envelope_id: env.id,
        msg_id: env.msg_id,
        from_device_id: env.from_device_id,
        group_id_hash: env.group_id_hash,
        kind: env.kind,
        ciphertext: b64_encode(&env.ciphertext),
        commit_seq: env.commit_seq,
        server_ts: env.created_at,
    }
}

async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let auth = match authenticate_headers(&state, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    ws.max_message_size(512 * 1024)
        .max_frame_size(512 * 1024)
        .on_upgrade(move |socket| handle_ws_session(socket, state, auth))
}

async fn handle_ws_session(socket: WebSocket, state: Arc<AppState>, auth: AuthContext) {
    let (mut ws_sink, mut ws_stream) = socket.split();
    let (tx, mut rx) = mpsc::channel::<ServerWsFrame>(WS_CHANNEL_CAPACITY);

    let conn_id =
        state.register_ws_with_backlog(&auth.device_id, tx.clone(), envelope_to_deliver_frame);
    tracing::info!(device_id = %auth.device_id, conn_id, "websocket relay connected");

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            let Ok(json) = serde_json::to_string(&frame) else {
                continue;
            };
            if ws_sink.send(WsMessage::Text(json)).await.is_err() {
                break;
            }
        }
    });

    while let Some(Ok(msg)) = ws_stream.next().await {
        match msg {
            WsMessage::Text(text) => {
                let parsed: Result<ClientWsFrame, _> = serde_json::from_str(&text);
                let frame = match parsed {
                    Ok(f) => f,
                    Err(_) => {
                        let _ = tx.try_send(ServerWsFrame::Error {
                            msg_id: None,
                            code: "invalid_frame".into(),
                            message: "malformed WebSocket JSON frame".into(),
                        });
                        continue;
                    }
                };
                process_client_ws_frame(&state, &auth, &tx, frame);
            }
            WsMessage::Ping(payload) => {
                let _ = payload;
            }
            WsMessage::Close(_) => break,
            _ => {}
        }
    }

    state.unregister_ws(&auth.device_id, conn_id);
    writer_task.abort();
    tracing::info!(device_id = %auth.device_id, conn_id, "websocket relay disconnected");
}

fn process_client_ws_frame(
    state: &AppState,
    auth: &AuthContext,
    tx: &mpsc::Sender<ServerWsFrame>,
    frame: ClientWsFrame,
) {
    match frame {
        ClientWsFrame::Ping { ts } => {
            let _ = tx.try_send(ServerWsFrame::Pong { ts });
        }
        ClientWsFrame::Ack { envelope_id } => {
            let _ = state.db.ack_and_delete_envelope(envelope_id, &auth.device_id);
        }
        ClientWsFrame::Send {
            msg_id,
            to_device_id,
            group_id_hash,
            kind,
            ciphertext,
        } => {
            let Ok(cipher_bytes) = b64_decode(&ciphertext) else {
                let _ = tx.try_send(ServerWsFrame::Error {
                    msg_id: Some(msg_id),
                    code: "invalid_base64".into(),
                    message: "ciphertext must be valid base64".into(),
                });
                return;
            };
            match state.db.enqueue_envelope(
                &msg_id,
                &auth.device_id,
                &to_device_id,
                &group_id_hash,
                kind,
                &cipher_bytes,
            ) {
                Ok((stored, newly_inserted)) => {
                    let env_id = stored.id;
                    let _ = tx.try_send(ServerWsFrame::SentAck {
                        msg_id: stored.msg_id.clone(),
                        server_ts: stored.created_at,
                        commit_seq: stored.commit_seq,
                    });
                    if newly_inserted {
                        let deliver_frame = envelope_to_deliver_frame(stored);
                        state.push_to_device(&to_device_id, env_id, &deliver_frame);
                    }
                }
                Err(err) => {
                    let code = match err {
                        ServerDbError::DeviceNotFound => "recipient_not_found",
                        ServerDbError::Validation(_) => "validation_error",
                        _ => "relay_error",
                    };
                    let _ = tx.try_send(ServerWsFrame::Error {
                        msg_id: Some(msg_id),
                        code: code.into(),
                        message: err.to_string(),
                    });
                }
            }
        }
    }
}
