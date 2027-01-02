#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
//! `kilat-desktop`: Ultra-lightweight cross-platform desktop app for Windows & Linux
//! powered by `kilat-core` (WhatsApp E2EE + SQLCipher + Cyber Shield + Safe Vault + Kilat Together).
//!
//! Zero Electron, zero Node.js, zero cloud dependencies (~13 MB binary, ~30 MB RAM).
//! Serves an embedded offline macOS-parity UI strictly on `127.0.0.1:<ephemeral>` protected by a
//! per-launch 256-bit constant-time session token, and opens a native borderless app window.

mod win_tray;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use axum::extract::{DefaultBodyLimit, Query, State};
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
const EMBEDDED_ICON_ICO: &[u8] = include_bytes!("../assets/kilat.ico");
const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
const MAX_THUMB_BYTES: usize = 512 * 1024;

const BUILD_EPOCH_SECS: u64 = {
    // Parsed from compile-time `KILAT_BUILD_EPOCH` emitted by build.rs
    let bytes = env!("KILAT_BUILD_EPOCH").as_bytes();
    let mut val = 0u64;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b >= b'0' && b <= b'9' {
            val = val * 10 + (b - b'0') as u64;
        }
        i += 1;
    }
    val
};

struct AppState {
    client: Arc<KilatClient>,
    session_token: String,
    data_dir: PathBuf,
    update_cache: OnceLock<UpdateCheckDto>,
}

fn default_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("KILAT_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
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

fn decode_base64_simple(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let val = |c: u8| -> Result<u8, String> {
        match c {
            b'A'..=b'Z' => Ok(c - b'A'),
            b'a'..=b'z' => Ok(c - b'a' + 26),
            b'0'..=b'9' => Ok(c - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("invalid base64 char".into()),
        }
    };
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks_exact(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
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
    typing_entries: Vec<String>,
    incoming_call_id: Option<String>,
    incoming_call_from: Option<String>,
    incoming_call_jid: Option<String>,
    incoming_call_is_video: bool,
    revision: u64,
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
            typing_entries: s.typing_entries,
            incoming_call_id: s.incoming_call_id,
            incoming_call_from: s.incoming_call_from,
            incoming_call_jid: s.incoming_call_jid,
            incoming_call_is_video: s.incoming_call_is_video,
            revision: s.revision,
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

async fn api_wait(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<StatusResp>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let rev = params
        .get("rev")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let client = st.client.clone();
    let snap = tokio::task::spawn_blocking(move || client.wait_for_whatsapp_update(rev, 15_000))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(snap.into()))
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
    last_message_at: i64,
    last_preview: Option<String>,
    last_from_me: bool,
    pinned: bool,
    archived: bool,
    muted: bool,
    locked: bool,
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
            .map(|c| ChatDto {
                jid: c.jid,
                title: c.title,
                is_group: c.is_group,
                unread_count: c.unread_count,
                last_message_at: c.last_message_at,
                last_preview: c.last_preview,
                last_from_me: c.last_from_me,
                pinned: c.pinned,
                archived: c.archived,
                muted: c.muted,
                locked: c.locked,
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct OpenChatReq {
    phone: String,
}

async fn api_open_chat(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<OpenChatReq>,
) -> Result<Json<ChatDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let c = tokio::task::spawn_blocking(move || client.open_whatsapp_chat(req.phone))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(ChatDto {
        jid: c.jid,
        title: c.title,
        is_group: c.is_group,
        unread_count: c.unread_count,
        last_message_at: c.last_message_at,
        last_preview: c.last_preview,
        last_from_me: c.last_from_me,
        pinned: c.pinned,
        archived: c.archived,
        muted: c.muted,
        locked: c.locked,
    }))
}

#[derive(Serialize)]
struct ReactionDto {
    emoji: String,
    count: u32,
    from_me: bool,
}

#[derive(Serialize)]
struct MsgDto {
    id: String,
    sender_jid: String,
    sender_name: String,
    is_from_me: bool,
    body_text: String,
    deleted_original_body: Option<String>,
    timestamp: i64,
    status: String,
    is_edited: bool,
    quoted_sender: Option<String>,
    quoted_text: Option<String>,
    reactions: Vec<ReactionDto>,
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
        client.list_whatsapp_messages(jid, 60, None)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(
        msgs.into_iter()
            .map(|m| MsgDto {
                id: m.id,
                sender_jid: m.sender_jid,
                sender_name: m.sender_name,
                is_from_me: m.is_from_me,
                body_text: m.body_text,
                deleted_original_body: m.deleted_original_body,
                timestamp: m.timestamp,
                status: m.status,
                is_edited: m.is_edited,
                quoted_sender: m.quoted_sender,
                quoted_text: m.quoted_text,
                reactions: m
                    .reactions
                    .into_iter()
                    .map(|r| ReactionDto {
                        emoji: r.emoji,
                        count: r.count,
                        from_me: r.from_me,
                    })
                    .collect(),
                media_kind: m.media_kind,
                media_mime: m.media_mime,
                media_file_name: m.media_file_name,
                media_size: m.media_size,
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct SearchHitDto {
    message_id: String,
    chat_jid: String,
    chat_title: String,
    sender_name: String,
    body_text: String,
    timestamp: i64,
}

async fn api_search(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Vec<SearchHitDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let q = params.get("q").cloned().unwrap_or_default();
    if q.trim().len() < 2 {
        return Ok(Json(Vec::new()));
    }
    let client = st.client.clone();
    let hits = tokio::task::spawn_blocking(move || client.search_whatsapp_messages(q, 25))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        hits.into_iter()
            .map(|h| SearchHitDto {
                message_id: h.message_id,
                chat_jid: h.chat_jid,
                chat_title: h.chat_title,
                sender_name: h.sender_name,
                body_text: h.body_text,
                timestamp: h.timestamp,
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

fn safe_inline_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"OggS") {
        Some("audio/ogg")
    } else if bytes.starts_with(b"ID3") || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0) {
        Some("audio/mpeg")
    } else if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some("video/webm")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if &bytes[8..12] == b"M4A " {
            Some("audio/mp4")
        } else {
            Some("video/mp4")
        }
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

    if let Some(mime) = safe_inline_mime(&bytes) {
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
    quoted_id: Option<String>,
    quoted_sender: Option<String>,
    quoted_text: Option<String>,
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
    tokio::task::spawn_blocking(move || {
        if let Some(qid) = req.quoted_id.filter(|s| !s.is_empty()) {
            client.send_whatsapp_reply(
                req.jid,
                req.body,
                qid,
                req.quoted_sender.unwrap_or_default(),
                req.quoted_text.unwrap_or_default(),
            )
        } else {
            client.send_whatsapp_text(req.jid, req.body)
        }
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct SendMediaReq {
    jid: String,
    file_name: String,
    mime_type: String,
    data_b64: String,
    caption: Option<String>,
}

async fn api_send_media(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SendMediaReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let bytes =
        decode_base64_simple(&req.data_b64).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "file maksimal 25 MB".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || {
        client.send_whatsapp_media(
            req.jid,
            req.file_name,
            req.mime_type,
            bytes,
            req.caption.unwrap_or_default(),
        )
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct MsgActionReq {
    action: String, // "react" | "edit" | "revoke" | "evidence" | "promise"
    jid: String,
    msg_id: String,
    sender_jid: Option<String>,
    is_from_me: Option<bool>,
    text: Option<String>,
}

async fn api_msg_action(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<MsgActionReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || match req.action.as_str() {
        "react" => client.send_whatsapp_reaction(
            req.jid,
            req.msg_id,
            req.sender_jid.unwrap_or_default(),
            req.is_from_me.unwrap_or(false),
            req.text.unwrap_or_default(),
        ),
        "edit" => client.edit_whatsapp_message(req.jid, req.msg_id, req.text.unwrap_or_default()),
        "revoke" => client.revoke_whatsapp_message(req.jid, req.msg_id),
        "evidence" => client.save_evidence_item(
            req.jid,
            req.msg_id,
            "evidence".into(),
            "Disimpan dari Kilat Desktop".into(),
        ),
        "promise" => client
            .add_whatsapp_promise(req.jid, Some(req.msg_id), req.text.unwrap_or_default(), String::new())
            .map(|_| ()),
        _ => Ok(()),
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct ChatActionReq {
    action: String, // "pin" | "mute" | "archive" | "unread" | "lock"
    jid: String,
    value: bool,
}

async fn api_chat_action(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ChatActionReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || match req.action.as_str() {
        "pin" => client.set_whatsapp_chat_pinned(req.jid, req.value),
        "mute" => client.set_whatsapp_chat_muted(req.jid, req.value),
        "archive" => client.set_whatsapp_chat_archived(req.jid, req.value),
        "unread" => client.set_whatsapp_chat_unread(req.jid, req.value),
        "lock" => client.set_whatsapp_chat_locked(req.jid, req.value),
        _ => Ok(()),
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct ContactUpdateReq {
    jid: String,
    full_name: Option<String>,
    private_note: Option<String>,
    inner_circle: Option<bool>,
    safe_word: Option<String>,
    watchlist: Option<bool>,
}

async fn api_contact_update(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ContactUpdateReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(name) = req.full_name.filter(|s| !s.trim().is_empty()) {
            let _ = client.save_whatsapp_contact(req.jid.clone(), name);
        }
        if let Some(note) = req.private_note {
            let _ = client.save_whatsapp_memory_note(req.jid.clone(), note, true);
        }
        if let Some(ic) = req.inner_circle {
            if ic {
                let _ = client.set_inner_circle(
                    req.jid.clone(),
                    req.safe_word.unwrap_or_default(),
                    String::new(),
                );
            } else {
                let _ = client.remove_inner_circle(req.jid.clone());
            }
        }
        if let Some(wl) = req.watchlist {
            if wl {
                let _ = client.flag_watchlist(req.jid, "Ditandai dari Kilat Desktop".into());
            } else {
                let _ = client.remove_watchlist(req.jid);
            }
        }
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Serialize)]
struct InspectorDto {
    trust_score: u32,
    trust_level: String,
    is_inner_circle: bool,
    is_watchlisted: bool,
    safe_word_hint: String,
    streak_current: u32,
    streak_best: u32,
    streak_total: u32,
    streak_at_risk: bool,
    heatmap_counts: Vec<u32>,
    full_name: String,
    private_note: String,
    country_hint: String,
    total_messages: i64,
    deleted_count: i64,
    edited_count: i64,
    on_this_day: Vec<String>,
}

async fn api_inspector(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<InspectorDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let jid = params
        .get("jid")
        .cloned()
        .ok_or((StatusCode::BAD_REQUEST, "missing jid".into()))?;
    let client = st.client.clone();
    let dto = tokio::task::spawn_blocking(move || {
        let trust = client.evaluate_caller_trust(jid.clone());
        let streak = client.get_whatsapp_streak(jid.clone(), 7 * 3600).ok();
        let mem = client.get_whatsapp_memory_card(jid.clone());
        let dossier = client.get_sender_dossier(jid.clone());
        let otd = client
            .get_whatsapp_on_this_day(jid)
            .unwrap_or_default()
            .into_iter()
            .take(3)
            .map(|m| m.body_text)
            .collect();
        InspectorDto {
            trust_score: trust.score,
            trust_level: trust.level,
            is_inner_circle: trust.is_inner_circle,
            is_watchlisted: trust.is_watchlisted,
            safe_word_hint: trust.safe_word_hint,
            streak_current: streak.as_ref().map(|s| s.current_days).unwrap_or(0),
            streak_best: streak.as_ref().map(|s| s.best_days).unwrap_or(0),
            streak_total: streak.as_ref().map(|s| s.total_days).unwrap_or(0),
            streak_at_risk: streak.as_ref().map(|s| s.at_risk).unwrap_or(false),
            heatmap_counts: streak.map(|s| s.heatmap_counts).unwrap_or_default(),
            full_name: mem.full_name,
            private_note: mem.private_note,
            country_hint: dossier.country_hint,
            total_messages: dossier.total_messages,
            deleted_count: dossier.deleted_count,
            edited_count: dossier.edited_count,
            on_this_day: otd,
        }
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(dto))
}

#[derive(Serialize)]
struct VaultDto {
    kind: String,
    chat_jid: String,
    chat_title: String,
    message_id: String,
    media_kind: Option<String>,
    media_file_name: Option<String>,
    tag: String,
    original_text: String,
    current_text: String,
    timestamp: i64,
}

async fn api_vault(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Vec<VaultDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let filter = params.get("filter").cloned().unwrap_or_else(|| "all".into());
    let query = params.get("q").cloned().unwrap_or_default();
    let client = st.client.clone();
    let items = tokio::task::spawn_blocking(move || client.list_vault_items(filter, query))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        items
            .into_iter()
            .map(|v| VaultDto {
                kind: v.kind,
                chat_jid: v.chat_jid,
                chat_title: v.chat_title,
                message_id: v.message_id,
                media_kind: v.media_kind,
                media_file_name: v.media_file_name,
                tag: v.tag,
                original_text: v.original_text,
                current_text: v.current_text,
                timestamp: v.timestamp,
            })
            .collect(),
    ))
}

#[derive(Serialize)]
struct ToolsDto {
    promises: Vec<PromiseDto>,
    scheduled: Vec<ScheduledDto>,
    streaks: Vec<StreakBoardDto>,
}

#[derive(Serialize)]
struct PromiseDto {
    id: String,
    chat_title: String,
    summary: String,
    due_hint: String,
    done: bool,
}

#[derive(Serialize)]
struct ScheduledDto {
    id: String,
    chat_title: String,
    body_text: String,
    send_at_ms: i64,
    status: String,
}

#[derive(Serialize)]
struct StreakBoardDto {
    chat_jid: String,
    current_days: u32,
    best_days: u32,
    total_days: u32,
    at_risk: bool,
}

async fn api_tools(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<ToolsDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let dto = tokio::task::spawn_blocking(move || ToolsDto {
        promises: client
            .list_whatsapp_promises()
            .unwrap_or_default()
            .into_iter()
            .map(|p| PromiseDto {
                id: p.id,
                chat_title: p.chat_title,
                summary: p.summary,
                due_hint: p.due_hint,
                done: p.done,
            })
            .collect(),
        scheduled: client
            .list_scheduled_whatsapp_messages()
            .unwrap_or_default()
            .into_iter()
            .map(|s| ScheduledDto {
                id: s.id,
                chat_title: s.chat_title,
                body_text: s.body_text,
                send_at_ms: s.send_at_ms,
                status: s.status,
            })
            .collect(),
        streaks: client
            .list_whatsapp_streaks(7 * 3600)
            .unwrap_or_default()
            .into_iter()
            .map(|s| StreakBoardDto {
                chat_jid: s.chat_jid,
                current_days: s.current_days,
                best_days: s.best_days,
                total_days: s.total_days,
                at_risk: s.at_risk,
            })
            .collect(),
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(dto))
}

#[derive(Deserialize)]
struct ToolActionReq {
    action: String, // "toggle_promise" | "delete_promise" | "cancel_schedule" | "prune_vault" | "logout"
    id: Option<String>,
    done: Option<bool>,
}

async fn api_tool_action(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ToolActionReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || match req.action.as_str() {
        "toggle_promise" => {
            let _ = client.toggle_whatsapp_promise(req.id.unwrap_or_default(), req.done.unwrap_or(false));
        }
        "delete_promise" => {
            let _ = client.delete_whatsapp_promise(req.id.unwrap_or_default());
        }
        "cancel_schedule" => {
            let _ = client.cancel_scheduled_whatsapp_message(req.id.unwrap_or_default());
        }
        "prune_vault" => {
            let _ = client.prune_vault_older_than(30);
        }
        "logout" => {
            let _ = client.logout_whatsapp();
        }
        _ => {}
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Serialize)]
struct UrlXRayDto {
    host: String,
    is_https: bool,
    is_suspicious: bool,
    flags: Vec<String>,
}

#[derive(Deserialize)]
struct ScheduleReq {
    jid: String,
    body: String,
    send_at_ms: i64,
}

async fn api_schedule(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ScheduleReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || {
        client.schedule_whatsapp_message(req.jid, req.body, req.send_at_ms)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Serialize, Deserialize)]
struct SettingsDto {
    ghost_mode: bool,
    anti_delete_enabled: bool,
    api_enabled: bool,
    api_port: u16,
    webhook_url: String,
    webhook_secret: String,
}

async fn api_get_settings(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SettingsDto>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let s = st.client.get_whatsapp_settings();
    Ok(Json(SettingsDto {
        ghost_mode: s.ghost_mode,
        anti_delete_enabled: s.anti_delete_enabled,
        api_enabled: s.api_enabled,
        api_port: s.api_port,
        webhook_url: s.webhook_url,
        webhook_secret: s.webhook_secret,
    }))
}

async fn api_save_settings(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<SettingsDto>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || {
        client.save_whatsapp_settings(kilat_core::wa_store::WaFeatureSettings {
            ghost_mode: req.ghost_mode,
            anti_delete_enabled: req.anti_delete_enabled,
            api_enabled: req.api_enabled,
            api_port: req.api_port,
            webhook_url: req.webhook_url,
            webhook_secret: req.webhook_secret,
        })
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Serialize)]
struct RevisionDto {
    body_text: String,
    edited_at: i64,
}

async fn api_revisions(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Vec<RevisionDto>>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let jid = params.get("jid").cloned().unwrap_or_default();
    let msg_id = params.get("msg").cloned().unwrap_or_default();
    let client = st.client.clone();
    let revs = tokio::task::spawn_blocking(move || client.list_message_revisions(jid, msg_id))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        revs.into_iter()
            .map(|r| RevisionDto {
                body_text: r.old_body,
                edited_at: r.edited_at,
            })
            .collect(),
    ))
}

async fn api_icon_ico() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/x-icon"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        EMBEDDED_ICON_ICO,
    )
}

fn thumb_cache_path(data_dir: &std::path::Path, msg_id: &str) -> PathBuf {
    let safe: String = msg_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(96)
        .collect();
    data_dir.join("thumb_cache").join(format!("{safe}.jpg"))
}

async fn api_thumb(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let msg_id = params.get("msg").cloned().unwrap_or_default();
    if msg_id.is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let path = thumb_cache_path(&st.data_dir, &msg_id);
    match tokio::fs::read(&path).await {
        Ok(bytes) if !bytes.is_empty() => Ok((
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "private, max-age=86400"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            bytes,
        )
            .into_response()),
        _ => Err(StatusCode::NOT_FOUND),
    }
}

#[derive(Deserialize)]
struct ThumbPutReq {
    msg_id: String,
    data_b64: String,
}

async fn api_thumb_put(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<ThumbPutReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let bytes = decode_base64_simple(&req.data_b64).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    if bytes.is_empty() || bytes.len() > MAX_THUMB_BYTES {
        return Err((StatusCode::BAD_REQUEST, "invalid thumb size".into()));
    }
    let path = thumb_cache_path(&st.data_dir, &req.msg_id);
    if let Some(parent) = path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let _ = tokio::fs::write(&path, bytes).await;
    Ok(StatusCode::OK)
}

async fn api_shared_media(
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
    let msgs = tokio::task::spawn_blocking(move || client.list_whatsapp_messages(jid, 500, None))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_fp = std::collections::HashSet::new();
    let mut out = Vec::new();
    for m in msgs.into_iter().rev() {
        if !seen_ids.insert(m.id.clone()) {
            continue;
        }
        if let Some(ref kind) = m.media_kind {
            if !kind.is_empty() && m.media_size > 0 {
                let fp = format!(
                    "{}|{}|{}|{}|{}",
                    kind,
                    m.media_size,
                    m.media_file_name.as_deref().unwrap_or(""),
                    m.is_from_me,
                    m.timestamp / 3000
                );
                if !seen_fp.insert(fp) {
                    continue;
                }
            }
        }
        out.push(MsgDto {
            id: m.id,
            sender_jid: m.sender_jid,
            sender_name: m.sender_name,
            is_from_me: m.is_from_me,
            body_text: m.body_text,
            deleted_original_body: m.deleted_original_body,
            timestamp: m.timestamp,
            status: m.status,
            is_edited: m.is_edited,
            quoted_sender: m.quoted_sender,
            quoted_text: m.quoted_text,
            reactions: m
                .reactions
                .into_iter()
                .map(|r| ReactionDto {
                    emoji: r.emoji,
                    count: r.count,
                    from_me: r.from_me,
                })
                .collect(),
            media_kind: m.media_kind,
            media_mime: m.media_mime,
            media_file_name: m.media_file_name,
            media_size: m.media_size,
        });
    }
    Ok(Json(out))
}

#[derive(Serialize)]
struct CallStateDto {
    phase: String,
    last_error: Option<String>,
    incoming_call_id: Option<String>,
    incoming_call_from: Option<String>,
    incoming_call_jid: Option<String>,
    incoming_call_is_video: bool,
}

async fn api_call_state(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<CallStateDto>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let snap = st.client.whatsapp_snapshot();
    Ok(Json(CallStateDto {
        phase: st.client.get_whatsapp_call_phase(),
        last_error: st.client.get_whatsapp_call_last_error(),
        incoming_call_id: snap.incoming_call_id,
        incoming_call_from: snap.incoming_call_from,
        incoming_call_jid: snap.incoming_call_jid,
        incoming_call_is_video: snap.incoming_call_is_video,
    }))
}

#[derive(Deserialize)]
struct CallStartReq {
    jid: String,
    is_video: Option<bool>,
}

async fn api_call_start(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CallStartReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let is_video = req.is_video.unwrap_or(false);
    let client = st.client.clone();
    let call_id =
        tokio::task::spawn_blocking(move || client.start_whatsapp_call(req.jid, is_video))
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "call_id": call_id, "is_video": is_video })))
}

#[derive(Deserialize, Default)]
struct CallAcceptReq {
    is_video: Option<bool>,
}

async fn api_call_accept(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Option<Json<CallAcceptReq>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let is_video = body.and_then(|b| b.0.is_video).unwrap_or(false);
    let client = st.client.clone();
    let call_id = tokio::task::spawn_blocking(move || client.accept_whatsapp_call(is_video))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "call_id": call_id, "is_video": is_video })))
}

async fn api_call_reject(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.reject_whatsapp_call())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

async fn api_call_hangup(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<StatusCode, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let client = st.client.clone();
    let _ = tokio::task::spawn_blocking(move || client.hangup_whatsapp_call()).await;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct CallMuteReq {
    muted: bool,
}

async fn api_call_mute(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CallMuteReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.set_whatsapp_call_muted(req.muted))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

async fn api_call_audio_out(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let client = st.client.clone();
    let samples = tokio::task::spawn_blocking(move || client.pop_call_audio_pcm(80))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn api_call_audio_in(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if body.len() >= 2 {
        let mut samples = Vec::with_capacity(body.len() / 2);
        for chunk in body.chunks_exact(2) {
            samples.push(i16::from_le_bytes([chunk[0], chunk[1]]));
        }
        st.client.push_call_audio_pcm(samples);
    }
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct CallVideoToggleReq {
    enabled: bool,
}

async fn api_call_video_toggle(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<CallVideoToggleReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.set_whatsapp_call_video_enabled(req.enabled))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

async fn api_call_video_out(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let client = st.client.clone();
    let bytes = tokio::task::spawn_blocking(move || client.pop_call_video_h264(80))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn api_call_video_in(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<StatusCode, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !body.is_empty() {
        st.client.push_call_video_h264(body.to_vec());
    }
    Ok(StatusCode::OK)
}

#[derive(Serialize)]
struct AutostartDto {
    supported: bool,
    enabled: bool,
}

#[derive(Deserialize)]
struct AutostartReq {
    enabled: bool,
}

async fn api_get_autostart(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<AutostartDto>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(AutostartDto {
        supported: cfg!(target_os = "windows"),
        enabled: win_tray::is_autostart_enabled(),
    }))
}

async fn api_set_autostart(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<AutostartReq>,
) -> Result<Json<AutostartDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let enabled = win_tray::set_autostart_enabled(req.enabled)
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(Json(AutostartDto {
        supported: cfg!(target_os = "windows"),
        enabled,
    }))
}

#[derive(Serialize, Clone)]
struct UpdateCheckDto {
    update_available: bool,
    latest_tag: String,
    updated_at: String,
    download_url: String,
    release_url: String,
}

fn parse_iso8601_utc_epoch(s: &str) -> Option<u64> {
    // Format: YYYY-MM-DDTHH:MM:SSZ
    if s.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    let month: i64 = s.get(5..7)?.parse().ok()?;
    let day: i64 = s.get(8..10)?.parse().ok()?;
    let hour: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    // Howard Hinnant civil-from-days inverse
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    if days < 0 {
        return None;
    }
    Some((days as u64) * 86400 + (hour as u64) * 3600 + (min as u64) * 60 + (sec as u64))
}

fn fetch_latest_github_release() -> UpdateCheckDto {
    let fallback = UpdateCheckDto {
        update_available: false,
        latest_tag: env!("CARGO_PKG_VERSION").to_string(),
        updated_at: String::new(),
        download_url: "https://github.com/Zxxylko/kilat/releases/latest".into(),
        release_url: "https://github.com/Zxxylko/kilat/releases/latest".into(),
    };
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(6)))
        .build()
        .new_agent();
    let Ok(mut resp) = agent
        .get("https://api.github.com/repos/Zxxylko/kilat/releases/latest")
        .header("User-Agent", "Kilat-Desktop")
        .header("Accept", "application/vnd.github+json")
        .call()
    else {
        return fallback;
    };
    let Ok(body) = resp.body_mut().read_to_string() else {
        return fallback;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&body) else {
        return fallback;
    };
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("v1.0.0")
        .to_string();
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/Zxxylko/kilat/releases/latest")
        .to_string();
    let target_asset = if cfg!(target_os = "windows") {
        "Kilat-Windows-x64.exe"
    } else {
        "Kilat-Linux-x64"
    };
    let mut download_url = release_url.clone();
    let mut updated_at = val
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if let Some(assets) = val.get("assets").and_then(|a| a.as_array()) {
        for a in assets {
            if a.get("name").and_then(|n| n.as_str()) == Some(target_asset) {
                if let Some(dl) = a.get("browser_download_url").and_then(|u| u.as_str()) {
                    download_url = dl.to_string();
                }
                if let Some(u) = a.get("updated_at").and_then(|u| u.as_str()) {
                    updated_at = u.to_string();
                }
                break;
            }
        }
    }
    let remote_epoch = parse_iso8601_utc_epoch(&updated_at).unwrap_or(0);
    // 15-minute grace window so a freshly compiled release doesn't self-notify
    let update_available =
        BUILD_EPOCH_SECS > 0 && remote_epoch > BUILD_EPOCH_SECS.saturating_add(900);
    UpdateCheckDto {
        update_available,
        latest_tag: tag,
        updated_at,
        download_url,
        release_url,
    }
}

async fn api_update_check(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<UpdateCheckDto>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if let Some(cached) = st.update_cache.get() {
        return Ok(Json(cached.clone()));
    }
    let res = tokio::task::spawn_blocking(fetch_latest_github_release)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = st.update_cache.set(res.clone());
    Ok(Json(res))
}

fn cleanup_old_updater_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let mut old = exe.as_os_str().to_os_string();
        old.push(".old");
        let _ = std::fs::remove_file(PathBuf::from(old));
        let mut staging = exe.as_os_str().to_os_string();
        staging.push(".new");
        let _ = std::fs::remove_file(PathBuf::from(staging));
    }
}

fn download_and_swap_update() -> Result<PathBuf, String> {
    let info = fetch_latest_github_release();
    if !info.download_url.starts_with("https://github.com/Zxxylko/kilat/releases/download/") {
        return Err("URL aset rilis tidak tersedia untuk platform ini.".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("Gagal mendeteksi lokasi aplikasi: {e}"))?;
    let mut new_os = exe.as_os_str().to_os_string();
    new_os.push(".new");
    let new_path = PathBuf::from(new_os);
    let mut old_os = exe.as_os_str().to_os_string();
    old_os.push(".old");
    let old_path = PathBuf::from(old_os);

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(120)))
        .build()
        .new_agent();
    let mut resp = agent
        .get(&info.download_url)
        .header("User-Agent", "Kilat-Desktop-Updater")
        .call()
        .map_err(|e| format!("Gagal mengunduh pembaruan: {e}"))?;

    use std::io::Read;
    let mut reader = resp.body_mut().as_reader().take(80 * 1024 * 1024);
    let mut out = std::fs::File::create(&new_path)
        .map_err(|e| format!("Gagal menyiapkan file pembaruan (coba pindahkan Kilat ke folder non-sistem): {e}"))?;
    let written = std::io::copy(&mut reader, &mut out)
        .map_err(|e| format!("Unduhan terputus: {e}"))?;
    drop(out);

    if written < 4 * 1024 * 1024 {
        let _ = std::fs::remove_file(&new_path);
        return Err("File pembaruan tidak lengkap atau rusak.".into());
    }

    // Verify executable magic bytes before replacing current binary
    let mut magic = [0u8; 4];
    {
        let mut f = std::fs::File::open(&new_path).map_err(|e| e.to_string())?;
        std::io::Read::read_exact(&mut f, &mut magic).map_err(|e| e.to_string())?;
    }
    #[cfg(target_os = "windows")]
    if &magic[..2] != b"MZ" {
        let _ = std::fs::remove_file(&new_path);
        return Err("Header binary Windows (.exe) tidak valid.".into());
    }
    #[cfg(target_os = "linux")]
    if &magic != b"\x7fELF" {
        let _ = std::fs::remove_file(&new_path);
        return Err("Header binary Linux (ELF) tidak valid.".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new_path, std::fs::Permissions::from_mode(0o755));
    }

    let _ = std::fs::remove_file(&old_path);
    std::fs::rename(&exe, &old_path)
        .map_err(|e| {
            let _ = std::fs::remove_file(&new_path);
            format!("Gagal mengganti binary lama: {e}")
        })?;
    if let Err(e) = std::fs::rename(&new_path, &exe) {
        let _ = std::fs::rename(&old_path, &exe);
        return Err(format!("Gagal memasang binary baru (rollback aman): {e}"));
    }
    Ok(exe)
}

async fn api_update_install(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let exe = tokio::task::spawn_blocking(download_and_swap_update)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(650));
        let _ = std::process::Command::new(&exe).spawn();
        std::process::exit(0);
    });

    Ok(Json(serde_json::json!({
        "ok": true,
        "message": "Pembaruan selesai! Kilat sedang restart otomatis..."
    })))
}

#[derive(Deserialize)]
struct LocalBackupExportReq {
    password: String,
}

async fn api_local_backup_export(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LocalBackupExportReq>,
) -> Result<Response, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let data_dir = st.data_dir.clone();
    let password = req.password;
    let archive = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let mut files = std::collections::BTreeMap::new();
        for name in ["wa_messages.db", "wa_signal.db"] {
            let p = data_dir.join(name);
            if let Ok(bytes) = std::fs::read(&p) {
                files.insert(name.to_string(), bytes);
            }
        }
        let cache_dir = data_dir.join("media_cache");
        if let Ok(entries) = std::fs::read_dir(&cache_dir) {
            let mut media_entries: Vec<(String, PathBuf, std::time::SystemTime)> = entries
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) != Some("enc") {
                        return None;
                    }
                    let fname = p.file_name()?.to_str()?.to_string();
                    let mtime = e
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    Some((fname, p, mtime))
                })
                .collect();
            media_entries.sort_by(|a, b| b.2.cmp(&a.2));
            let mut media_total: usize = 0;
            const MAX_LOCAL_MEDIA_BYTES: usize = 200 * 1024 * 1024;
            for (fname, path, _) in media_entries {
                if let Ok(bytes) = std::fs::read(&path) {
                    if media_total.saturating_add(bytes.len()) > MAX_LOCAL_MEDIA_BYTES {
                        continue;
                    }
                    media_total = media_total.saturating_add(bytes.len());
                    files.insert(format!("media_cache/{fname}"), bytes);
                }
            }
        }
        if files.is_empty() {
            return Err("Belum ada data lokal untuk diekspor.".into());
        }
        kilat_core::gdrive_backup::pack_and_encrypt_backup(&files, &password)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"kilat-backup.kilatbackup\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        archive,
    )
        .into_response())
}

#[derive(Deserialize)]
struct LocalBackupImportReq {
    password: String,
    data_b64: String,
}

async fn api_local_backup_import(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<LocalBackupImportReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let archive = decode_base64_simple(&req.data_b64)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("file tidak valid: {e}")))?;
    let data_dir = st.data_dir.clone();
    let password = req.password;
    let msg = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let files = kilat_core::gdrive_backup::decrypt_and_unpack_backup(&archive, &password)
            .map_err(|e| e.to_string())?;
        let mut restored_db = 0usize;
        for name in ["wa_messages.db", "wa_signal.db"] {
            if let Some(bytes) = files.get(name) {
                let dest = data_dir.join(name);
                let tmp = data_dir.join(format!("{name}.restore"));
                std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_file(data_dir.join(format!("{name}-wal")));
                let _ = std::fs::remove_file(data_dir.join(format!("{name}-shm")));
                std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
                restored_db += 1;
            }
        }
        let mut restored_media = 0usize;
        let cache_dir = data_dir.join("media_cache");
        for (key, bytes) in &files {
            if let Some(fname) = key.strip_prefix("media_cache/") {
                let valid = fname.ends_with(".enc")
                    && !fname.contains('/')
                    && !fname.contains('\\')
                    && !fname.contains("..")
                    && fname.len() > 4
                    && fname[..fname.len() - 4]
                        .chars()
                        .all(|c| c.is_ascii_hexdigit());
                if valid {
                    let _ = std::fs::create_dir_all(&cache_dir);
                    if std::fs::write(cache_dir.join(fname), bytes).is_ok() {
                        restored_media += 1;
                    }
                }
            }
        }
        Ok(format!(
            "Berhasil memulihkan {restored_db} database & {restored_media} media terenkripsi. Silakan buka ulang Kilat."
        ))
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e))?;

    Ok(Json(serde_json::json!({ "message": msg })))
}

#[derive(Serialize)]
struct GDriveCombinedDto {
    configured: bool,
    connected: bool,
    client_id: String,
    account_email: String,
    last_backup_at_ms: i64,
    last_backup_size: u64,
    cache_files: u64,
    cache_bytes: u64,
    cache_max_bytes: u64,
}

async fn api_gdrive_status(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<GDriveCombinedDto>, StatusCode> {
    if !verify_token(&headers, &st.session_token) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let client = st.client.clone();
    let dto = tokio::task::spawn_blocking(move || {
        let g = client.get_gdrive_status();
        let c = client.get_media_cache_stats();
        GDriveCombinedDto {
            configured: g.configured,
            connected: g.connected,
            client_id: g.client_id,
            account_email: g.account_email,
            last_backup_at_ms: g.last_backup_at_ms,
            last_backup_size: g.last_backup_size,
            cache_files: c.file_count,
            cache_bytes: c.total_bytes,
            cache_max_bytes: c.max_bytes,
        }
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(dto))
}

#[derive(Deserialize)]
struct GDriveConfigReq {
    client_id: String,
    client_secret: Option<String>,
}

async fn api_gdrive_config(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<GDriveConfigReq>,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || {
        client.configure_gdrive_oauth(req.client_id, req.client_secret.unwrap_or_default())
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

async fn api_gdrive_connect(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let res = tokio::task::spawn_blocking(move || client.connect_gdrive_oauth())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "connected": res.connected,
        "account_email": res.account_email
    })))
}

async fn api_gdrive_disconnect(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.disconnect_gdrive())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
struct GDrivePasswordReq {
    password: String,
}

async fn api_gdrive_backup(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<GDrivePasswordReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let res = tokio::task::spawn_blocking(move || client.backup_to_gdrive(req.password))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "last_backup_at_ms": res.last_backup_at_ms,
        "last_backup_size": res.last_backup_size
    })))
}

async fn api_gdrive_restore(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req): Json<GDrivePasswordReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    let msg = tokio::task::spawn_blocking(move || client.restore_from_gdrive(req.password))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "message": msg })))
}

async fn api_media_cache_clear(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<StatusCode, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let client = st.client.clone();
    tokio::task::spawn_blocking(move || client.clear_media_cache())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::OK)
}

async fn api_url_xray(
    State(st): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<UrlXRayDto>, (StatusCode, String)> {
    if !verify_token(&headers, &st.session_token) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let url = params.get("url").cloned().unwrap_or_default();
    let client = st.client.clone();
    let r = tokio::task::spawn_blocking(move || client.inspect_url_offline(url))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(UrlXRayDto {
        host: r.host,
        is_https: r.is_https,
        is_suspicious: r.is_suspicious,
        flags: r.flags,
    }))
}

fn open_native_window(url: &str) {
    #[cfg(target_os = "windows")]
    {
        let app_arg = format!("--app={url}");
        let size_arg = "--window-size=1240,800";
        let launched = std::process::Command::new("msedge")
            .args([&app_arg, size_arg])
            .spawn()
            .is_ok()
            || std::process::Command::new("chrome")
                .args([&app_arg, size_arg])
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
    cleanup_old_updater_binary();
    let data_dir = default_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let client = KilatClient::open_with_keychain(
        "default".to_string(),
        data_dir.to_string_lossy().to_string(),
    )
    .expect("gagal membuka database SQLCipher lokal");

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
        data_dir,
        update_cache: OnceLock::new(),
    });

    let app = Router::new()
        .route("/", get(index_handler))
        .route("/favicon.ico", get(api_icon_ico))
        .route("/api/icon.ico", get(api_icon_ico))
        .route("/api/status", get(api_status))
        .route("/api/wait", get(api_wait))
        .route("/api/qr.svg", get(api_qr_svg))
        .route("/api/media", get(api_media))
        .route("/api/thumb", get(api_thumb))
        .route("/api/thumb-put", post(api_thumb_put))
        .route("/api/shared-media", get(api_shared_media))
        .route("/api/pair", post(api_pair))
        .route("/api/chats", get(api_chats))
        .route("/api/open-chat", post(api_open_chat))
        .route("/api/messages", get(api_messages))
        .route("/api/search", get(api_search))
        .route("/api/send", post(api_send))
        .route("/api/send-media", post(api_send_media))
        .route("/api/schedule", post(api_schedule))
        .route("/api/settings", get(api_get_settings).post(api_save_settings))
        .route("/api/msg-action", post(api_msg_action))
        .route("/api/chat-action", post(api_chat_action))
        .route("/api/contact-update", post(api_contact_update))
        .route("/api/inspector", get(api_inspector))
        .route("/api/vault", get(api_vault))
        .route("/api/tools", get(api_tools))
        .route("/api/tool-action", post(api_tool_action))
        .route("/api/revisions", get(api_revisions))
        .route("/api/url-xray", get(api_url_xray))
        .route("/api/call/state", get(api_call_state))
        .route("/api/call/start", post(api_call_start))
        .route("/api/call/accept", post(api_call_accept))
        .route("/api/call/reject", post(api_call_reject))
        .route("/api/call/hangup", post(api_call_hangup))
        .route("/api/call/mute", post(api_call_mute))
        .route("/api/call/audio-out", get(api_call_audio_out))
        .route("/api/call/audio-in", post(api_call_audio_in))
        .route("/api/call/video-toggle", post(api_call_video_toggle))
        .route("/api/call/video-out", get(api_call_video_out))
        .route("/api/call/video-in", post(api_call_video_in))
        .route("/api/autostart", get(api_get_autostart).post(api_set_autostart))
        .route("/api/update-check", get(api_update_check))
        .route("/api/update-install", post(api_update_install))
        .route("/api/backup/export", post(api_local_backup_export))
        .route("/api/backup/import", post(api_local_backup_import))
        .route("/api/gdrive/status", get(api_gdrive_status))
        .route("/api/gdrive/config", post(api_gdrive_config))
        .route("/api/gdrive/connect", post(api_gdrive_connect))
        .route("/api/gdrive/disconnect", post(api_gdrive_disconnect))
        .route("/api/gdrive/backup", post(api_gdrive_backup))
        .route("/api/gdrive/restore", post(api_gdrive_restore))
        .route("/api/media-cache/clear", post(api_media_cache_clear))
        .layer(DefaultBodyLimit::max(36 * 1024 * 1024))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("gagal bind loopback 127.0.0.1");
    let addr = listener.local_addr().expect("local addr");
    let url = format!("http://{addr}/");
    println!("Kilat Desktop berjalan lokal di {url}");
    #[cfg(target_os = "windows")]
    win_tray::spawn_tray(url.clone());

    let start_in_tray = std::env::args().any(|a| a == "--tray");
    if !start_in_tray {
        open_native_window(&url);
    }

    axum::serve(listener, app).await.expect("server error");
}
