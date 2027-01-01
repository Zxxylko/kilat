//! Shared wire DTOs, WebSocket frame contracts, and encrypted inner MLS payloads for Kilat.
//!
//! Security boundary:
//! - Outer REST & WebSocket frames (`RegisterRequest`, `ClientWsFrame`, `ServerWsFrame`, etc.)
//!   carry ONLY public keys, opaque MLS KeyPackages, routing IDs, and opaque ciphertext.
//! - `MlsAppPayload` and `EncryptedAttachmentMeta` NEVER travel in plaintext over HTTP/WS;
//!   they are serialized exclusively inside OpenMLS application message ciphertexts.

use std::fmt;
use std::str::FromStr;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Maximum encrypted media blob size in v1 (50 MiB, matching `schema.sql`).
pub const MAX_MEDIA_BYTES: usize = 52_428_800;

/// Minimum batch of unused OpenMLS KeyPackages maintained per device.
pub const MIN_KEY_PACKAGES_BATCH: usize = 10;

/// Default server TTL for un-ACKed offline envelopes (30 days in milliseconds).
pub const ENVELOPE_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1_000;

/// Maximum clock skew accepted for signed login challenges (5 minutes).
pub const LOGIN_CHALLENGE_MAX_SKEW_MS: i64 = 5 * 60 * 1_000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    #[error("invalid handle '{0}': must be 2..=32 ASCII lowercase letters, digits, '_', '.', or '-'")]
    InvalidHandle(String),
    #[error("invalid envelope kind '{0}'")]
    InvalidEnvelopeKind(String),
    #[error("invalid delivery status '{0}'")]
    InvalidDeliveryStatus(String),
    #[error("invalid base64 payload")]
    InvalidBase64,
}

/// Normalizes and validates a user handle (`[a-z0-9_.-]{2,32}`).
pub fn normalize_and_validate_handle(raw: &str) -> Result<String, ProtoError> {
    let trimmed = raw.trim().trim_start_matches('@').to_ascii_lowercase();
    let len = trimmed.len();
    if !(2..=32).contains(&len) {
        return Err(ProtoError::InvalidHandle(raw.to_string()));
    }
    let valid_chars = trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'));
    if !valid_chars {
        return Err(ProtoError::InvalidHandle(raw.to_string()));
    }
    Ok(trimmed)
}

/// Builds the canonical message signed by a device's Ed25519 key for `POST /v1/auth/login`.
pub fn login_challenge_bytes(device_id: &str, timestamp_ms: i64) -> Vec<u8> {
    format!("kilat-login-v1:{device_id}:{timestamp_ms}").into_bytes()
}

pub fn b64_encode(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn b64_decode(encoded: &str) -> Result<Vec<u8>, ProtoError> {
    B64.decode(encoded.trim()).map_err(|_| ProtoError::InvalidBase64)
}

// ============================================================================
// Core Enums
// ============================================================================

/// Kind of opaque MLS envelope routed by `kilat-server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvelopeKind {
    Welcome,
    Commit,
    App,
}

impl EnvelopeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::Commit => "commit",
            Self::App => "app",
        }
    }
}

impl fmt::Display for EnvelopeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for EnvelopeKind {
    type Err = ProtoError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "welcome" => Ok(Self::Welcome),
            "commit" => Ok(Self::Commit),
            "app" => Ok(Self::App),
            other => Err(ProtoError::InvalidEnvelopeKind(other.to_string())),
        }
    }
}

/// Client-side message delivery lifecycle (`queued` -> `sent` -> `delivered` -> `read` / `failed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryStatus {
    Queued,
    Sent,
    Delivered,
    Read,
    Failed,
}

impl DeliveryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Sent => "sent",
            Self::Delivered => "delivered",
            Self::Read => "read",
            Self::Failed => "failed",
        }
    }
}

impl fmt::Display for DeliveryStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DeliveryStatus {
    type Err = ProtoError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "queued" => Ok(Self::Queued),
            "sent" => Ok(Self::Sent),
            "delivered" => Ok(Self::Delivered),
            "read" => Ok(Self::Read),
            "failed" => Ok(Self::Failed),
            other => Err(ProtoError::InvalidDeliveryStatus(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversationKind {
    Dm,
    Group,
}

impl ConversationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dm => "dm",
            Self::Group => "group",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptKind {
    Delivered,
    Read,
}

// ============================================================================
// REST DTOs (Flows F01 & F03)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub handle: String,
    pub display_name: String,
    pub device_name: String,
    /// Base64-encoded 32-byte Ed25519 public key.
    pub identity_pub: String,
    /// Optional server invite code for private self-hosted deployments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub user_id: String,
    pub device_id: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub device_id: String,
    pub timestamp: i64,
    /// Base64-encoded Ed25519 signature over `login_challenge_bytes(device_id, timestamp)`.
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub user_id: String,
    pub device_id: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadKeyPackagesRequest {
    /// Base64-encoded TLS-serialized OpenMLS `KeyPackage` items.
    pub packages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadKeyPackagesResponse {
    pub uploaded: usize,
    pub available_total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyPackageStatusResponse {
    pub available: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimedDeviceKeyPackage {
    pub device_id: String,
    pub device_name: String,
    /// Base64-encoded 32-byte Ed25519 identity public key pinned for this device.
    pub identity_pub: String,
    /// Base64-encoded TLS-serialized OpenMLS `KeyPackage`.
    pub key_package: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimKeyPackagesResponse {
    pub user_id: String,
    pub handle: String,
    pub display_name: String,
    pub devices: Vec<ClaimedDeviceKeyPackage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicDeviceInfo {
    pub device_id: String,
    pub device_name: String,
    pub identity_pub: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicProfileResponse {
    pub user_id: String,
    pub handle: String,
    pub display_name: String,
    pub devices: Vec<PublicDeviceInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaUploadResponse {
    pub blob_id: String,
    pub sha256: String,
    pub size: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiErrorResponse {
    pub code: String,
    pub message: String,
}

// ============================================================================
// WebSocket Relay Frames (Flow F02)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientWsFrame {
    Send {
        msg_id: String,
        to_device_id: String,
        /// SHA-256 hex of MLS group_id (opaque to server).
        group_id_hash: String,
        kind: EnvelopeKind,
        /// Base64-encoded opaque OpenMLS ciphertext (`Welcome` or `MlsMessageOut`).
        ciphertext: String,
    },
    Ack {
        envelope_id: i64,
    },
    Ping {
        ts: i64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerWsFrame {
    SentAck {
        msg_id: String,
        server_ts: i64,
        /// Monotonic per-group sequence number assigned by server for `commit` envelopes.
        #[serde(skip_serializing_if = "Option::is_none")]
        commit_seq: Option<i64>,
    },
    Deliver {
        envelope_id: i64,
        msg_id: String,
        from_device_id: String,
        group_id_hash: String,
        kind: EnvelopeKind,
        ciphertext: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        commit_seq: Option<i64>,
        server_ts: i64,
    },
    Pong {
        ts: i64,
    },
    Error {
        #[serde(skip_serializing_if = "Option::is_none")]
        msg_id: Option<String>,
        code: String,
        message: String,
    },
}

// ============================================================================
// Encrypted Inner MLS Application Payload (End-to-End Encrypted ONLY)
// ============================================================================

/// Encrypted attachment metadata carried exclusively inside an OpenMLS application ciphertext.
/// Zeroized on drop so `file_key_b64` and `nonce_b64` do not linger on the heap.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct EncryptedAttachmentMeta {
    pub blob_id: String,
    pub file_name: String,
    pub mime_type: String,
    pub byte_size: usize,
    /// Hex SHA-256 of the encrypted ciphertext blob uploaded to `/v1/media`.
    pub sha256_hex: String,
    /// Base64-encoded 32-byte AES-256-GCM file key.
    pub file_key_b64: String,
    /// Base64-encoded 12-byte AES-256-GCM random nonce.
    pub nonce_b64: String,
}

/// Application payload serialized inside OpenMLS `create_message`.
/// Never visible to `kilat-server`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "payload_kind", rename_all = "snake_case")]
pub enum MlsAppPayload {
    Text {
        msg_id: String,
        sender_user_id: String,
        sender_handle: String,
        sender_display_name: String,
        /// Base64 Ed25519 identity pubkey of sender (cross-checked against MLS credential).
        sender_identity_pub: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_kind: Option<ConversationKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_title: Option<String>,
        body_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disappear_secs: Option<u64>,
        sent_at_ms: i64,
    },
    Media {
        msg_id: String,
        sender_user_id: String,
        sender_handle: String,
        sender_display_name: String,
        sender_identity_pub: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation_kind: Option<ConversationKind>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group_title: Option<String>,
        body_text: String,
        attachment: EncryptedAttachmentMeta,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disappear_secs: Option<u64>,
        sent_at_ms: i64,
    },
    Receipt {
        target_msg_id: String,
        sender_user_id: String,
        receipt: ReceiptKind,
        sent_at_ms: i64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_validation_accepts_clean_handles_and_rejects_bad_ones() {
        assert_eq!(normalize_and_validate_handle("@Zaidan_01").unwrap(), "zaidan_01");
        assert_eq!(normalize_and_validate_handle("alice.dev-2").unwrap(), "alice.dev-2");
        assert!(normalize_and_validate_handle("a").is_err());
        assert!(normalize_and_validate_handle("bad space").is_err());
        assert!(normalize_and_validate_handle("bad/slash").is_err());
    }

    #[test]
    fn ws_frames_roundtrip_json_cleanly() {
        let frame = ClientWsFrame::Send {
            msg_id: "550e8400-e29b-41d4-a716-446655440000".into(),
            to_device_id: "dev-2".into(),
            group_id_hash: "abcd1234".into(),
            kind: EnvelopeKind::App,
            ciphertext: b64_encode(b"opaque-mls-bytes"),
        };
        let json = serde_json::to_string(&frame).unwrap();
        assert!(json.contains("\"type\":\"send\""));
        assert!(json.contains("\"kind\":\"app\""));
        let decoded: ClientWsFrame = serde_json::from_str(&json).unwrap();
        match decoded {
            ClientWsFrame::Send { kind, ciphertext, .. } => {
                assert_eq!(kind, EnvelopeKind::App);
                assert_eq!(b64_decode(&ciphertext).unwrap(), b"opaque-mls-bytes");
            }
            _ => panic!("unexpected frame variant"),
        }
    }
}
