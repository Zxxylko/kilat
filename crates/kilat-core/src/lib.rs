#![recursion_limit = "512"]
//! `kilat-core`: Headless Rust E2EE engine for Kilat (macOS 27 SwiftUI via UniFFI + CLI).
//!
//! Exposes coarse-grained, thread-safe domain operations (`KilatClient`) backed by:
//! - WhatsApp Multi-Device Companion engine (`whatsapp-rust` Signal/Noise E2EE + QR/Pair-Code linking)
//! - OpenMLS (RFC 9420) 1-on-1 & group E2EE with directory-verified credentials (`B-01`)
//! - AES-256-GCM per-file media encryption & Argon2id + AES-256-GCM encrypted backup export/import
//! - SQLCipher AES-256 (`secure_delete = ON`) encrypted local storage + SQLite FTS5 offline search
//! - macOS Keychain secret storage (`security-framework`) & strict TLS 1.3 transport

pub mod api_server;
#[cfg(feature = "self-hosted")]
pub mod crypto;
pub mod cyber_dossier;
pub mod cyber_shield;
pub mod error;
pub mod gdrive_backup;
pub mod keychain;
#[cfg(feature = "self-hosted")]
pub mod network;
#[cfg(feature = "self-hosted")]
pub mod storage;
#[cfg(feature = "voip")]
pub mod voip_bridge;
pub mod wa_store;
pub mod whatsapp;

#[cfg(feature = "self-hosted")]
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
#[cfg(feature = "self-hosted")]
use std::time::Duration;

#[cfg(feature = "self-hosted")]
use kilat_proto::{
    b64_decode, b64_encode, normalize_and_validate_handle, ClientWsFrame, ConversationKind,
    DeliveryStatus, EncryptedAttachmentMeta, EnvelopeKind, LoginRequest, MlsAppPayload,
    ReceiptKind, RegisterRequest, ServerWsFrame, ENVELOPE_TTL_MS, MIN_KEY_PACKAGES_BATCH,
};
#[cfg(feature = "self-hosted")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "self-hosted")]
use tokio::sync::Mutex as AsyncMutex;
#[cfg(feature = "self-hosted")]
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(feature = "self-hosted")]
use crate::crypto::{
    compute_group_id_hash, compute_safety_number_multi, decrypt_media_attachment,
    derive_backup_key_argon2id, encrypt_media_attachment, DecryptedMlsOutcome, MlsCryptoEngine,
    MlsMemberIdentity,
};
use crate::cyber_dossier::{
    AttachmentXRayReport, LinkXRayReport, MessageRevision, SenderDossier, VaultItem,
};
use crate::cyber_shield::{
    CallerTrustReport, InnerCircleEntry, MessageRiskReport, WatchlistEntry,
};
use crate::error::KilatError;
#[cfg(not(target_os = "macos"))]
use crate::keychain::LocalKeyFileStore;
#[cfg(target_os = "macos")]
use crate::keychain::MacOsKeychainStore;
use crate::keychain::{MemorySecretStore, SecretStore};
#[cfg(feature = "self-hosted")]
use crate::network::{
    run_ws_realtime_listen, run_ws_sync_round, validate_and_normalize_server_url, RelayHttpClient,
};
#[cfg(feature = "self-hosted")]
use crate::storage::{
    now_ms, AccountSummary, AttachmentSummary, ContactRecord, ConversationSummary,
    EncryptedStorage, MessageRecord, SearchHit, StoredAttachmentSecrets,
};
use crate::wa_store::{
    WaChat, WaFeatureSettings, WaMemoryCard, WaMessage, WaPromiseItem, WaScheduledMessage,
    WaSearchHit, WaStreakInfo,
};
use crate::whatsapp::{WaSessionSnapshot, WhatsAppEngine};

uniffi::setup_scaffolding!();

/// Sanitizes untrusted or local attachment filenames (`K-06`):
/// - Strips all directory path components (`/` and `\`)
/// - Strips leading dots (no hidden files like `.zshrc`) and control/NUL characters
/// - Truncates safely to 128 characters, falling back to `"attachment.bin"`
pub fn sanitize_attachment_filename(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '\0'))
        .collect::<String>()
        .trim()
        .trim_start_matches('.')
        .chars()
        .take(128)
        .collect();
    if cleaned.is_empty() {
        "attachment.bin".to_string()
    } else {
        cleaned
    }
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Clone, uniffi::Record)]
pub struct SyncReport {
    pub sent_frames: u32,
    pub received_messages: u32,
    pub merged_commits: u32,
    pub receipts_processed: u32,
    pub expired_purged: u32,
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Clone, uniffi::Record)]
pub struct SafetyNumberInfo {
    pub peer_handle: String,
    pub safety_number: String,
    pub qr_payload: String,
    pub verified: bool,
    pub key_changed_warning: bool,
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Serialize, Deserialize)]
struct BackupSnapshotV1 {
    version: u32,
    exported_at: i64,
    contacts: Vec<BackupContactEntry>,
    conversations: Vec<BackupConversationEntry>,
    messages: Vec<BackupMessageEntry>,
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Serialize, Deserialize)]
struct BackupContactEntry {
    user_id: String,
    handle: String,
    display_name: String,
    identity_pub_hex: String,
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Serialize, Deserialize)]
struct BackupConversationEntry {
    id: String,
    kind: String,
    title: String,
    peer_user_id: Option<String>,
    disappear_secs: Option<i64>,
}

#[cfg(feature = "self-hosted")]
#[derive(Debug, Serialize, Deserialize)]
struct BackupMessageEntry {
    id: String,
    conversation_id: String,
    sender_user_id: String,
    is_outgoing: bool,
    body_text: String,
    reply_to_id: Option<String>,
    status: String,
    created_at: i64,
}

/// High-level client engine shared by SwiftUI (via UniFFI) and `kilat-cli`.
#[derive(uniffi::Object)]
pub struct KilatClient {
    profile: String,
    secrets: Arc<dyn SecretStore>,
    #[cfg(feature = "self-hosted")]
    storage: EncryptedStorage,
    #[cfg(feature = "self-hosted")]
    mls: MlsCryptoEngine,
    /// Serializes OpenMLS ratchet/epoch mutations across concurrent background sync & user sends (`K-08`).
    #[cfg(feature = "self-hosted")]
    mls_lock: AsyncMutex<()>,
    wa: Arc<WhatsAppEngine>,
    runtime: tokio::runtime::Runtime,
}

#[uniffi::export]
impl KilatClient {
    /// Opens `KilatClient` using the platform secret store (macOS Keychain on macOS,
    /// restricted `0600` local key store on Android / Windows / Linux).
    #[uniffi::constructor]
    pub fn open_with_keychain(profile: String, data_dir: String) -> Result<Arc<Self>, KilatError> {
        let dir = PathBuf::from(&data_dir);
        #[cfg(target_os = "macos")]
        let store: Arc<dyn SecretStore> = Arc::new(MacOsKeychainStore);
        #[cfg(not(target_os = "macos"))]
        let store: Arc<dyn SecretStore> = Arc::new(LocalKeyFileStore::new(dir.clone()));
        Self::open_internal(profile, dir, store)
    }

    /// Opens `KilatClient` with an explicit 32-byte hex key held exclusively in RAM (`Zeroizing`, `B-11`).
    #[uniffi::constructor]
    pub fn open_with_ephemeral_key(
        profile: String,
        data_dir: String,
        key_hex: String,
    ) -> Result<Arc<Self>, KilatError> {
        let zero_hex = Zeroizing::new(key_hex);
        let decoded = Zeroizing::new(hex::decode(zero_hex.trim()).map_err(|_| {
            KilatError::ValidationError {
                detail: "key_hex must be 64 valid hex characters".into(),
            }
        })?);
        let mut key_arr = Zeroizing::new([0u8; 32]);
        if decoded.len() != 32 {
            return Err(KilatError::ValidationError {
                detail: "key_hex must decode to 32 bytes".into(),
            });
        }
        key_arr.copy_from_slice(&decoded);
        let store = Arc::new(MemorySecretStore::with_fixed_key(&profile, *key_arr));
        Self::open_internal(profile, PathBuf::from(data_dir), store)
    }

    // ------------------------------------------------------------------------
    // WhatsApp Multi-Device Companion Operations (UniFFI — Always Enabled)
    // ------------------------------------------------------------------------

    pub fn start_whatsapp(&self, force_restart: bool) -> Result<WaSessionSnapshot, KilatError> {
        self.runtime
            .block_on(self.wa.start_session(None, force_restart))
    }

    pub fn start_whatsapp_pair_code(
        &self,
        phone_number: String,
    ) -> Result<WaSessionSnapshot, KilatError> {
        self.runtime
            .block_on(self.wa.start_session(Some(phone_number), false))
    }

    pub fn whatsapp_snapshot(&self) -> WaSessionSnapshot {
        self.wa.snapshot()
    }

    pub fn wait_for_whatsapp_update(
        &self,
        since_revision: u64,
        timeout_ms: u64,
    ) -> WaSessionSnapshot {
        self.runtime
            .block_on(self.wa.wait_for_update(since_revision, timeout_ms))
    }

    pub fn list_whatsapp_chats(&self) -> Result<Vec<WaChat>, KilatError> {
        self.wa.list_chats()
    }

    pub fn list_whatsapp_messages(
        &self,
        chat_jid: String,
        limit: u32,
        before_ts: Option<i64>,
    ) -> Result<Vec<WaMessage>, KilatError> {
        self.wa.list_messages(&chat_jid, limit, before_ts)
    }

    pub fn search_whatsapp_messages(
        &self,
        query: String,
        limit: u32,
    ) -> Result<Vec<WaSearchHit>, KilatError> {
        self.wa.search_messages(&query, limit)
    }

    pub fn open_whatsapp_chat(&self, phone_or_jid: String) -> Result<WaChat, KilatError> {
        self.wa.ensure_chat(&phone_or_jid)
    }

    pub fn send_whatsapp_text(
        &self,
        chat_or_phone: String,
        body_text: String,
    ) -> Result<WaMessage, KilatError> {
        self.runtime
            .block_on(self.wa.send_text(&chat_or_phone, &body_text))
    }

    pub fn send_whatsapp_reply(
        &self,
        chat_or_phone: String,
        body_text: String,
        quoted_id: String,
        quoted_sender_jid: String,
        quoted_text: String,
    ) -> Result<WaMessage, KilatError> {
        self.runtime.block_on(self.wa.send_reply(
            &chat_or_phone,
            &body_text,
            &quoted_id,
            &quoted_sender_jid,
            &quoted_text,
        ))
    }

    pub fn send_whatsapp_reaction(
        &self,
        chat_jid: String,
        message_id: String,
        sender_jid: String,
        target_from_me: bool,
        emoji: String,
    ) -> Result<(), KilatError> {
        self.runtime.block_on(self.wa.send_reaction(
            &chat_jid,
            &message_id,
            &sender_jid,
            target_from_me,
            &emoji,
        ))
    }

    pub fn edit_whatsapp_message(
        &self,
        chat_jid: String,
        message_id: String,
        new_text: String,
    ) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.edit_message(&chat_jid, &message_id, &new_text))
    }

    pub fn revoke_whatsapp_message(
        &self,
        chat_jid: String,
        message_id: String,
    ) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.revoke_message(&chat_jid, &message_id))
    }

    pub fn set_whatsapp_chat_pinned(&self, chat_jid: String, pinned: bool) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.set_chat_pinned(&chat_jid, pinned))
    }

    pub fn set_whatsapp_chat_archived(
        &self,
        chat_jid: String,
        archived: bool,
    ) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.set_chat_archived(&chat_jid, archived))
    }

    pub fn set_whatsapp_chat_muted(&self, chat_jid: String, muted: bool) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.set_chat_muted(&chat_jid, muted))
    }

    pub fn set_whatsapp_chat_unread(&self, chat_jid: String, unread: bool) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.set_chat_unread(&chat_jid, unread))
    }

    pub fn fetch_whatsapp_profile_picture_url(
        &self,
        chat_jid: String,
    ) -> Result<Option<String>, KilatError> {
        self.runtime
            .block_on(self.wa.fetch_profile_picture_url(&chat_jid))
    }

    pub fn send_whatsapp_media(
        &self,
        chat_or_phone: String,
        file_name: String,
        mime_type: String,
        bytes: Vec<u8>,
        caption: String,
    ) -> Result<WaMessage, KilatError> {
        self.runtime.block_on(
            self.wa
                .send_media(&chat_or_phone, &file_name, &mime_type, bytes, &caption),
        )
    }

    pub fn download_whatsapp_media(
        &self,
        chat_jid: String,
        message_id: String,
    ) -> Result<Vec<u8>, KilatError> {
        self.runtime
            .block_on(self.wa.download_media(&chat_jid, &message_id))
    }

    pub fn mark_whatsapp_chat_read(&self, chat_jid: String) -> Result<u32, KilatError> {
        self.runtime.block_on(self.wa.mark_chat_read(&chat_jid))
    }

    pub fn checkpoint_whatsapp_storage(&self) {
        self.wa.checkpoint_storage();
    }

    pub fn logout_whatsapp(&self) -> Result<(), KilatError> {
        self.runtime.block_on(self.wa.logout())
    }

    // ------------------------------------------------------------------------
    // Unique Features: Ghost Mode, Anti-Delete Vault, Per-Chat Lock,
    // Scheduled Send, Local REST/WebSocket API & HMAC Webhook (UniFFI)
    // ------------------------------------------------------------------------

    pub fn get_whatsapp_settings(&self) -> WaFeatureSettings {
        self.wa.settings()
    }

    pub fn save_whatsapp_settings(
        &self,
        settings: WaFeatureSettings,
    ) -> Result<WaFeatureSettings, KilatError> {
        let token = self.secrets.get_or_create_api_token(&self.profile)?;
        self.runtime.block_on(self.wa.apply_settings(settings, token))
    }

    pub fn get_api_bearer_token(&self) -> Result<String, KilatError> {
        Ok(self.secrets.get_or_create_api_token(&self.profile)?.to_string())
    }

    pub fn rotate_api_bearer_token(&self) -> Result<String, KilatError> {
        let new_token = self.secrets.rotate_api_token(&self.profile)?;
        let current = self.wa.settings();
        if current.api_enabled {
            self.runtime
                .block_on(self.wa.apply_settings(current, new_token.clone()))?;
        }
        Ok(new_token.to_string())
    }

    pub fn test_whatsapp_webhook(&self) -> Result<(), KilatError> {
        self.wa.test_webhook()
    }

    pub fn set_whatsapp_chat_locked(&self, chat_jid: String, locked: bool) -> Result<(), KilatError> {
        self.wa.set_chat_locked(&chat_jid, locked)
    }

    pub fn schedule_whatsapp_message(
        &self,
        chat_or_phone: String,
        body_text: String,
        send_at_ms: i64,
    ) -> Result<WaScheduledMessage, KilatError> {
        self.wa.schedule_message(&chat_or_phone, &body_text, send_at_ms)
    }

    pub fn list_scheduled_whatsapp_messages(&self) -> Result<Vec<WaScheduledMessage>, KilatError> {
        self.wa.list_scheduled_messages()
    }

    pub fn cancel_scheduled_whatsapp_message(&self, id: String) -> Result<(), KilatError> {
        self.wa.cancel_scheduled_message(&id)
    }

    // ------------------------------------------------------------------------
    // WhatsApp Two-Way Voice & Video Call Bridge (UniFFI)
    // ------------------------------------------------------------------------

    pub fn start_whatsapp_call(
        &self,
        chat_or_phone: String,
        is_video: bool,
    ) -> Result<String, KilatError> {
        self.runtime
            .block_on(self.wa.start_call(&chat_or_phone, is_video))
    }

    pub fn accept_whatsapp_call(&self, is_video: bool) -> Result<String, KilatError> {
        self.runtime.block_on(self.wa.accept_call(is_video))
    }

    pub fn reject_whatsapp_call(&self) -> Result<(), KilatError> {
        self.runtime.block_on(self.wa.reject_call())
    }

    pub fn hangup_whatsapp_call(&self) {
        self.runtime.block_on(self.wa.hangup_call());
    }

    pub fn set_whatsapp_call_muted(&self, muted: bool) -> Result<(), KilatError> {
        self.runtime.block_on(self.wa.set_call_muted(muted))
    }

    pub fn set_whatsapp_call_video_enabled(&self, enabled: bool) -> Result<(), KilatError> {
        self.runtime
            .block_on(self.wa.set_call_video_enabled(enabled))
    }

    pub fn push_call_audio_pcm(&self, samples: Vec<i16>) {
        self.wa.push_call_audio_pcm(samples);
    }

    pub fn pop_call_audio_pcm(&self, timeout_ms: u64) -> Vec<i16> {
        self.runtime.block_on(self.wa.pop_call_audio_pcm(timeout_ms))
    }

    pub fn push_call_video_h264(&self, annex_b: Vec<u8>) {
        self.wa.push_call_video_h264(annex_b);
    }

    pub fn pop_call_video_h264(&self, timeout_ms: u64) -> Vec<u8> {
        self.runtime
            .block_on(self.wa.pop_call_video_h264(timeout_ms))
    }

    pub fn get_whatsapp_call_phase(&self) -> String {
        self.wa.get_call_phase()
    }

    pub fn get_whatsapp_call_last_error(&self) -> Option<String> {
        self.wa.get_call_last_error()
    }

    // ------------------------------------------------------------------------
    // Api Streak (2-Way), Save Contact (Sync to Phone), Memory Cards,
    // Promise Auto-Radar & Kilas Balik (UniFFI)
    // ------------------------------------------------------------------------

    pub fn list_whatsapp_streaks(&self, tz_offset_secs: i64) -> Result<Vec<WaStreakInfo>, KilatError> {
        self.wa.list_streaks(tz_offset_secs)
    }

    pub fn get_whatsapp_streak(
        &self,
        chat_jid: String,
        tz_offset_secs: i64,
    ) -> Result<WaStreakInfo, KilatError> {
        self.wa.get_streak(&chat_jid, tz_offset_secs)
    }

    pub fn save_whatsapp_contact(
        &self,
        chat_or_phone: String,
        full_name: String,
    ) -> Result<bool, KilatError> {
        self.runtime
            .block_on(self.wa.save_contact(&chat_or_phone, &full_name))
    }

    pub fn get_whatsapp_memory_card(&self, chat_jid: String) -> WaMemoryCard {
        self.wa.get_memory_card(&chat_jid)
    }

    pub fn save_whatsapp_memory_note(
        &self,
        chat_jid: String,
        note: String,
        pin_note: bool,
    ) -> Result<(), KilatError> {
        self.wa.save_memory_note(&chat_jid, &note, pin_note)
    }

    pub fn list_whatsapp_promises(&self) -> Result<Vec<WaPromiseItem>, KilatError> {
        self.wa.list_promises()
    }

    pub fn add_whatsapp_promise(
        &self,
        chat_jid: String,
        message_id: Option<String>,
        summary: String,
        due_hint: String,
    ) -> Result<Option<WaPromiseItem>, KilatError> {
        self.wa
            .add_promise(&chat_jid, message_id, &summary, &due_hint)
    }

    pub fn toggle_whatsapp_promise(&self, id: String, done: bool) -> Result<(), KilatError> {
        self.wa.toggle_promise(&id, done)
    }

    pub fn delete_whatsapp_promise(&self, id: String) -> Result<(), KilatError> {
        self.wa.delete_promise(&id)
    }

    pub fn get_whatsapp_on_this_day(&self, chat_jid: String) -> Result<Vec<WaMessage>, KilatError> {
        self.wa.on_this_day_messages(&chat_jid)
    }

    pub fn evaluate_caller_trust(&self, chat_jid: String) -> CallerTrustReport {
        self.wa.evaluate_caller_trust(&chat_jid)
    }

    pub fn analyze_message_risk(&self, body: String, file_name: Option<String>) -> MessageRiskReport {
        crate::cyber_shield::analyze_message_risk(&body, file_name.as_deref())
    }

    pub fn set_inner_circle(
        &self,
        chat_jid: String,
        safe_word_hint: String,
        backup_jid: String,
    ) -> Result<(), KilatError> {
        self.wa.set_inner_circle(&chat_jid, &safe_word_hint, &backup_jid)
    }

    pub fn remove_inner_circle(&self, chat_jid: String) -> Result<(), KilatError> {
        self.wa.remove_inner_circle(&chat_jid)
    }

    pub fn list_inner_circle(&self) -> Result<Vec<InnerCircleEntry>, KilatError> {
        self.wa.list_inner_circle()
    }

    pub fn flag_watchlist(&self, chat_jid: String, note: String) -> Result<(), KilatError> {
        self.wa.flag_watchlist(&chat_jid, &note)
    }

    pub fn remove_watchlist(&self, chat_jid: String) -> Result<(), KilatError> {
        self.wa.remove_watchlist(&chat_jid)
    }

    pub fn list_watchlist(&self) -> Result<Vec<WatchlistEntry>, KilatError> {
        self.wa.list_watchlist()
    }

    pub fn list_message_revisions(
        &self,
        chat_jid: String,
        message_id: String,
    ) -> Result<Vec<MessageRevision>, KilatError> {
        self.wa.list_message_revisions(&chat_jid, &message_id)
    }

    pub fn save_evidence_item(
        &self,
        chat_jid: String,
        message_id: String,
        tag: String,
        note: String,
    ) -> Result<(), KilatError> {
        self.wa
            .save_evidence_item(&chat_jid, &message_id, &tag, &note)
    }

    pub fn remove_evidence_item(
        &self,
        chat_jid: String,
        message_id: String,
    ) -> Result<(), KilatError> {
        self.wa.remove_evidence_item(&chat_jid, &message_id)
    }

    pub fn list_vault_items(
        &self,
        filter: String,
        query: String,
    ) -> Result<Vec<VaultItem>, KilatError> {
        self.wa.list_vault_items(&filter, &query)
    }

    pub fn get_sender_dossier(&self, chat_jid: String) -> SenderDossier {
        self.wa.get_sender_dossier(&chat_jid)
    }

    pub fn inspect_url_offline(&self, url: String) -> LinkXRayReport {
        crate::cyber_dossier::inspect_url_offline(&url)
    }

    pub fn resolve_url_redirect_opt_in(&self, url: String) -> LinkXRayReport {
        crate::cyber_dossier::resolve_url_redirect_opt_in(&url)
    }

    pub fn inspect_attachment_offline(&self, file_name: String, bytes: Vec<u8>) -> AttachmentXRayReport {
        crate::cyber_dossier::inspect_attachment_offline(&file_name, &bytes)
    }

    pub fn prune_vault_older_than(&self, days: i64) -> Result<u32, KilatError> {
        self.wa.prune_vault_older_than(days)
    }

    // ------------------------------------------------------------------------
    // Local Encrypted Media Cache + Google Drive OAuth2 E2EE Backup (UniFFI)
    // ------------------------------------------------------------------------

    pub fn get_media_cache_stats(&self) -> crate::gdrive_backup::MediaCacheStats {
        self.wa.get_media_cache_stats()
    }

    pub fn clear_media_cache(&self) -> Result<(), KilatError> {
        self.wa.clear_media_cache()
    }

    pub fn get_gdrive_status(&self) -> crate::gdrive_backup::GDriveBackupStatus {
        self.wa.get_gdrive_status()
    }

    pub fn configure_gdrive_oauth(
        &self,
        client_id: String,
        client_secret: String,
    ) -> Result<(), KilatError> {
        self.wa.configure_gdrive_oauth(&client_id, &client_secret)
    }

    pub fn connect_gdrive_oauth(
        &self,
    ) -> Result<crate::gdrive_backup::GDriveBackupStatus, KilatError> {
        self.wa.connect_gdrive_oauth()
    }

    pub fn disconnect_gdrive(&self) -> Result<(), KilatError> {
        self.wa.disconnect_gdrive()
    }

    pub fn backup_to_gdrive(
        &self,
        password: String,
    ) -> Result<crate::gdrive_backup::GDriveBackupStatus, KilatError> {
        self.wa.backup_to_gdrive(&password)
    }

    pub fn restore_from_gdrive(&self, password: String) -> Result<String, KilatError> {
        self.wa.restore_from_gdrive(&password)
    }
}

#[cfg(feature = "self-hosted")]
#[uniffi::export]
impl KilatClient {

    /// Returns the registered local account summary, if initialized.
    pub fn account_summary(&self) -> Result<Option<AccountSummary>, KilatError> {
        self.storage.get_local_account()
    }

    /// Registers a new account & device, generates Ed25519 + 12 OpenMLS KeyPackages,
    /// stores secrets in Keychain + SQLCipher, and uploads initial KeyPackages.
    pub fn register_account(
        &self,
        server_url: String,
        handle: String,
        display_name: String,
        device_name: String,
    ) -> Result<AccountSummary, KilatError> {
        self.runtime.block_on(self.register_account_with_invite_async(
            &server_url,
            &handle,
            &display_name,
            &device_name,
            None,
        ))
    }

    /// Registers a new account with an optional server invite code (`Flow F01`).
    pub fn register_account_with_invite(
        &self,
        server_url: String,
        handle: String,
        display_name: String,
        device_name: String,
        invite_code: Option<String>,
    ) -> Result<AccountSummary, KilatError> {
        self.runtime.block_on(self.register_account_with_invite_async(
            &server_url,
            &handle,
            &display_name,
            &device_name,
            invite_code.as_deref(),
        ))
    }

    /// Refreshes the bearer token via signed Ed25519 `/v1/auth/login` challenge.
    pub fn refresh_session(&self) -> Result<(), KilatError> {
        self.runtime.block_on(self.refresh_session_async())
    }

    /// Sends an E2EE text message to `peer_handle`.
    /// If the DM group already exists locally and the network is offline, queues in SQLCipher
    /// (`status = 'queued'`) and flushes automatically on the next `sync_once()`.
    pub fn send_text_message(
        &self,
        peer_handle: String,
        body_text: String,
        disappear_secs: Option<u64>,
    ) -> Result<MessageRecord, KilatError> {
        self.runtime.block_on(self.send_text_message_async(
            &peer_handle,
            &body_text,
            None,
            disappear_secs,
        ))
    }

    /// Encrypts a file client-side with AES-256-GCM, uploads the opaque ciphertext blob,
    /// and sends the file key + metadata inside an OpenMLS encrypted message.
    pub fn send_media_message(
        &self,
        peer_handle: String,
        file_name: String,
        mime_type: String,
        plaintext_bytes: Vec<u8>,
        caption: String,
    ) -> Result<MessageRecord, KilatError> {
        self.runtime.block_on(self.send_media_message_async(
            &peer_handle,
            &file_name,
            &mime_type,
            &plaintext_bytes,
            &caption,
        ))
    }

    /// Downloads an encrypted attachment blob, verifies SHA-256, and decrypts it in memory with AES-256-GCM.
    pub fn download_and_decrypt_media(&self, message_id: String) -> Result<Vec<u8>, KilatError> {
        self.runtime
            .block_on(self.download_and_decrypt_media_async(&message_id))
    }

    /// Creates a multi-member E2EE OpenMLS group (`Flow S05`) and queues Welcome envelopes.
    pub fn create_group(
        &self,
        title: String,
        member_handles: Vec<String>,
    ) -> Result<String, KilatError> {
        self.runtime
            .block_on(self.create_group_async(&title, &member_handles))
    }

    /// Sends an E2EE text message to an existing conversation ID (1-on-1 DM or MLS group).
    pub fn send_to_conversation(
        &self,
        conversation_id: String,
        body_text: String,
    ) -> Result<MessageRecord, KilatError> {
        self.runtime
            .block_on(self.send_to_conversation_async(&conversation_id, &body_text))
    }

    /// Encrypts an attachment client-side (AES-256-GCM) and sends it to an existing conversation (DM or Group).
    pub fn send_media_to_conversation(
        &self,
        conversation_id: String,
        file_name: String,
        mime_type: String,
        plaintext_bytes: Vec<u8>,
        caption: String,
    ) -> Result<MessageRecord, KilatError> {
        self.runtime.block_on(self.send_media_to_conversation_async(
            &conversation_id,
            &file_name,
            &mime_type,
            &plaintext_bytes,
            &caption,
        ))
    }

    /// Configures disappearing message expiry timer (seconds; `None` = off) for a conversation (`S07`).
    pub fn set_conversation_disappearing_timer(
        &self,
        conversation_id: String,
        disappear_secs: Option<i64>,
    ) -> Result<(), KilatError> {
        self.storage
            .set_conversation_disappear_secs(&conversation_id, disappear_secs)
    }

    /// Lists all pinned contacts in local SQLCipher storage.
    pub fn list_contacts(&self) -> Result<Vec<ContactRecord>, KilatError> {
        self.storage.list_contacts()
    }

    /// Exports an Argon2id + AES-256-GCM encrypted backup blob (`KLBK1` header + salt + nonce + ciphertext).
    pub fn export_encrypted_backup(&self, passphrase: String) -> Result<Vec<u8>, KilatError> {
        if passphrase.len() < 8 {
            return Err(KilatError::ValidationError {
                detail: "backup passphrase must be at least 8 characters".into(),
            });
        }
        let pass_zero = Zeroizing::new(passphrase.into_bytes());
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut salt);
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut nonce);

        let key = derive_backup_key_argon2id(&pass_zero, &salt)?;
        let _ = self.storage.purge_expired_disappearing_messages();
        let convs = self.storage.list_conversations()?;
        let contacts = self.storage.list_contacts()?;

        let backup_contacts: Vec<BackupContactEntry> = contacts
            .into_iter()
            .map(|c| BackupContactEntry {
                user_id: c.user_id,
                handle: c.handle,
                display_name: c.display_name,
                identity_pub_hex: c.identity_pub_hex,
            })
            .collect();

        let mut backup_convs = Vec::with_capacity(convs.len());
        let mut backup_msgs = Vec::new();
        for c in &convs {
            backup_convs.push(BackupConversationEntry {
                id: c.id.clone(),
                kind: c.kind.clone(),
                title: c.title.clone(),
                peer_user_id: c.peer_user_id.clone(),
                disappear_secs: c.disappear_secs,
            });
            for m in self.storage.list_messages(&c.id, 50_000)? {
                backup_msgs.push(BackupMessageEntry {
                    id: m.id,
                    conversation_id: m.conversation_id,
                    sender_user_id: m.sender_user_id,
                    is_outgoing: m.is_outgoing,
                    body_text: m.body_text,
                    reply_to_id: m.reply_to_id,
                    status: m.status,
                    created_at: m.created_at,
                });
            }
        }

        let snap = BackupSnapshotV1 {
            version: 1,
            exported_at: now_ms(),
            contacts: backup_contacts,
            conversations: backup_convs,
            messages: backup_msgs,
        };
        let snapshot_bytes = Zeroizing::new(serde_json::to_vec(&snap).map_err(|e| {
            KilatError::StorageError {
                detail: format!("failed to serialize backup snapshot: {e}"),
            }
        })?);

        use aes_gcm::aead::{Aead, KeyInit};
        let cipher =
            aes_gcm::Aes256Gcm::new_from_slice(&*key).map_err(|_| KilatError::CryptoError {
                detail: "failed to init backup cipher".into(),
            })?;
        let ciphertext = cipher
            .encrypt(aes_gcm::Nonce::from_slice(&nonce), snapshot_bytes.as_slice())
            .map_err(|_| KilatError::CryptoError {
                detail: "backup AES-256-GCM encryption failed".into(),
            })?;

        let mut out = Vec::with_capacity(5 + 16 + 12 + ciphertext.len());
        out.extend_from_slice(b"KLBK1");
        out.extend_from_slice(&salt);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(out)
    }

    /// Authenticates, decrypts, and imports an Argon2id + AES-256-GCM `.klbk` backup (`K-12`).
    /// Returns how many historical messages were newly restored into SQLCipher + FTS5.
    pub fn import_encrypted_backup(
        &self,
        backup_bytes: Vec<u8>,
        passphrase: String,
    ) -> Result<u32, KilatError> {
        if backup_bytes.len() < 5 + 16 + 12 + 16 || &backup_bytes[0..5] != b"KLBK1" {
            return Err(KilatError::ValidationError {
                detail: "invalid Kilat encrypted backup file header (expected KLBK1)".into(),
            });
        }
        let pass_zero = Zeroizing::new(passphrase.into_bytes());
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; 12];
        salt.copy_from_slice(&backup_bytes[5..21]);
        nonce.copy_from_slice(&backup_bytes[21..33]);
        let ciphertext = &backup_bytes[33..];

        let key = derive_backup_key_argon2id(&pass_zero, &salt)?;
        use aes_gcm::aead::{Aead, KeyInit};
        let cipher =
            aes_gcm::Aes256Gcm::new_from_slice(&*key).map_err(|_| KilatError::CryptoError {
                detail: "failed to init backup cipher".into(),
            })?;
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(aes_gcm::Nonce::from_slice(&nonce), ciphertext)
                .map_err(|_| KilatError::CryptoError {
                    detail: "backup decryption failed (wrong passphrase or tampered backup file)"
                        .into(),
                })?,
        );

        let snap: BackupSnapshotV1 =
            serde_json::from_slice(&plaintext).map_err(|e| KilatError::ValidationError {
                detail: format!("corrupt decrypted backup JSON: {e}"),
            })?;
        if snap.version != 1 {
            return Err(KilatError::ValidationError {
                detail: format!("unsupported backup format version {}", snap.version),
            });
        }

        for ct in &snap.contacts {
            if let Ok(pub_vec) = hex::decode(&ct.identity_pub_hex) {
                if let Ok(pub_arr) = <[u8; 32]>::try_from(pub_vec.as_slice()) {
                    let _ = self.storage.upsert_contact_and_check_key(
                        &ct.user_id,
                        &ct.handle,
                        &ct.display_name,
                        &pub_arr,
                        None,
                    );
                }
            }
        }
        for conv in &snap.conversations {
            let group_id_bytes =
                hex::decode(&conv.id).unwrap_or_else(|_| conv.id.as_bytes().to_vec());
            let group_hash = compute_group_id_hash(&group_id_bytes);
            let kind = if conv.kind == "group" {
                ConversationKind::Group
            } else {
                ConversationKind::Dm
            };
            self.storage.upsert_conversation(
                &conv.id,
                &group_hash,
                kind,
                &conv.title,
                conv.peer_user_id.as_deref(),
                conv.disappear_secs,
                &[],
            )?;
        }

        let mut restored = 0u32;
        for m in &snap.messages {
            let status = m.status.parse().unwrap_or(DeliveryStatus::Delivered);
            if self.storage.insert_message_idempotent(
                &m.id,
                &m.conversation_id,
                &m.sender_user_id,
                m.is_outgoing,
                &m.body_text,
                m.reply_to_id.as_deref(),
                status,
                m.created_at,
                None,
                None,
            )? {
                restored += 1;
            }
        }
        Ok(restored)
    }

    /// Flushes the SQLCipher offline outbox over WebSocket, receives & decrypts incoming MLS envelopes,
    /// ACKs the relay (triggering server deletion), and processes delivery/read receipts.
    pub fn sync_once(&self) -> Result<SyncReport, KilatError> {
        self.runtime.block_on(self.sync_once_async())
    }

    /// Holds an open WebSocket connection for up to `listen_ms` with a 20s heartbeat (`K-09`),
    /// returning immediately (`< 20 ms`) as soon as any incoming E2EE envelope arrives.
    pub fn wait_for_realtime_events(&self, listen_ms: u64) -> Result<SyncReport, KilatError> {
        self.runtime
            .block_on(self.wait_for_realtime_events_async(listen_ms))
    }

    pub fn list_conversations(&self) -> Result<Vec<ConversationSummary>, KilatError> {
        let _ = self.storage.purge_expired_disappearing_messages();
        self.storage.list_conversations()
    }

    pub fn list_messages(
        &self,
        conversation_id: String,
        limit: u32,
    ) -> Result<Vec<MessageRecord>, KilatError> {
        let _ = self.storage.purge_expired_disappearing_messages();
        self.storage
            .list_messages(&conversation_id, limit.max(1) as usize)
    }

    /// Instant offline full-text search powered by SQLite FTS5 inside SQLCipher.
    pub fn search_messages(
        &self,
        query: String,
        limit: u32,
    ) -> Result<Vec<SearchHit>, KilatError> {
        let _ = self.storage.purge_expired_disappearing_messages();
        self.storage
            .search_messages(&query, limit.max(1) as usize)
    }

    /// Computes the local 60-digit Safety Number & QR verification URI for `peer_handle`
    /// across all pinned device keys (`B-08`).
    pub fn verify_safety_number(&self, peer_handle: String) -> Result<SafetyNumberInfo, KilatError> {
        let handle = normalize_and_validate_handle(&peer_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let our_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let contact = self
            .storage
            .get_contact_by_handle(&handle)?
            .ok_or_else(|| KilatError::ContactNotFound {
                handle: handle.clone(),
            })?;

        let mut peer_pubs = self.storage.list_contact_device_pubkeys(&contact.user_id)?;
        if peer_pubs.is_empty() {
            let peer_pub_vec =
                hex::decode(&contact.identity_pub_hex).map_err(|_| KilatError::StorageError {
                    detail: "invalid contact public key hex".into(),
                })?;
            let peer_pub: [u8; 32] =
                peer_pub_vec
                    .as_slice()
                    .try_into()
                    .map_err(|_| KilatError::StorageError {
                        detail: "contact public key is not 32 bytes".into(),
                    })?;
            peer_pubs.push(peer_pub);
        }

        let safety_number = compute_safety_number_multi(
            &acct.user_id,
            std::slice::from_ref(&our_key.public_bytes),
            &contact.user_id,
            &peer_pubs,
        );
        let compact_digits: String = safety_number
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let qr_payload = format!("kilat://verify?v=1&handle={handle}&fp={compact_digits}");

        Ok(SafetyNumberInfo {
            peer_handle: handle,
            safety_number,
            qr_payload,
            verified: contact.verified,
            key_changed_warning: contact.key_changed,
        })
    }

    /// Returns pinned contact record & key-verification state for the Contact Inspector (`S04`).
    pub fn get_contact(&self, peer_handle: String) -> Result<Option<ContactRecord>, KilatError> {
        let handle = normalize_and_validate_handle(&peer_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;
        self.storage.get_contact_by_handle(&handle)
    }

    /// Marks a contact's identity key(s) as verified after Safety Number / QR comparison.
    pub fn mark_contact_verified(&self, peer_handle: String) -> Result<bool, KilatError> {
        self.runtime
            .block_on(self.mark_contact_verified_async(&peer_handle))
    }

    /// Marks a conversation read locally and queues encrypted `Read` receipts to senders.
    pub fn mark_conversation_read(&self, conversation_id: String) -> Result<u32, KilatError> {
        self.runtime
            .block_on(self.mark_conversation_read_async(&conversation_id))
    }
}

// ============================================================================
// Rust-Native Constructors & Async Implementation
// ============================================================================

impl KilatClient {
    pub fn open_with_secret_store(
        profile: impl Into<String>,
        data_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, KilatError> {
        Self::open_internal(profile.into(), data_dir, secrets)
    }

    fn open_internal(
        profile: String,
        data_dir: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> Result<Arc<Self>, KilatError> {
        let master_key = secrets.get_or_create_db_key(&profile)?;
        #[cfg(feature = "self-hosted")]
        let (storage, mls) = {
            let db_path = data_dir.join("kilat.db");
            let storage = EncryptedStorage::open(&db_path, &master_key)?;
            let mls = MlsCryptoEngine::new();
            let snapshot = storage.load_openmls_kv()?;
            if !snapshot.is_empty() {
                mls.import_kv_snapshot(snapshot)?;
            }
            (storage, mls)
        };
        let wa = WhatsAppEngine::open(data_dir, master_key)?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_stack_size(2 * 1024 * 1024)
            .enable_all()
            .build()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to initialize background Tokio runtime: {e}"),
            })?;

        let wa_clone = Arc::clone(&wa);
        let init_settings = wa.settings();
        if init_settings.api_enabled {
            if let Ok(token) = secrets.get_or_create_api_token(&profile) {
                let _ = runtime.block_on(wa_clone.apply_settings(init_settings, token));
            }
        }

        Ok(Arc::new(Self {
            profile,
            secrets,
            #[cfg(feature = "self-hosted")]
            storage,
            #[cfg(feature = "self-hosted")]
            mls,
            #[cfg(feature = "self-hosted")]
            mls_lock: AsyncMutex::new(()),
            wa,
            runtime,
        }))
    }
}

#[cfg(feature = "self-hosted")]
impl KilatClient {

    fn persist_mls_state(&self) -> Result<(), KilatError> {
        let entries = self.mls.export_kv_snapshot()?;
        self.storage.save_openmls_kv(&entries)
    }

    /// Reloads the last durably committed OpenMLS KV snapshot from SQLCipher if an incoming
    /// envelope fails validation or local persistence (`B-01`, `B-05`).
    fn rollback_in_memory_mls_state(&self) {
        if let Ok(snapshot) = self.storage.load_openmls_kv() {
            let _ = self.mls.import_kv_snapshot(snapshot);
        }
    }

    fn active_token(&self) -> Result<Zeroizing<String>, KilatError> {
        self.secrets
            .get_session_token(&self.profile)?
            .ok_or(KilatError::AccountNotInitialized)
    }

    pub async fn register_account_async(
        &self,
        server_url: &str,
        raw_handle: &str,
        display_name: &str,
        device_name: &str,
    ) -> Result<AccountSummary, KilatError> {
        self.register_account_with_invite_async(
            server_url,
            raw_handle,
            display_name,
            device_name,
            None,
        )
        .await
    }

    pub async fn register_account_with_invite_async(
        &self,
        server_url: &str,
        raw_handle: &str,
        display_name: &str,
        device_name: &str,
        invite_code: Option<&str>,
    ) -> Result<AccountSummary, KilatError> {
        let _mls_guard = self.mls_lock.lock().await;
        let normalized_url = validate_and_normalize_server_url(server_url)?;
        let handle = normalize_and_validate_handle(raw_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;
        if display_name.trim().is_empty() {
            return Err(KilatError::ValidationError {
                detail: "display_name cannot be empty".into(),
            });
        }

        let identity_key = MlsCryptoEngine::generate_device_identity_key();
        let http = RelayHttpClient::new(normalized_url.as_str())?;
        let resp = http
            .register(&RegisterRequest {
                handle: handle.clone(),
                display_name: display_name.trim().to_string(),
                device_name: device_name.trim().to_string(),
                identity_pub: b64_encode(&identity_key.public_bytes),
                invite_code: invite_code.map(str::to_string),
            })
            .await?;

        self.secrets.set_session_token(&self.profile, &resp.token)?;
        self.storage.save_device_identity_key(&identity_key)?;

        let summary = AccountSummary {
            user_id: resp.user_id.clone(),
            device_id: resp.device_id.clone(),
            handle: handle.clone(),
            display_name: display_name.trim().to_string(),
            server_url: normalized_url.to_string(),
            created_at: now_ms(),
        };
        self.storage.save_local_account(&summary)?;

        let self_member = MlsMemberIdentity {
            user_id: summary.user_id.clone(),
            handle: summary.handle.clone(),
            display_name: summary.display_name.clone(),
            device_id: summary.device_id.clone(),
        };
        let raw_packages =
            self.mls
                .generate_key_packages(&identity_key, &self_member, MIN_KEY_PACKAGES_BATCH + 2)?;
        self.persist_mls_state()?;

        let encoded: Vec<String> = raw_packages.iter().map(|b| b64_encode(b)).collect();
        http.upload_key_packages(&resp.token, encoded).await?;

        Ok(summary)
    }

    pub async fn refresh_session_async(&self) -> Result<(), KilatError> {
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let identity_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let ts = now_ms();
        let signature = MlsCryptoEngine::sign_login_challenge(&identity_key, &acct.device_id, ts);

        let http = RelayHttpClient::new(&acct.server_url)?;
        let resp = http
            .login(&LoginRequest {
                device_id: acct.device_id,
                timestamp: ts,
                signature,
            })
            .await?;
        self.secrets.set_session_token(&self.profile, &resp.token)?;
        Ok(())
    }

    pub async fn mark_contact_verified_async(&self, peer_handle: &str) -> Result<bool, KilatError> {
        let handle = normalize_and_validate_handle(peer_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;
        // If online and key_changed was flagged, refresh latest registered device keys from directory before pinning verified.
        if let (Ok(Some(acct)), Ok(token)) = (self.storage.get_local_account(), self.active_token())
        {
            if let Ok(http) = RelayHttpClient::new(&acct.server_url) {
                if let Ok(profile) = http.get_public_profile(&token, &handle).await {
                    let mut verified_devs = Vec::new();
                    for d in profile.devices {
                        if let Ok(bytes) = b64_decode(&d.identity_pub) {
                            if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
                                verified_devs.push((d.device_id, d.device_name, arr));
                            }
                        }
                    }
                    if !verified_devs.is_empty() {
                        return self
                            .storage
                            .accept_and_verify_contact_devices(&handle, &verified_devs);
                    }
                }
            }
        }
        self.storage.mark_contact_verified(&handle)
    }

    pub async fn mark_conversation_read_async(
        &self,
        conversation_id: &str,
    ) -> Result<u32, KilatError> {
        let _mls_guard = self.mls_lock.lock().await;
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let identity_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;

        let newly_read = self.storage.mark_conversation_read(conversation_id)?;
        if newly_read.is_empty() {
            return Ok(0);
        }

        let peer_devices = self.storage.get_conversation_devices(conversation_id)?;
        let conv_hash = {
            let group_id_bytes =
                hex::decode(conversation_id).map_err(|_| KilatError::ValidationError {
                    detail: "invalid conversation_id hex".into(),
                })?;
            compute_group_id_hash(&group_id_bytes)
        };

        for (target_msg_id, _) in &newly_read {
            let receipt_payload = MlsAppPayload::Receipt {
                target_msg_id: target_msg_id.clone(),
                sender_user_id: acct.user_id.clone(),
                receipt: ReceiptKind::Read,
                sent_at_ms: now_ms(),
            };
            let cipher = self.mls.encrypt_application_payload(
                &identity_key,
                conversation_id,
                &receipt_payload,
            )?;
            for dev_id in &peer_devices {
                self.storage.enqueue_outbox_frame(
                    &Uuid::new_v4().to_string(),
                    None,
                    dev_id,
                    &conv_hash,
                    EnvelopeKind::App,
                    &cipher,
                )?;
            }
        }
        self.persist_mls_state()?;
        Ok(newly_read.len() as u32)
    }

    pub async fn replenish_key_packages_if_needed_async(&self) -> Result<usize, KilatError> {
        let _mls_guard = self.mls_lock.lock().await;
        self.replenish_key_packages_locked().await
    }

    async fn replenish_key_packages_locked(&self) -> Result<usize, KilatError> {
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let identity_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;
        let http = RelayHttpClient::new(&acct.server_url)?;

        let status = http.key_package_status(&token).await?;
        if status.available >= MIN_KEY_PACKAGES_BATCH {
            return Ok(0);
        }
        let needed = (MIN_KEY_PACKAGES_BATCH + 2) - status.available;
        let self_member = MlsMemberIdentity {
            user_id: acct.user_id,
            handle: acct.handle,
            display_name: acct.display_name,
            device_id: acct.device_id,
        };
        let packages = self
            .mls
            .generate_key_packages(&identity_key, &self_member, needed)?;
        self.persist_mls_state()?;

        let encoded = packages.iter().map(|p| b64_encode(p)).collect();
        let uploaded = http.upload_key_packages(&token, encoded).await?;
        Ok(uploaded.uploaded)
    }

    async fn ensure_dm_conversation_locked(
        &self,
        acct: &AccountSummary,
        peer_handle: &str,
        disappear_secs: Option<u64>,
    ) -> Result<(String, String, Vec<String>), KilatError> {
        if let Some(existing_contact) = self.storage.get_contact_by_handle(peer_handle)? {
            if existing_contact.key_changed {
                return Err(KilatError::KeyChangedWarning {
                    handle: peer_handle.to_string(),
                });
            }
        }

        if let Some((conv_id, group_hash)) =
            self.storage.find_dm_conversation_by_handle(peer_handle)?
        {
            let devices = self.storage.get_conversation_devices(&conv_id)?;
            if !devices.is_empty() {
                return Ok((conv_id, group_hash, devices));
            }
        }

        let token = self.active_token()?;
        let identity_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let http = RelayHttpClient::new(&acct.server_url)?;
        let claimed = http.claim_key_packages(&token, peer_handle).await?;

        let mut decoded_pairs: Vec<(Vec<u8>, [u8; 32], String)> = Vec::new();
        for dev in &claimed.devices {
            let pub_vec = b64_decode(&dev.identity_pub).map_err(|_| KilatError::CryptoError {
                detail: "invalid base64 identity_pub from server".into(),
            })?;
            let pub_arr: [u8; 32] =
                pub_vec
                    .as_slice()
                    .try_into()
                    .map_err(|_| KilatError::CryptoError {
                        detail: "peer identity_pub is not 32 bytes".into(),
                    })?;

            let key_changed = self.storage.upsert_contact_and_check_key(
                &claimed.user_id,
                &claimed.handle,
                &claimed.display_name,
                &pub_arr,
                Some((&dev.device_id, &dev.device_name)),
            )?;
            if key_changed {
                return Err(KilatError::KeyChangedWarning {
                    handle: claimed.handle.clone(),
                });
            }

            let kp_bytes = b64_decode(&dev.key_package).map_err(|_| KilatError::CryptoError {
                detail: "invalid base64 KeyPackage".into(),
            })?;
            decoded_pairs.push((kp_bytes, pub_arr, dev.device_id.clone()));
        }

        let self_member = MlsMemberIdentity {
            user_id: acct.user_id.clone(),
            handle: acct.handle.clone(),
            display_name: acct.display_name.clone(),
            device_id: acct.device_id.clone(),
        };
        let refs: Vec<(&[u8], &[u8; 32])> = decoded_pairs
            .iter()
            .map(|(kp, pk, _)| (kp.as_slice(), pk))
            .collect();
        let created = self
            .mls
            .create_group_with_peers(&identity_key, &self_member, &refs)?;
        self.persist_mls_state()?;

        let peer_device_ids: Vec<String> =
            decoded_pairs.iter().map(|(_, _, id)| id.clone()).collect();
        self.storage.upsert_conversation(
            &created.group_id_hex,
            &created.group_id_hash,
            ConversationKind::Dm,
            &claimed.display_name,
            Some(&claimed.user_id),
            disappear_secs.map(|s| s as i64),
            &peer_device_ids,
        )?;

        for dev_id in &peer_device_ids {
            self.storage.enqueue_outbox_frame(
                &Uuid::new_v4().to_string(),
                None,
                dev_id,
                &created.group_id_hash,
                EnvelopeKind::Welcome,
                &created.welcome_bytes,
            )?;
        }

        Ok((created.group_id_hex, created.group_id_hash, peer_device_ids))
    }

    pub async fn send_text_message_async(
        &self,
        raw_peer_handle: &str,
        body_text: &str,
        reply_to_id: Option<String>,
        disappear_secs: Option<u64>,
    ) -> Result<MessageRecord, KilatError> {
        if body_text.trim().is_empty() {
            return Err(KilatError::ValidationError {
                detail: "message text cannot be empty".into(),
            });
        }
        let peer_handle = normalize_and_validate_handle(raw_peer_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;

        let msg_id = {
            let _mls_guard = self.mls_lock.lock().await;
            let acct = self
                .storage
                .get_local_account()?
                .ok_or(KilatError::AccountNotInitialized)?;
            let identity_key = self
                .storage
                .load_device_identity_key()?
                .ok_or(KilatError::AccountNotInitialized)?;

            let (conv_id, group_hash, peer_devices) = self
                .ensure_dm_conversation_locked(&acct, &peer_handle, disappear_secs)
                .await?;

            let effective_disappear = disappear_secs.or_else(|| {
                self.storage
                    .get_conversation_meta(&conv_id)
                    .ok()
                    .flatten()
                    .and_then(|(_, d)| d)
                    .filter(|s| *s > 0)
                    .map(|s| s as u64)
            });

            let msg_id = Uuid::new_v4().to_string();
            let sent_at_ms = now_ms();
            let payload = MlsAppPayload::Text {
                msg_id: msg_id.clone(),
                sender_user_id: acct.user_id.clone(),
                sender_handle: acct.handle.clone(),
                sender_display_name: acct.display_name.clone(),
                sender_identity_pub: b64_encode(&identity_key.public_bytes),
                conversation_kind: Some(ConversationKind::Dm),
                group_title: None,
                body_text: body_text.to_string(),
                reply_to_id: reply_to_id.clone(),
                disappear_secs: effective_disappear,
                sent_at_ms,
            };

            let ciphertext =
                self.mls
                    .encrypt_application_payload(&identity_key, &conv_id, &payload)?;
            self.persist_mls_state()?;

            self.storage.insert_message_idempotent(
                &msg_id,
                &conv_id,
                &acct.user_id,
                true,
                body_text,
                reply_to_id.as_deref(),
                DeliveryStatus::Queued,
                sent_at_ms,
                effective_disappear,
                None,
            )?;

            for (idx, dev_id) in peer_devices.iter().enumerate() {
                let wire_msg_id = if idx == 0 {
                    msg_id.clone()
                } else {
                    Uuid::new_v4().to_string()
                };
                self.storage.enqueue_outbox_frame(
                    &wire_msg_id,
                    Some(&msg_id),
                    dev_id,
                    &group_hash,
                    EnvelopeKind::App,
                    &ciphertext,
                )?;
            }
            msg_id
        };

        let _ = self.sync_once_async().await;
        self.storage
            .get_message_by_id(&msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "newly inserted message missing from SQLCipher".into(),
            })
    }

    pub async fn send_media_message_async(
        &self,
        raw_peer_handle: &str,
        file_name: &str,
        mime_type: &str,
        plaintext_bytes: &[u8],
        caption: &str,
    ) -> Result<MessageRecord, KilatError> {
        let peer_handle = normalize_and_validate_handle(raw_peer_handle).map_err(|e| {
            KilatError::ValidationError {
                detail: e.to_string(),
            }
        })?;
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;

        let clean_name = sanitize_attachment_filename(file_name);
        let encrypted = encrypt_media_attachment(plaintext_bytes)?;
        let http = RelayHttpClient::new(&acct.server_url)?;
        let uploaded = http
            .upload_encrypted_media(&token, encrypted.ciphertext)
            .await?;

        let msg_id = {
            let _mls_guard = self.mls_lock.lock().await;
            let identity_key = self
                .storage
                .load_device_identity_key()?
                .ok_or(KilatError::AccountNotInitialized)?;
            let (conv_id, group_hash, peer_devices) = self
                .ensure_dm_conversation_locked(&acct, &peer_handle, None)
                .await?;

            let effective_disappear = self
                .storage
                .get_conversation_meta(&conv_id)?
                .and_then(|(_, d)| d)
                .filter(|s| *s > 0)
                .map(|s| s as u64);

            let msg_id = Uuid::new_v4().to_string();
            let att_id = Uuid::new_v4().to_string();
            let sent_at_ms = now_ms();
            let body_display = if caption.trim().is_empty() {
                format!("[File: {clean_name}]")
            } else {
                caption.to_string()
            };

            let meta = EncryptedAttachmentMeta {
                blob_id: uploaded.blob_id.clone(),
                file_name: clean_name.clone(),
                mime_type: mime_type.to_string(),
                byte_size: plaintext_bytes.len(),
                sha256_hex: encrypted.sha256_hex.clone(),
                file_key_b64: b64_encode(&*encrypted.file_key),
                nonce_b64: b64_encode(&encrypted.nonce),
            };

            let payload = MlsAppPayload::Media {
                msg_id: msg_id.clone(),
                sender_user_id: acct.user_id.clone(),
                sender_handle: acct.handle.clone(),
                sender_display_name: acct.display_name.clone(),
                sender_identity_pub: b64_encode(&identity_key.public_bytes),
                conversation_kind: Some(ConversationKind::Dm),
                group_title: None,
                body_text: body_display.clone(),
                attachment: meta,
                reply_to_id: None,
                disappear_secs: effective_disappear,
                sent_at_ms,
            };

            let mls_ciphertext =
                self.mls
                    .encrypt_application_payload(&identity_key, &conv_id, &payload)?;
            self.persist_mls_state()?;

            let stored_att = StoredAttachmentSecrets {
                summary: AttachmentSummary {
                    id: att_id,
                    message_id: msg_id.clone(),
                    blob_id: uploaded.blob_id,
                    file_name: clean_name,
                    mime_type: mime_type.to_string(),
                    byte_size: plaintext_bytes.len() as i64,
                    sha256_hex: encrypted.sha256_hex,
                },
                file_key: encrypted.file_key,
                nonce: encrypted.nonce,
            };

            self.storage.insert_message_idempotent(
                &msg_id,
                &conv_id,
                &acct.user_id,
                true,
                &body_display,
                None,
                DeliveryStatus::Queued,
                sent_at_ms,
                effective_disappear,
                Some(&stored_att),
            )?;

            for (idx, dev_id) in peer_devices.iter().enumerate() {
                let wire_msg_id = if idx == 0 {
                    msg_id.clone()
                } else {
                    Uuid::new_v4().to_string()
                };
                self.storage.enqueue_outbox_frame(
                    &wire_msg_id,
                    Some(&msg_id),
                    dev_id,
                    &group_hash,
                    EnvelopeKind::App,
                    &mls_ciphertext,
                )?;
            }
            msg_id
        };

        let _ = self.sync_once_async().await;
        self.storage
            .get_message_by_id(&msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "newly inserted media message missing from SQLCipher".into(),
            })
    }

    pub async fn download_and_decrypt_media_async(
        &self,
        message_id: &str,
    ) -> Result<Vec<u8>, KilatError> {
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;
        let secrets = self
            .storage
            .get_attachment_secrets(message_id)?
            .ok_or_else(|| KilatError::ValidationError {
                detail: format!("no encrypted attachment found for message '{message_id}'"),
            })?;

        let http = RelayHttpClient::new(&acct.server_url)?;
        let ciphertext = http
            .download_encrypted_media(&token, &secrets.summary.blob_id)
            .await?;

        decrypt_media_attachment(
            &ciphertext,
            &secrets.summary.sha256_hex,
            &secrets.file_key,
            &secrets.nonce,
        )
    }

    pub async fn create_group_async(
        &self,
        title: &str,
        member_handles: &[String],
    ) -> Result<String, KilatError> {
        if title.trim().is_empty() {
            return Err(KilatError::ValidationError {
                detail: "group title cannot be empty".into(),
            });
        }
        let group_id_hex = {
            let _mls_guard = self.mls_lock.lock().await;
            let acct = self
                .storage
                .get_local_account()?
                .ok_or(KilatError::AccountNotInitialized)?;
            let identity_key = self
                .storage
                .load_device_identity_key()?
                .ok_or(KilatError::AccountNotInitialized)?;
            let token = self.active_token()?;
            let http = RelayHttpClient::new(&acct.server_url)?;

            // Deduplicate handles and reject self-inclusion (`B-14`).
            let mut unique_handles = BTreeSet::new();
            for raw_h in member_handles {
                let h = normalize_and_validate_handle(raw_h).map_err(|e| {
                    KilatError::ValidationError {
                        detail: e.to_string(),
                    }
                })?;
                if h == acct.handle {
                    return Err(KilatError::ValidationError {
                        detail: "cannot add your own handle as a peer member".into(),
                    });
                }
                unique_handles.insert(h);
            }
            if unique_handles.is_empty() {
                return Err(KilatError::ValidationError {
                    detail: "group requires at least one peer handle".into(),
                });
            }

            let mut decoded_pairs: Vec<(Vec<u8>, [u8; 32], String)> = Vec::new();
            for h in unique_handles {
                let claimed = http.claim_key_packages(&token, &h).await?;
                for dev in &claimed.devices {
                    let pub_vec =
                        b64_decode(&dev.identity_pub).map_err(|_| KilatError::CryptoError {
                            detail: "invalid base64 identity_pub".into(),
                        })?;
                    let pub_arr: [u8; 32] =
                        pub_vec
                            .as_slice()
                            .try_into()
                            .map_err(|_| KilatError::CryptoError {
                                detail: "identity_pub not 32 bytes".into(),
                            })?;
                    let key_changed = self.storage.upsert_contact_and_check_key(
                        &claimed.user_id,
                        &claimed.handle,
                        &claimed.display_name,
                        &pub_arr,
                        Some((&dev.device_id, &dev.device_name)),
                    )?;
                    if key_changed {
                        return Err(KilatError::KeyChangedWarning { handle: h });
                    }
                    let kp_bytes =
                        b64_decode(&dev.key_package).map_err(|_| KilatError::CryptoError {
                            detail: "invalid base64 KeyPackage".into(),
                        })?;
                    decoded_pairs.push((kp_bytes, pub_arr, dev.device_id.clone()));
                }
            }

            let self_member = MlsMemberIdentity {
                user_id: acct.user_id.clone(),
                handle: acct.handle.clone(),
                display_name: acct.display_name.clone(),
                device_id: acct.device_id.clone(),
            };
            let refs: Vec<(&[u8], &[u8; 32])> = decoded_pairs
                .iter()
                .map(|(kp, pk, _)| (kp.as_slice(), pk))
                .collect();
            let created = self
                .mls
                .create_group_with_peers(&identity_key, &self_member, &refs)?;
            self.persist_mls_state()?;

            let peer_device_ids: Vec<String> =
                decoded_pairs.iter().map(|(_, _, id)| id.clone()).collect();
            self.storage.upsert_conversation(
                &created.group_id_hex,
                &created.group_id_hash,
                ConversationKind::Group,
                title.trim(),
                None,
                None,
                &peer_device_ids,
            )?;

            for dev_id in &peer_device_ids {
                self.storage.enqueue_outbox_frame(
                    &Uuid::new_v4().to_string(),
                    None,
                    dev_id,
                    &created.group_id_hash,
                    EnvelopeKind::Welcome,
                    &created.welcome_bytes,
                )?;
            }
            created.group_id_hex
        };

        let _ = self.sync_once_async().await;
        Ok(group_id_hex)
    }

    pub async fn send_to_conversation_async(
        &self,
        conversation_id: &str,
        body_text: &str,
    ) -> Result<MessageRecord, KilatError> {
        if body_text.trim().is_empty() {
            return Err(KilatError::ValidationError {
                detail: "message text cannot be empty".into(),
            });
        }
        let msg_id = {
            let _mls_guard = self.mls_lock.lock().await;
            let acct = self
                .storage
                .get_local_account()?
                .ok_or(KilatError::AccountNotInitialized)?;
            let identity_key = self
                .storage
                .load_device_identity_key()?
                .ok_or(KilatError::AccountNotInitialized)?;

            let conv = self
                .storage
                .list_conversations()?
                .into_iter()
                .find(|c| c.id == conversation_id)
                .ok_or_else(|| KilatError::ValidationError {
                    detail: format!("conversation '{conversation_id}' not found"),
                })?;
            if conv.key_changed_warning {
                return Err(KilatError::KeyChangedWarning {
                    handle: conv.peer_handle.unwrap_or(conv.title),
                });
            }

            let peer_devices = self.storage.get_conversation_devices(conversation_id)?;
            let group_id_bytes =
                hex::decode(conversation_id).map_err(|_| KilatError::ValidationError {
                    detail: "invalid conversation_id hex".into(),
                })?;
            let group_hash = compute_group_id_hash(&group_id_bytes);

            let kind = if conv.kind == "group" {
                ConversationKind::Group
            } else {
                ConversationKind::Dm
            };
            let group_title = if kind == ConversationKind::Group {
                Some(conv.title.clone())
            } else {
                None
            };
            let disappear_u64 = conv.disappear_secs.filter(|s| *s > 0).map(|s| s as u64);

            let msg_id = Uuid::new_v4().to_string();
            let sent_at_ms = now_ms();
            let payload = MlsAppPayload::Text {
                msg_id: msg_id.clone(),
                sender_user_id: acct.user_id.clone(),
                sender_handle: acct.handle.clone(),
                sender_display_name: acct.display_name.clone(),
                sender_identity_pub: b64_encode(&identity_key.public_bytes),
                conversation_kind: Some(kind),
                group_title,
                body_text: body_text.to_string(),
                reply_to_id: None,
                disappear_secs: disappear_u64,
                sent_at_ms,
            };

            let ciphertext =
                self.mls
                    .encrypt_application_payload(&identity_key, conversation_id, &payload)?;
            self.persist_mls_state()?;

            self.storage.insert_message_idempotent(
                &msg_id,
                conversation_id,
                &acct.user_id,
                true,
                body_text,
                None,
                DeliveryStatus::Queued,
                sent_at_ms,
                disappear_u64,
                None,
            )?;

            for (idx, dev_id) in peer_devices.iter().enumerate() {
                let wire_msg_id = if idx == 0 {
                    msg_id.clone()
                } else {
                    Uuid::new_v4().to_string()
                };
                self.storage.enqueue_outbox_frame(
                    &wire_msg_id,
                    Some(&msg_id),
                    dev_id,
                    &group_hash,
                    EnvelopeKind::App,
                    &ciphertext,
                )?;
            }
            msg_id
        };

        let _ = self.sync_once_async().await;
        self.storage
            .get_message_by_id(&msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "sent conversation message missing from SQLCipher".into(),
            })
    }

    pub async fn send_media_to_conversation_async(
        &self,
        conversation_id: &str,
        file_name: &str,
        mime_type: &str,
        plaintext_bytes: &[u8],
        caption: &str,
    ) -> Result<MessageRecord, KilatError> {
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;

        let clean_name = sanitize_attachment_filename(file_name);
        let encrypted = encrypt_media_attachment(plaintext_bytes)?;
        let http = RelayHttpClient::new(&acct.server_url)?;
        let uploaded = http
            .upload_encrypted_media(&token, encrypted.ciphertext)
            .await?;

        let msg_id = {
            let _mls_guard = self.mls_lock.lock().await;
            let identity_key = self
                .storage
                .load_device_identity_key()?
                .ok_or(KilatError::AccountNotInitialized)?;

            let conv = self
                .storage
                .list_conversations()?
                .into_iter()
                .find(|c| c.id == conversation_id)
                .ok_or_else(|| KilatError::ValidationError {
                    detail: format!("conversation '{conversation_id}' not found"),
                })?;
            if conv.key_changed_warning {
                return Err(KilatError::KeyChangedWarning {
                    handle: conv.peer_handle.unwrap_or(conv.title),
                });
            }

            let peer_devices = self.storage.get_conversation_devices(conversation_id)?;
            let group_id_bytes =
                hex::decode(conversation_id).map_err(|_| KilatError::ValidationError {
                    detail: "invalid conversation_id hex".into(),
                })?;
            let group_hash = compute_group_id_hash(&group_id_bytes);

            let msg_id = Uuid::new_v4().to_string();
            let att_id = Uuid::new_v4().to_string();
            let sent_at_ms = now_ms();
            let body_display = if caption.trim().is_empty() {
                format!("[File: {clean_name}]")
            } else {
                caption.to_string()
            };

            let kind = if conv.kind == "group" {
                ConversationKind::Group
            } else {
                ConversationKind::Dm
            };
            let group_title = if kind == ConversationKind::Group {
                Some(conv.title.clone())
            } else {
                None
            };
            let disappear_u64 = conv.disappear_secs.filter(|s| *s > 0).map(|s| s as u64);

            let meta = EncryptedAttachmentMeta {
                blob_id: uploaded.blob_id.clone(),
                file_name: clean_name.clone(),
                mime_type: mime_type.to_string(),
                byte_size: plaintext_bytes.len(),
                sha256_hex: encrypted.sha256_hex.clone(),
                file_key_b64: b64_encode(&*encrypted.file_key),
                nonce_b64: b64_encode(&encrypted.nonce),
            };

            let payload = MlsAppPayload::Media {
                msg_id: msg_id.clone(),
                sender_user_id: acct.user_id.clone(),
                sender_handle: acct.handle.clone(),
                sender_display_name: acct.display_name.clone(),
                sender_identity_pub: b64_encode(&identity_key.public_bytes),
                conversation_kind: Some(kind),
                group_title,
                body_text: body_display.clone(),
                attachment: meta,
                reply_to_id: None,
                disappear_secs: disappear_u64,
                sent_at_ms,
            };

            let mls_ciphertext =
                self.mls
                    .encrypt_application_payload(&identity_key, conversation_id, &payload)?;
            self.persist_mls_state()?;

            let stored_att = StoredAttachmentSecrets {
                summary: AttachmentSummary {
                    id: att_id,
                    message_id: msg_id.clone(),
                    blob_id: uploaded.blob_id,
                    file_name: clean_name,
                    mime_type: mime_type.to_string(),
                    byte_size: plaintext_bytes.len() as i64,
                    sha256_hex: encrypted.sha256_hex,
                },
                file_key: encrypted.file_key,
                nonce: encrypted.nonce,
            };

            self.storage.insert_message_idempotent(
                &msg_id,
                conversation_id,
                &acct.user_id,
                true,
                &body_display,
                None,
                DeliveryStatus::Queued,
                sent_at_ms,
                disappear_u64,
                Some(&stored_att),
            )?;

            for (idx, dev_id) in peer_devices.iter().enumerate() {
                let wire_msg_id = if idx == 0 {
                    msg_id.clone()
                } else {
                    Uuid::new_v4().to_string()
                };
                self.storage.enqueue_outbox_frame(
                    &wire_msg_id,
                    Some(&msg_id),
                    dev_id,
                    &group_hash,
                    EnvelopeKind::App,
                    &mls_ciphertext,
                )?;
            }
            msg_id
        };

        let _ = self.sync_once_async().await;
        self.storage
            .get_message_by_id(&msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "sent media message missing from SQLCipher".into(),
            })
    }

    pub async fn sync_once_async(&self) -> Result<SyncReport, KilatError> {
        let _mls_guard = self.mls_lock.lock().await;
        let expired_purged = self.storage.purge_expired_disappearing_messages()? as u32;
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let identity_key = self
            .storage
            .load_device_identity_key()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;
        let base_url = validate_and_normalize_server_url(&acct.server_url)?;
        let http = RelayHttpClient::new(&acct.server_url)?;

        let _ = self.replenish_key_packages_locked().await;

        let outbox = self.storage.list_outbox_frames()?;
        let outbound_frames: Vec<ClientWsFrame> = outbox
            .iter()
            .map(|row| ClientWsFrame::Send {
                msg_id: row.msg_id.clone(),
                to_device_id: row.to_device_id.clone(),
                group_id_hash: row.group_id_hash.clone(),
                kind: row.kind,
                ciphertext: b64_encode(&row.ciphertext),
            })
            .collect();

        let report = Arc::new(std::sync::Mutex::new(SyncReport {
            sent_frames: 0,
            received_messages: 0,
            merged_commits: 0,
            receipts_processed: 0,
            expired_purged,
        }));

        run_ws_sync_round(
            &base_url,
            &token,
            outbound_frames,
            Duration::from_millis(80),
            |server_frame| {
                let acct = acct.clone();
                let token = token.clone();
                let http = http.clone();
                let report = report.clone();
                let identity_pub = identity_key.public_bytes;
                let identity_sec = Zeroizing::new(identity_key.secret_bytes);
                async move {
                    let id_key = crate::crypto::StoredDeviceIdentityKey {
                        secret_bytes: *identity_sec,
                        public_bytes: identity_pub,
                    };
                    self.handle_server_ws_frame(&acct, &id_key, &token, &http, server_frame, &report)
                        .await
                }
            },
        )
        .await?;

        let final_report = report.lock().expect("report mutex poisoned").clone();
        Ok(final_report)
    }

    /// Low-latency WebSocket push listener (`K-09`) that does NOT hold `mls_lock` while idle-waiting.
    pub async fn wait_for_realtime_events_async(
        &self,
        listen_ms: u64,
    ) -> Result<SyncReport, KilatError> {
        // If offline outbox has queued frames waiting, flush them immediately via `sync_once_async`.
        if !self.storage.list_outbox_frames()?.is_empty() {
            return self.sync_once_async().await;
        }
        let expired_purged = self.storage.purge_expired_disappearing_messages()? as u32;
        let acct = self
            .storage
            .get_local_account()?
            .ok_or(KilatError::AccountNotInitialized)?;
        let token = self.active_token()?;
        let base_url = validate_and_normalize_server_url(&acct.server_url)?;
        let http = RelayHttpClient::new(&acct.server_url)?;

        let report = Arc::new(std::sync::Mutex::new(SyncReport {
            sent_frames: 0,
            received_messages: 0,
            merged_commits: 0,
            receipts_processed: 0,
            expired_purged,
        }));

        let clamped_ms = listen_ms.clamp(200, 60_000);
        run_ws_realtime_listen(
            &base_url,
            &token,
            Duration::from_millis(clamped_ms),
            |server_frame| {
                let acct = acct.clone();
                let token = token.clone();
                let http = http.clone();
                let report = report.clone();
                async move {
                    let _mls_guard = self.mls_lock.lock().await;
                    let identity_key = self
                        .storage
                        .load_device_identity_key()?
                        .ok_or(KilatError::AccountNotInitialized)?;
                    self.handle_server_ws_frame(
                        &acct,
                        &identity_key,
                        &token,
                        &http,
                        server_frame,
                        &report,
                    )
                    .await
                }
            },
        )
        .await?;

        let final_report = report.lock().expect("report mutex poisoned").clone();
        Ok(final_report)
    }

    async fn handle_server_ws_frame(
        &self,
        acct: &AccountSummary,
        identity_key: &crate::crypto::StoredDeviceIdentityKey,
        token: &str,
        http: &RelayHttpClient,
        server_frame: ServerWsFrame,
        report: &Arc<std::sync::Mutex<SyncReport>>,
    ) -> Result<(Option<i64>, Vec<ClientWsFrame>), KilatError> {
        match server_frame {
            ServerWsFrame::SentAck { msg_id, .. } => {
                self.storage.mark_outbox_frame_sent(&msg_id)?;
                report.lock().expect("report mutex").sent_frames += 1;
                Ok((None, Vec::new()))
            }
            ServerWsFrame::Deliver {
                envelope_id,
                msg_id: wire_msg_id,
                from_device_id,
                group_id_hash,
                kind,
                ciphertext,
                commit_seq,
                ..
            } => {
                let dedup_key = format!("{group_id_hash}:{wire_msg_id}");
                // Pre-decryption replay/re-delivery check (`B-05`): re-ACK without re-consuming OpenMLS ratchet!
                if self.storage.is_envelope_processed(&dedup_key)? {
                    return Ok((Some(envelope_id), Vec::new()));
                }

                let Ok(cipher_bytes) = b64_decode(&ciphertext) else {
                    // Malformed base64 poison envelope (`K-07`): mark processed and ACK to clear queue.
                    let _ = self.storage.mark_envelope_processed(&dedup_key);
                    return Ok((Some(envelope_id), Vec::new()));
                };

                match self
                    .process_incoming_envelope(
                        acct,
                        identity_key,
                        token,
                        http,
                        &wire_msg_id,
                        &from_device_id,
                        &group_id_hash,
                        kind,
                        &cipher_bytes,
                        commit_seq,
                        report,
                    )
                    .await
                {
                    Ok(follow_ups) => {
                        self.storage.mark_envelope_processed(&dedup_key)?;
                        Ok((Some(envelope_id), follow_ups))
                    }
                    Err(KilatError::CryptoError { detail })
                    | Err(KilatError::ValidationError { detail }) => {
                        // Permanent protocol/tamper/spoof rejection (`K-07`, `B-01`):
                        // Roll back in-memory MLS state, record processed, and ACK so poison frames cannot DoS inbox!
                        tracing::warn!(envelope_id, %kind, reason = %detail, "dropping invalid incoming envelope");
                        self.rollback_in_memory_mls_state();
                        let _ = self.storage.mark_envelope_processed(&dedup_key);
                        Ok((Some(envelope_id), Vec::new()))
                    }
                    Err(other) => {
                        // Transient network/storage error: roll back in-memory MLS state and DO NOT ACK!
                        self.rollback_in_memory_mls_state();
                        Err(other)
                    }
                }
            }
            ServerWsFrame::Pong { .. } => Ok((None, Vec::new())),
            ServerWsFrame::Error {
                msg_id,
                code,
                message,
            } => {
                // Isolate per-message relay error (`K-07`) instead of aborting the whole sync session!
                if let Some(failed_wire_id) = msg_id {
                    tracing::warn!(code = %code, "relay rejected outbound frame; marking failed");
                    let _ = self.storage.fail_outbox_frame(&failed_wire_id);
                    Ok((None, Vec::new()))
                } else {
                    Err(KilatError::NetworkError {
                        detail: format!("relay WS error [{code}]: {message}"),
                    })
                }
            }
        }
    }

    /// Cross-checks an OpenMLS leaf `MlsMemberIdentity` + Ed25519 signature key against the relay directory (`B-01`).
    async fn verify_member_against_server_directory(
        &self,
        token: &str,
        http: &RelayHttpClient,
        member: &MlsMemberIdentity,
        sig_pub: &[u8; 32],
    ) -> Result<String, KilatError> {
        let norm_handle = normalize_and_validate_handle(&member.handle).map_err(|e| {
            KilatError::CryptoError {
                detail: format!("invalid handle in MLS credential: {e}"),
            }
        })?;
        // Fast path: already pinned locally with exact `(user_id, device_id, pubkey)` match.
        if let Some(existing) = self.storage.get_contact_by_handle(&norm_handle)? {
            if existing.user_id == member.user_id && !existing.key_changed {
                let pinned_pubs = self.storage.list_contact_device_pubkeys(&existing.user_id)?;
                if pinned_pubs.contains(sig_pub) {
                    return Ok(norm_handle);
                }
            }
        }

        let profile = http.get_public_profile(token, &norm_handle).await?;
        if profile.user_id != member.user_id {
            return Err(KilatError::CryptoError {
                detail: format!(
                    "MLS credential spoofing rejected: user_id mismatch for @{norm_handle}"
                ),
            });
        }
        let matching_dev = profile.devices.iter().find(|d| d.device_id == member.device_id);
        let Some(dev) = matching_dev else {
            return Err(KilatError::CryptoError {
                detail: format!(
                    "MLS credential spoofing rejected: device '{}' does not belong to @{norm_handle}",
                    member.device_id
                ),
            });
        };
        let dir_pub_vec = b64_decode(&dev.identity_pub).map_err(|_| KilatError::CryptoError {
            detail: "invalid directory identity_pub base64".into(),
        })?;
        if dir_pub_vec.as_slice() != sig_pub.as_slice() {
            return Err(KilatError::CryptoError {
                detail: format!(
                    "MLS credential spoofing rejected: signature key does not match @{norm_handle}'s registered device key"
                ),
            });
        }
        Ok(norm_handle)
    }

    #[allow(clippy::too_many_arguments)]
    async fn process_incoming_envelope(
        &self,
        acct: &AccountSummary,
        identity_key: &crate::crypto::StoredDeviceIdentityKey,
        token: &str,
        http: &RelayHttpClient,
        wire_msg_id: &str,
        from_device_id: &str,
        group_id_hash: &str,
        kind: EnvelopeKind,
        cipher_bytes: &[u8],
        commit_seq: Option<i64>,
        report: &Arc<std::sync::Mutex<SyncReport>>,
    ) -> Result<Vec<ClientWsFrame>, KilatError> {
        match kind {
            EnvelopeKind::Welcome => {
                // Idempotent if group already joined — NEVER inject unauthenticated `from_device_id` (`B-02`).
                if self.storage.find_conversation_by_hash(group_id_hash)?.is_some() {
                    return Ok(Vec::new());
                }

                let joined = self
                    .mls
                    .join_group_from_welcome(&acct.user_id, cipher_bytes)?;

                // Verify that the authenticated WebSocket sender device is actually a member of this Welcome (`B-01`).
                let sender_in_tree = joined
                    .peer_members
                    .iter()
                    .any(|(m, _)| m.device_id == from_device_id);
                if !sender_in_tree {
                    return Err(KilatError::CryptoError {
                        detail: "Welcome sender device_id is not an authenticated member of the MLS ratchet tree".into(),
                    });
                }

                let is_group = joined.total_members > 2;
                let mut peer_device_ids = Vec::new();
                let mut dm_peer_user_id: Option<String> = None;
                let mut default_title = "Encrypted Chat".to_string();

                for (member_id, pub_arr) in &joined.peer_members {
                    let norm_handle = self
                        .verify_member_against_server_directory(token, http, member_id, pub_arr)
                        .await?;
                    let key_changed = self.storage.upsert_contact_and_check_key(
                        &member_id.user_id,
                        &norm_handle,
                        &member_id.display_name,
                        pub_arr,
                        Some((&member_id.device_id, "Peer Device")),
                    )?;
                    if key_changed {
                        return Err(KilatError::CryptoError {
                            detail: format!(
                                "rejected incoming Welcome due to unverified key change for @{norm_handle}"
                            ),
                        });
                    }
                    if member_id.device_id != acct.device_id
                        && !peer_device_ids.contains(&member_id.device_id)
                    {
                        peer_device_ids.push(member_id.device_id.clone());
                    }
                    if !is_group {
                        dm_peer_user_id = Some(member_id.user_id.clone());
                        default_title = member_id.display_name.clone();
                    }
                }
                if is_group {
                    default_title = format!(
                        "Group ({})",
                        joined
                            .peer_members
                            .iter()
                            .map(|(m, _)| m.handle.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }

                // Persist MLS state ONLY AFTER every member credential passed directory & key-pinning verification!
                self.persist_mls_state()?;

                self.storage.upsert_conversation(
                    &joined.group_id_hex,
                    &joined.group_id_hash,
                    if is_group {
                        ConversationKind::Group
                    } else {
                        ConversationKind::Dm
                    },
                    &default_title,
                    dm_peer_user_id.as_deref(),
                    None,
                    &peer_device_ids,
                )?;
                self.storage
                    .replace_conversation_devices(&joined.group_id_hex, &peer_device_ids)?;
                Ok(Vec::new())
            }
            EnvelopeKind::Commit | EnvelopeKind::App => {
                let Some((conv_id, last_seq)) =
                    self.storage.find_conversation_by_hash(group_id_hash)?
                else {
                    return Err(KilatError::CryptoError {
                        detail: "received MLS envelope for unknown conversation".into(),
                    });
                };

                if kind == EnvelopeKind::Commit {
                    if let Some(seq) = commit_seq {
                        if seq <= last_seq {
                            return Ok(Vec::new());
                        }
                    }
                }

                let outcome = self.mls.decrypt_group_envelope(&conv_id, cipher_bytes)?;

                match outcome {
                    DecryptedMlsOutcome::CommitMerged { active_members, .. } => {
                        let mut reconciled_peer_devices = Vec::new();
                        for (member_id, pub_arr) in &active_members {
                            if member_id.user_id == acct.user_id {
                                if member_id.device_id != acct.device_id
                                    && !reconciled_peer_devices.contains(&member_id.device_id)
                                {
                                    reconciled_peer_devices.push(member_id.device_id.clone());
                                }
                                continue;
                            }
                            let norm_handle = self
                                .verify_member_against_server_directory(
                                    token, http, member_id, pub_arr,
                                )
                                .await?;
                            let _ = self.storage.upsert_contact_and_check_key(
                                &member_id.user_id,
                                &norm_handle,
                                &member_id.display_name,
                                pub_arr,
                                Some((&member_id.device_id, "Peer Device")),
                            )?;
                            if !reconciled_peer_devices.contains(&member_id.device_id) {
                                reconciled_peer_devices.push(member_id.device_id.clone());
                            }
                        }

                        self.persist_mls_state()?;
                        self.storage
                            .replace_conversation_devices(&conv_id, &reconciled_peer_devices)?;
                        if let Some(seq) = commit_seq {
                            self.storage.advance_commit_seq(&conv_id, seq)?;
                        }
                        report.lock().expect("report mutex").merged_commits += 1;
                        Ok(Vec::new())
                    }
                    DecryptedMlsOutcome::ProposalQueued => {
                        self.persist_mls_state()?;
                        Ok(Vec::new())
                    }
                    DecryptedMlsOutcome::Application {
                        sender_identity,
                        sender_signature_pub,
                        payload,
                    } => {
                        // Enforce authenticated OpenMLS leaf sender (`K-04`, `B-01`).
                        let (Some(auth_member), Some(sig_pub)) =
                            (sender_identity, sender_signature_pub)
                        else {
                            return Err(KilatError::CryptoError {
                                detail: "rejected MLS application message without authenticated Member leaf credential".into(),
                            });
                        };
                        if auth_member.device_id != from_device_id {
                            return Err(KilatError::CryptoError {
                                detail: "MLS leaf device_id does not match relay sender device_id".into(),
                            });
                        }
                        let norm_handle = self
                            .verify_member_against_server_directory(
                                token,
                                http,
                                &auth_member,
                                &sig_pub,
                            )
                            .await?;
                        let _ = self.storage.upsert_contact_and_check_key(
                            &auth_member.user_id,
                            &norm_handle,
                            &auth_member.display_name,
                            &sig_pub,
                            Some((&auth_member.device_id, "Peer Device")),
                        )?;

                        self.persist_mls_state()?;
                        self.apply_decrypted_payload(
                            acct,
                            identity_key,
                            &conv_id,
                            group_id_hash,
                            from_device_id,
                            wire_msg_id,
                            &auth_member,
                            *payload,
                            report,
                        )
                    }
                }
            }
        }
    }

    fn clamp_incoming_timestamp(peer_sent_at_ms: i64) -> i64 {
        let now = now_ms();
        let min_allowed = now - ENVELOPE_TTL_MS;
        let max_allowed = now + 60_000;
        if peer_sent_at_ms < min_allowed || peer_sent_at_ms > max_allowed {
            now
        } else {
            peer_sent_at_ms
        }
    }

    fn effective_incoming_disappear_secs(
        local_conv_disappear: Option<i64>,
        peer_disappear: Option<u64>,
    ) -> Option<u64> {
        let local_u64 = local_conv_disappear.filter(|s| *s > 0).map(|s| s as u64);
        let peer_u64 = peer_disappear.filter(|s| *s > 0);
        match (local_u64, peer_u64) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_decrypted_payload(
        &self,
        acct: &AccountSummary,
        identity_key: &crate::crypto::StoredDeviceIdentityKey,
        conv_id: &str,
        group_id_hash: &str,
        from_device_id: &str,
        wire_msg_id: &str,
        auth_sender: &MlsMemberIdentity,
        payload: MlsAppPayload,
        report: &Arc<std::sync::Mutex<SyncReport>>,
    ) -> Result<Vec<ClientWsFrame>, KilatError> {
        let (local_kind, local_disappear) = self
            .storage
            .get_conversation_meta(conv_id)?
            .unwrap_or_else(|| ("dm".to_string(), None));

        match payload {
            MlsAppPayload::Text {
                msg_id,
                sender_user_id,
                group_title,
                body_text,
                reply_to_id,
                disappear_secs,
                sent_at_ms,
                ..
            } => {
                if sender_user_id != auth_sender.user_id {
                    return Err(KilatError::CryptoError {
                        detail: "inner payload sender_user_id does not match authenticated MLS leaf sender".into(),
                    });
                }
                // Only update group title when local conversation is actually a `group` (`B-09`).
                if local_kind == "group" {
                    if let Some(title) = group_title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                        let existing_devs = self.storage.get_conversation_devices(conv_id)?;
                        self.storage.upsert_conversation(
                            conv_id,
                            group_id_hash,
                            ConversationKind::Group,
                            &title,
                            None,
                            local_disappear,
                            &existing_devs,
                        )?;
                    }
                }

                let effective_id = if msg_id.is_empty() {
                    wire_msg_id
                } else {
                    &msg_id
                };
                let effective_ts = Self::clamp_incoming_timestamp(sent_at_ms);
                let effective_disappear =
                    Self::effective_incoming_disappear_secs(local_disappear, disappear_secs);

                let newly_inserted = self.storage.insert_message_idempotent(
                    effective_id,
                    conv_id,
                    &auth_sender.user_id,
                    false,
                    &body_text,
                    reply_to_id.as_deref(),
                    DeliveryStatus::Delivered,
                    effective_ts,
                    effective_disappear,
                    None,
                )?;
                if newly_inserted {
                    report.lock().expect("report mutex").received_messages += 1;
                    return self.build_delivered_receipt_frame(
                        acct,
                        identity_key,
                        conv_id,
                        group_id_hash,
                        from_device_id,
                        effective_id,
                    );
                }
                Ok(Vec::new())
            }
            MlsAppPayload::Media {
                msg_id,
                sender_user_id,
                group_title,
                body_text,
                attachment,
                reply_to_id,
                disappear_secs,
                sent_at_ms,
                ..
            } => {
                if sender_user_id != auth_sender.user_id {
                    return Err(KilatError::CryptoError {
                        detail: "inner media sender_user_id does not match authenticated MLS leaf sender".into(),
                    });
                }
                if local_kind == "group" {
                    if let Some(title) = group_title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
                        let existing_devs = self.storage.get_conversation_devices(conv_id)?;
                        self.storage.upsert_conversation(
                            conv_id,
                            group_id_hash,
                            ConversationKind::Group,
                            &title,
                            None,
                            local_disappear,
                            &existing_devs,
                        )?;
                    }
                }

                let key_vec = Zeroizing::new(
                    b64_decode(&attachment.file_key_b64).map_err(|_| KilatError::CryptoError {
                        detail: "invalid base64 attachment file_key".into(),
                    })?,
                );
                let key_arr: [u8; 32] =
                    key_vec
                        .as_slice()
                        .try_into()
                        .map_err(|_| KilatError::CryptoError {
                            detail: "attachment file_key must be 32 bytes".into(),
                        })?;
                let nonce_vec =
                    b64_decode(&attachment.nonce_b64).map_err(|_| KilatError::CryptoError {
                        detail: "invalid base64 attachment nonce".into(),
                    })?;
                let nonce_arr: [u8; 12] =
                    nonce_vec
                        .as_slice()
                        .try_into()
                        .map_err(|_| KilatError::CryptoError {
                            detail: "attachment nonce must be 12 bytes".into(),
                        })?;

                let safe_file_name = sanitize_attachment_filename(&attachment.file_name);
                let effective_id = if msg_id.is_empty() {
                    wire_msg_id.to_string()
                } else {
                    msg_id
                };
                let effective_ts = Self::clamp_incoming_timestamp(sent_at_ms);
                let effective_disappear =
                    Self::effective_incoming_disappear_secs(local_disappear, disappear_secs);

                let stored_att = StoredAttachmentSecrets {
                    summary: AttachmentSummary {
                        id: Uuid::new_v4().to_string(),
                        message_id: effective_id.clone(),
                        blob_id: attachment.blob_id.clone(),
                        file_name: safe_file_name,
                        mime_type: attachment.mime_type.clone(),
                        byte_size: attachment.byte_size as i64,
                        sha256_hex: attachment.sha256_hex.clone(),
                    },
                    file_key: Zeroizing::new(key_arr),
                    nonce: nonce_arr,
                };

                let newly_inserted = self.storage.insert_message_idempotent(
                    &effective_id,
                    conv_id,
                    &auth_sender.user_id,
                    false,
                    &body_text,
                    reply_to_id.as_deref(),
                    DeliveryStatus::Delivered,
                    effective_ts,
                    effective_disappear,
                    Some(&stored_att),
                )?;
                if newly_inserted {
                    report.lock().expect("report mutex").received_messages += 1;
                    return self.build_delivered_receipt_frame(
                        acct,
                        identity_key,
                        conv_id,
                        group_id_hash,
                        from_device_id,
                        &effective_id,
                    );
                }
                Ok(Vec::new())
            }
            MlsAppPayload::Receipt {
                target_msg_id,
                sender_user_id,
                receipt,
                ..
            } => {
                if sender_user_id != auth_sender.user_id {
                    return Err(KilatError::CryptoError {
                        detail: "receipt sender_user_id does not match authenticated MLS leaf sender".into(),
                    });
                }
                let new_status = match receipt {
                    ReceiptKind::Delivered => DeliveryStatus::Delivered,
                    ReceiptKind::Read => DeliveryStatus::Read,
                };
                if self.storage.update_outgoing_message_status_in_conversation(
                    conv_id,
                    &target_msg_id,
                    new_status,
                )? {
                    report.lock().expect("report mutex").receipts_processed += 1;
                }
                Ok(Vec::new())
            }
        }
    }

    fn build_delivered_receipt_frame(
        &self,
        acct: &AccountSummary,
        identity_key: &crate::crypto::StoredDeviceIdentityKey,
        conv_id: &str,
        group_id_hash: &str,
        to_device_id: &str,
        target_msg_id: &str,
    ) -> Result<Vec<ClientWsFrame>, KilatError> {
        let receipt_payload = MlsAppPayload::Receipt {
            target_msg_id: target_msg_id.to_string(),
            sender_user_id: acct.user_id.clone(),
            receipt: ReceiptKind::Delivered,
            sent_at_ms: now_ms(),
        };
        let cipher =
            self.mls
                .encrypt_application_payload(identity_key, conv_id, &receipt_payload)?;
        self.persist_mls_state()?;

        Ok(vec![ClientWsFrame::Send {
            msg_id: Uuid::new_v4().to_string(),
            to_device_id: to_device_id.to_string(),
            group_id_hash: group_id_hash.to_string(),
            kind: EnvelopeKind::App,
            ciphertext: b64_encode(&cipher),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_filename_strips_traversal_dotfiles_and_controls() {
        assert_eq!(
            sanitize_attachment_filename("../../etc/passwd"),
            "passwd"
        );
        assert_eq!(
            sanitize_attachment_filename("..\\..\\Users\\alice\\.zshrc"),
            "zshrc"
        );
        assert_eq!(sanitize_attachment_filename("..."), "attachment.bin");
        assert_eq!(
            sanitize_attachment_filename("laporan\0\n2026.pdf"),
            "laporan2026.pdf"
        );
    }
}
