//! `kilat-desktop`: Ultra-lightweight cross-platform desktop app for Windows & Linux
//! powered by `kilat-core` (WhatsApp E2EE + SQLCipher + Cyber Shield + Safe Vault + Kilat Together).
//!
//! Zero Electron, zero Node.js, zero cloud dependencies (~12 MB binary, ~30 MB RAM).
//! Serves an embedded offline UI strictly on `127.0.0.1:<ephemeral>` protected by a
//! per-launch 256-bit constant-time session token, and opens a native borderless app window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kilat_core::KilatClient;
use qrcode::render::svg;
use qrcode::QrCode;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

const EMBEDDED_UI_HTML: &str = include_str!("ui.html");

struct AppState {
    client: Arc<KilatClient>,
    session_token: String,
}

fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(base) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(base).join("Kilat").join("default");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Kilat")
                .join("default");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("kilat").join("default");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("kilat")
            .join("default");
    }
    PathBuf::from("kilat-data")
}

fn verify_token(headers: &HeaderMap, expected: &str) -> bool {
    let Some(val) = headers.get("x-kilat-token").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let a = val.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

async fn index_handler(State(st): State<Arc<AppState>>) -> impl IntoResponse {
    let html = EMBEDDED_UI_HTML.replace("__KILAT_SESSION_TOKEN__", &st.session_token);
    Html(html)
}

#[derive(Serialize)]
struct StatusResp {
    phase: String,
    qr_code: Option<String>,
    qr_expires_at_ms: i64,
    pair_code: Option<String>,
    pair_code_expires_at_ms: i64,
    account_jid: Option<String>,
    push_name: Option<String>,
    sync_progress: i32,
    synced_chats: i64,
    error_message: Option<String>,
}

impl From<kilat_core::whatsapp::WaSessionSnapshot> for StatusResp {
    fn from(s: kilat_core::whatsapp::WaSessionSnapshot) -> Self {
        Self {
            phase: s.phase,
            qr_code: s.qr_code,
            qr_expires_at_ms: s.qr_expires_at_ms,
            pair_code: s.pair_code,
            pair_code_expires_at_ms: s.pair_code_expires_at_ms,
            account_jid: s.account_jid,
            push_name: s.push_name,
            sync_progress: s.sync_progress,
            synced_chats: s.synced_chats,
            error_message: s.error_message,
        }
    }
}

async fn api_status(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<StatusResp>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(st.client.whatsapp_snapshot().into()))
}

#[derive(Deserialize)]
struct PairReq {
    phone: Option<String>,
    force_restart: Option<bool>,
}

async fn api_pair(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<PairReq>,
) -> Result<Json<StatusResp>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let res = tokio::task::spawn_blocking(move || {
        if let Some(p) = req.phone.filter(|x| !x.trim().is_empty()) {
            client.start_whatsapp_pair_code(p)
        } else {
            client.start_whatsapp(req.force_restart.unwrap_or(false))
        }
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;

    Ok(Json(res.into()))
}

#[derive(Serialize)]
struct ChatDto {
    jid: String,
    title: String,
    is_group: bool,
    unread_count: i64,
    last_preview: Option<String>,
    pinned: bool,
    archived: bool,
}

async fn api_chats(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ChatDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let chats = tokio::task::spawn_blocking(move || client.list_whatsapp_chats())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(
        chats
            .into_iter()
            .filter(|c| !c.archived)
            .map(|c| ChatDto {
                jid: c.jid,
                title: c.title,
                is_group: c.is_group,
                unread_count: c.unread_count,
                last_preview: c.last_preview,
                pinned: c.pinned,
                archived: c.archived,
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct MsgDto {
    id: String,
    sender_name: String,
    is_from_me: bool,
    body_text: String,
    deleted_original_body: Option<String>,
    timestamp: i64,
    is_edited: bool,
    media_kind: Option<String>,
    media_mime: Option<String>,
    media_file_name: Option<String>,
    media_size: i64,
}

async fn api_messages(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Vec<MsgDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let jid = params
        .get("jid")
        .cloned()
        .ok_or((StatusCode::BAD_REQUEST, "missing jid".into()))?;
    let client = st.client.clone();
    let msgs = tokio::task::spawn_blocking(move || {
        let _ = client.mark_whatsapp_chat_read(jid.clone());
        client.list_whatsapp_messages(jid, 50, None)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(
        msgs.into_iter()
            .map(|m| MsgDto {
                id: m.id,
                sender_name: m.sender_name,
                is_from_me: m.is_from_me,
                body_text: m.body_text,
                deleted_original_body: m.deleted_original_body,
                timestamp: m.timestamp,
                is_edited: m.is_edited,
                media_kind: m.media_kind,
                media_mime: m.media_mime,
                media_file_name: m.media_file_name,
                media_size: m.media_size,
            })
            .collect(),
    ))
}

async fn api_qr_svg(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let snap = st.client.whatsapp_snapshot();
    let Some(payload) = snap.qr_code.filter(|s| !s.is_empty()) else {
        return Err(StatusCode::NOT_FOUND);
    };
    let code = QrCode::new(payload.as_bytes()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let svg_str = code
        .render::<svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(svg::Color("#111827"))
        .light_color(svg::Color("#ffffff"))
        .quiet_zone(true)
        .build();
    Ok((
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        svg_str,
    )
        .into_response())
}

fn safe_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

async fn api_media(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let jid = params
        .get("jid")
        .cloned()
        .ok_or((StatusCode::BAD_REQUEST, "missing jid".into()))?;
    let msg_id = params
        .get("msg")
        .cloned()
        .ok_or((StatusCode::BAD_REQUEST, "missing msg".into()))?;
    let client = st.client.clone();
    let bytes = tokio::task::spawn_blocking(move || client.download_whatsapp_media(jid, msg_id))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::NOT_FOUND, e.to_string()))?;

    if let Some(mime) = safe_image_mime(&bytes) {
        Ok((
            [
                (header::CONTENT_TYPE, mime),
                (header::CACHE_CONTROL, "private, max-age=300"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            bytes,
        )
            .into_response())
    } else {
        Ok((
            [
                (header::CONTENT_TYPE, "application/octet-stream"),
                (header::CONTENT_DISPOSITION, "attachment"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            bytes,
        )
            .into_response())
    }
}

#[derive(Deserialize)]
struct SendReq {
    jid: String,
    body: String,
}

async fn api_send(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SendReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.send_whatsapp_text(req.jid, req.body))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct PinReq {
    jid: String,
    pinned: bool,
}

async fn api_pin(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<PinReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.set_whatsapp_chat_pinned(req.jid, req.pinned))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Serialize)]
struct TrustDto {
    score: u32,
    level: String,
    reasons: Vec<String>,
}

async fn api_trust(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<TrustDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let jid = params
        .get("jid")
        .cloned()
        .ok_or((StatusCode::BAD_REQUEST, "missing jid".into()))?;
    let client = st.client.clone();
    let r = tokio::task::spawn_blocking(move || client.evaluate_caller_trust(jid))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(TrustDto {
        score: r.score,
        level: r.level,
        reasons: r.reasons,
    }))
}

#[derive(Serialize)]
struct VaultDto {
    chat_title: String,
    tag: String,
    original_text: String,
    current_text: String,
    timestamp: i64,
}

async fn api_vault(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<VaultDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let items =
        tokio::task::spawn_blocking(move || client.list_vault_items("all".into(), String::new()))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        items
            .into_iter()
            .map(|v| VaultDto {
                chat_title: v.chat_title,
                tag: v.tag,
                original_text: v.original_text,
                current_text: v.current_text,
                timestamp: v.timestamp,
            })
            .collect(),
    ))
}

fn open_native_window(url: &str) {
    #[cfg(target_os = "windows")]
    {
        // Try borderless native Edge app window first (built into Windows 10/11, zero Electron!).
        let app_arg = format!("--app={url}");
        let launched = std::process::Command::new("msedge")
            .arg(&app_arg)
            .spawn()
            .is_ok()
            || std::process::Command::new("cmd")
                .args(["/C", "start", "", url])
                .spawn()
                .is_ok();
        let _ = launched;
    }
    #[cfg(target_os = "linux")]
    {
        let app_arg = format!("--app={url}");
        let _ = std::process::Command::new("chromium")
            .arg(&app_arg)
            .spawn()
            .or_else(|_| std::process::Command::new("google-chrome").arg(&app_arg).spawn())
            .or_else(|_| std::process::Command::new("xdg-open").arg(url).spawn());
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}

#[tokio::main]
async fn main() {
    let data_dir = default_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let client = KilatClient::open_with_keychain(
        "default".to_string(),
        data_dir.to_string_lossy().to_string(),
    )
    .expect("gagal membuka database SQLCipher lokal");

    // Start WhatsApp background sync automatically on launch.
    let c_boot = client.clone();
    std::thread::spawn(move || {
        let _ = c_boot.start_whatsapp(false);
    });

    let mut raw_tok = [0u8; 32];
    OsRng.fill_bytes(&mut raw_tok);
    let session_token = hex::encode(raw_tok);

    let state = Arc::new(AppState {
        client,
        session_token,
    });

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/api/status", get(api_status))
        .route("/api/qr.svg", get(api_qr_svg))
        .route("/api/media", get(api_media))
        .route("/api/pair", post(api_pair))
        .route("/api/chats", get(api_chats))
        .route("/api/messages", get(api_messages))
        .route("/api/send", post(api_send))
        .route("/api/pin", post(api_pin))
        .route("/api/trust", get(api_trust))
        .route("/api/vault", get(api_vault))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("gagal bind loopback 127.0.0.1");
    let addr = listener.local_addr().expect("local addr");
    let url = format!("http://{addr}/");
    println!("Kilat Desktop berjalan lokal di {url}");
    open_native_window(&url);

    axum::serve(listener, app).await.expect("server error");
}
