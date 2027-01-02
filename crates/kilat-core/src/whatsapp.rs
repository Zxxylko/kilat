//! Real WhatsApp Multi-Device Companion bridge (`whatsapp-rust` v0.9).
//!
//! - Pairs directly with the user's phone via live QR Code (`Settings -> Linked Devices`)
//!   or 8-character Phone Number Pairing Code.
//! - Encrypts BOTH the Signal session store (`wa_signal.db`) and the local chat/FTS5
//!   mirror (`wa_messages.db`) with SQLCipher AES-256 unlocked via macOS Keychain.
//! - Supports replies/quotes, emoji reactions, message edits & revokes, chat pin/archive/mute,
//!   live typing/recording presence, lazy profile picture previews, and automatic WAL checkpointing.
//! - Never logs message plaintext, JIDs, phone numbers, Signal keys, or QR tokens.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use diesel::RunQueryDsl;
use tokio::sync::{watch, Mutex as AsyncMutex};
use whatsapp_rust::download::{DownloadLimits, MediaType};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::*;
use whatsapp_rust::send::RevokeType;
use whatsapp_rust::store::{SqliteDatabase, SqliteDatabaseConfig};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::wacore::types::events::LazyHistorySync;
use whatsapp_rust::wacore::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::whatsapp::device_props::PlatformType;
use whatsapp_rust::{ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType};
use zeroize::Zeroizing;

use crate::api_server::{dispatch_webhook_async, validate_webhook_url, LocalApiServer};
use crate::error::KilatError;
use crate::sanitize_attachment_filename;
use crate::wa_store::{
    detect_promise_hint, fallback_title, now_ms, NewWaMessage, WaChat, WaFeatureSettings,
    WaMemoryCard, WaMessage, WaPromiseItem, WaScheduledMessage, WaSearchHit, WaStore, WaStreakInfo,
};

const MAX_WA_MEDIA_BYTES: usize = 50 * 1024 * 1024;

/// Snapshot of the WhatsApp Companion session exposed across UniFFI to SwiftUI.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaSessionSnapshot {
    /// `idle` | `connecting` | `qr_ready` | `pair_code_ready` | `syncing` | `connected` | `qr_expired` | `logged_out` | `error`
    pub phase: String,
    /// Raw WhatsApp QR payload (`2@...`) to render natively via CoreImage `CIQRCodeGenerator`.
    pub qr_code: Option<String>,
    pub qr_expires_at_ms: i64,
    /// Optional 8-character phone-number pairing code (e.g. `ABCD-1234`).
    pub pair_code: Option<String>,
    pub pair_code_expires_at_ms: i64,
    pub account_jid: Option<String>,
    pub push_name: Option<String>,
    /// `0..=100` while `HistorySync` is running.
    pub sync_progress: i32,
    pub synced_chats: i64,
    pub error_message: Option<String>,
    /// Active typing/recording indicators formatted as `"chat_jid|label"`.
    pub typing_entries: Vec<String>,
    /// Differential hint: `"session"` | `"chats"` | `"messages"` | `"presence"`
    pub last_change_kind: String,
    /// Chat JID affected by the most recent message/presence/receipt update.
    pub last_changed_chat: Option<String>,
    /// Active incoming call alert (if any).
    pub incoming_call_id: Option<String>,
    pub incoming_call_from: Option<String>,
    pub incoming_call_jid: Option<String>,
    pub incoming_call_is_video: bool,
    /// Monotonically increasing revision counter for zero-polling UI updates.
    pub revision: u64,
}

impl Default for WaSessionSnapshot {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            qr_code: None,
            qr_expires_at_ms: 0,
            pair_code: None,
            pair_code_expires_at_ms: 0,
            account_jid: None,
            push_name: None,
            sync_progress: 0,
            synced_chats: 0,
            error_message: None,
            typing_entries: Vec::new(),
            last_change_kind: "session".into(),
            last_changed_chat: None,
            incoming_call_id: None,
            incoming_call_from: None,
            incoming_call_jid: None,
            incoming_call_is_video: false,
            revision: 1,
        }
    }
}

struct ActiveBot {
    handle: BotHandle,
    client: Arc<Client>,
}

pub struct WhatsAppEngine {
    data_dir: PathBuf,
    master_key: Zeroizing<[u8; 32]>,
    store: Arc<WaStore>,
    state: Arc<StdMutex<WaSessionSnapshot>>,
    typing_map: Arc<StdMutex<BTreeMap<String, String>>>,
    rev_tx: watch::Sender<u64>,
    rev_rx: watch::Receiver<u64>,
    bot_slot: AsyncMutex<Option<ActiveBot>>,
    group_fetch_inflight: Arc<StdMutex<HashSet<String>>>,
    settings_cache: Arc<StdMutex<WaFeatureSettings>>,
    api_server: Arc<LocalApiServer>,
    scheduler_started: Arc<StdMutex<bool>>,
    #[cfg(feature = "voip")]
    voip: Arc<crate::voip_bridge::VoipBridge>,
}

impl WhatsAppEngine {
    pub fn open(
        data_dir: PathBuf,
        master_key: Zeroizing<[u8; 32]>,
    ) -> Result<Arc<Self>, KilatError> {
        let msg_db_path = data_dir.join("wa_messages.db");
        let store = Arc::new(WaStore::open(&msg_db_path, &master_key)?);
        let loaded_settings = store.load_settings();
        let initial = WaSessionSnapshot::default();
        let (rev_tx, rev_rx) = watch::channel(initial.revision);
        Ok(Arc::new(Self {
            data_dir,
            master_key,
            store,
            state: Arc::new(StdMutex::new(initial)),
            typing_map: Arc::new(StdMutex::new(BTreeMap::new())),
            rev_tx,
            rev_rx,
            bot_slot: AsyncMutex::new(None),
            group_fetch_inflight: Arc::new(StdMutex::new(HashSet::new())),
            settings_cache: Arc::new(StdMutex::new(loaded_settings)),
            api_server: Arc::new(LocalApiServer::new()),
            scheduler_started: Arc::new(StdMutex::new(false)),
            #[cfg(feature = "voip")]
            voip: Arc::new(crate::voip_bridge::VoipBridge::new()),
        }))
    }

    pub fn settings(&self) -> WaFeatureSettings {
        self.settings_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn is_chat_locked(&self, jid: &str) -> bool {
        let canon = self.store.canonical_jid(jid);
        self.store.is_chat_locked(&canon)
    }

    pub fn set_chat_locked(&self, jid: &str, locked: bool) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(jid);
        self.store.set_chat_locked(&canon, locked)?;
        self.bump_change("chats", Some(canon));
        Ok(())
    }

    pub async fn apply_settings(
        self: &Arc<Self>,
        mut next: WaFeatureSettings,
        api_token: Zeroizing<String>,
    ) -> Result<WaFeatureSettings, KilatError> {
        next.api_port = next.api_port.max(1024);
        if !next.webhook_url.trim().is_empty() {
            next.webhook_url = validate_webhook_url(&next.webhook_url)?;
        }
        self.store.save_settings(&next)?;
        *self
            .settings_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = next.clone();

        if next.api_enabled {
            self.api_server
                .start(Arc::clone(self), next.api_port, api_token)
                .await?;
        } else {
            self.api_server.stop().await;
        }
        Ok(next)
    }

    pub fn test_webhook(&self) -> Result<(), KilatError> {
        let cfg = self.settings();
        let url = validate_webhook_url(&cfg.webhook_url)?;
        dispatch_webhook_async(
            url,
            cfg.webhook_secret,
            "ping",
            serde_json::json!({ "message": "Tes webhook dari Kilat v1.2 berhasil!" }),
        );
        Ok(())
    }

    pub fn schedule_message(
        &self,
        chat_or_phone: &str,
        body_text: &str,
        send_at_ms: i64,
    ) -> Result<WaScheduledMessage, KilatError> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "Pesan terjadwal tidak boleh kosong".into(),
            });
        }
        let target_jid = parse_target_jid(chat_or_phone)?;
        let chat_jid = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let id = uuid::Uuid::new_v4().to_string();
        self.store.schedule_message(&id, &chat_jid, trimmed, send_at_ms)?;
        Ok(WaScheduledMessage {
            id,
            chat_title: self.store.chat_title(&chat_jid),
            chat_jid,
            body_text: trimmed.to_string(),
            send_at_ms,
            status: "scheduled".into(),
        })
    }

    pub fn list_scheduled_messages(&self) -> Result<Vec<WaScheduledMessage>, KilatError> {
        self.store.list_scheduled_messages()
    }

    pub fn cancel_scheduled_message(&self, id: &str) -> Result<(), KilatError> {
        self.store.cancel_scheduled_message(id)
    }

    // ---------------------------------------------------------------- Api Streak, Save Contact, Memory Cards & Radar

    pub fn list_streaks(&self, tz_offset_secs: i64) -> Result<Vec<WaStreakInfo>, KilatError> {
        self.store.list_streaks(tz_offset_secs)
    }

    pub fn get_streak(&self, chat_jid: &str, tz_offset_secs: i64) -> Result<WaStreakInfo, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.get_streak(&canon, tz_offset_secs)
    }

    /// Saves a contact's name locally AND syncs it directly to the user's phone address book
    /// (`save_on_primary_addressbook = true`) whenever the JID is a phone-number JID (`@s.whatsapp.net`).
    pub async fn save_contact(&self, chat_or_phone: &str, full_name: &str) -> Result<bool, KilatError> {
        let trimmed = full_name.trim();
        if trimmed.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "Nama kontak tidak boleh kosong".into(),
            });
        }
        let target_jid = parse_target_jid(chat_or_phone)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        // Always save locally in encrypted SQLCipher first AND update chat title immediately so it overrides old names/numbers.
        self.store.put_full_name(&canon, trimmed)?;
        let _ = self.store.set_chat_name(&canon, trimmed);
        self.bump_change("chats", Some(canon.clone()));
        if canon.ends_with("@g.us") {
            return Ok(false);
        }

        let mut synced_to_phone = false;
        let parsed_canon = canon.parse::<Jid>().unwrap_or(target_jid);
        if parsed_canon.is_pn() {
            if let Ok(client) = self.active_client().await {
                let first_name = trimmed.split_whitespace().next().map(String::from);
                client
                    .chat_actions()
                    .save_contact(&parsed_canon, Some(trimmed.to_string()), first_name, true)
                    .await
                    .map_err(|e| KilatError::NetworkError {
                        detail: format!("Nama tersimpan lokal di Mac, gagal sinkron ke kontak HP: {e}"),
                    })?;
                synced_to_phone = true;
            }
        }
        Ok(synced_to_phone)
    }

    pub fn get_memory_card(&self, chat_jid: &str) -> WaMemoryCard {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.get_memory_card(&canon)
    }

    pub fn save_memory_note(
        &self,
        chat_jid: &str,
        note: &str,
        pin_note: bool,
    ) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.save_memory_note(&canon, note, pin_note)?;
        self.bump_change("chats", Some(canon));
        Ok(())
    }

    pub fn list_promises(&self) -> Result<Vec<WaPromiseItem>, KilatError> {
        self.store.list_promises()
    }

    pub fn add_promise(
        &self,
        chat_jid: &str,
        message_id: Option<String>,
        summary: &str,
        due_hint: &str,
    ) -> Result<Option<WaPromiseItem>, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        let id = uuid::Uuid::new_v4().to_string();
        self.store
            .add_promise(&id, &canon, message_id.as_deref(), summary, due_hint)
    }

    pub fn toggle_promise(&self, id: &str, done: bool) -> Result<(), KilatError> {
        self.store.toggle_promise(id, done)
    }

    pub fn delete_promise(&self, id: &str) -> Result<(), KilatError> {
        self.store.delete_promise(id)
    }

    pub fn on_this_day_messages(&self, chat_jid: &str) -> Result<Vec<WaMessage>, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.on_this_day_messages(&canon)
    }

    pub fn evaluate_caller_trust(&self, chat_jid: &str) -> crate::cyber_shield::CallerTrustReport {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.evaluate_caller_trust(&canon)
    }

    pub fn set_inner_circle(
        &self,
        chat_jid: &str,
        safe_word_hint: &str,
        backup_jid: &str,
    ) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        let backup = if backup_jid.trim().is_empty() {
            String::new()
        } else {
            self.store.canonical_jid(backup_jid.trim())
        };
        self.store.set_inner_circle(&canon, safe_word_hint, &backup)
    }

    pub fn remove_inner_circle(&self, chat_jid: &str) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.remove_inner_circle(&canon)
    }

    pub fn list_inner_circle(&self) -> Result<Vec<crate::cyber_shield::InnerCircleEntry>, KilatError> {
        self.store.list_inner_circle()
    }

    pub fn flag_watchlist(&self, chat_jid: &str, note: &str) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.flag_watchlist(&canon, note)
    }

    pub fn remove_watchlist(&self, chat_jid: &str) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.remove_watchlist(&canon)
    }

    pub fn list_watchlist(&self) -> Result<Vec<crate::cyber_shield::WatchlistEntry>, KilatError> {
        self.store.list_watchlist()
    }

    pub fn list_message_revisions(
        &self,
        chat_jid: &str,
        message_id: &str,
    ) -> Result<Vec<crate::cyber_dossier::MessageRevision>, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.list_message_revisions(&canon, message_id)
    }

    pub fn save_evidence_item(
        &self,
        chat_jid: &str,
        message_id: &str,
        tag: &str,
        note: &str,
    ) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.save_evidence_item(&canon, message_id, tag, note)
    }

    pub fn remove_evidence_item(&self, chat_jid: &str, message_id: &str) -> Result<(), KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.remove_evidence_item(&canon, message_id)
    }

    pub fn list_vault_items(
        &self,
        filter: &str,
        query: &str,
    ) -> Result<Vec<crate::cyber_dossier::VaultItem>, KilatError> {
        self.store.list_vault_items(filter, query)
    }

    pub fn get_sender_dossier(&self, chat_jid: &str) -> crate::cyber_dossier::SenderDossier {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.get_sender_dossier(&canon)
    }

    pub fn prune_vault_older_than(&self, days: i64) -> Result<u32, KilatError> {
        self.store.prune_vault_older_than(days)
    }

    fn spawn_scheduler_if_needed(self: &Arc<Self>) {
        let mut started = self
            .scheduler_started
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if *started {
            return;
        }
        *started = true;
        drop(started);

        let eng = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(15)).await;
                let now = now_ms();
                if let Ok(due) = eng.store.take_due_scheduled_messages(now) {
                    for (id, chat_jid, body) in due {
                        let ok = eng.send_text(&chat_jid, &body).await.is_ok();
                        let _ = eng.store.finish_scheduled_message(&id, ok);
                    }
                }
            }
        });
    }

    pub fn snapshot(&self) -> WaSessionSnapshot {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn mutate_state<F: FnOnce(&mut WaSessionSnapshot)>(&self, kind: &str, chat: Option<String>, f: F) {
        let next_rev = {
            let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut guard);
            guard.last_change_kind = kind.to_string();
            guard.last_changed_chat = chat;
            guard.revision = guard.revision.saturating_add(1);
            guard.revision
        };
        let _ = self.rev_tx.send(next_rev);
    }

    fn bump_change(&self, kind: &str, chat: Option<String>) {
        self.mutate_state(kind, chat, |_| {});
    }

    pub async fn wait_for_update(&self, since_revision: u64, timeout_ms: u64) -> WaSessionSnapshot {
        let mut rx = self.rev_rx.clone();
        if *rx.borrow_and_update() > since_revision {
            return self.snapshot();
        }
        let wait_ms = timeout_ms.clamp(100, 60_000);
        let _ = tokio::time::timeout(Duration::from_millis(wait_ms), async {
            loop {
                if rx.changed().await.is_err() {
                    break;
                }
                if *rx.borrow() > since_revision {
                    break;
                }
            }
        })
        .await;
        self.snapshot()
    }

    async fn open_encrypted_signal_store(&self) -> Result<SqliteStore, KilatError> {
        let signal_db_path = self.data_dir.join("wa_signal.db");
        let signal_url = signal_db_path.to_string_lossy().into_owned();
        let key_copy = self.master_key.clone();

        let config = SqliteDatabaseConfig::default()
            .with_read_pool_size(1)
            .with_connection_init(move |conn| {
                let hex_key = Zeroizing::new(hex::encode(*key_copy));
                let pragma = Zeroizing::new(format!("PRAGMA key = \"x'{}'\";", *hex_key));
                diesel::sql_query(&*pragma).execute(conn)?;
                diesel::sql_query("PRAGMA cipher_memory_security = ON;").execute(conn)?;
                diesel::sql_query("PRAGMA secure_delete = ON;").execute(conn)?;
                diesel::sql_query("PRAGMA cache_size = -512;").execute(conn)?;
                diesel::sql_query("PRAGMA mmap_size = 0;").execute(conn)?;
                diesel::sql_query("SELECT count(*) FROM sqlite_master;").execute(conn)?;
                Ok(())
            });

        let db = SqliteDatabase::open(&signal_url, config)
            .await
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to open encrypted WhatsApp Signal store: {e}"),
            })?;
        Ok(db.store(1))
    }

    pub async fn start_session(
        self: &Arc<Self>,
        pair_phone: Option<String>,
        force_restart: bool,
    ) -> Result<WaSessionSnapshot, KilatError> {
        let mut slot = self.bot_slot.lock().await;
        if let Some(existing) = slot.as_ref() {
            if !force_restart {
                if let Some(ref raw_phone) = pair_phone {
                    let cleaned = normalize_phone_digits(raw_phone)?;
                    let snap = self.snapshot();
                    // Keep the live socket & active pair code intact so tapping again does not abort
                    // an in-progress phone handshake or trigger WhatsApp 400 rate-limiting.
                    if snap.phase == "pair_code_ready"
                        && snap.pair_code.is_some()
                        && snap.pair_code_expires_at_ms > now_ms() + 15_000
                    {
                        return Ok(snap);
                    }
                    // Only reuse the live socket when the Noise handshake has already reached qr_ready.
                    // Otherwise, restart cleanly with `with_pair_code` so whatsapp-rust sends the code
                    // immediately after handshake completes.
                    if snap.phase == "qr_ready" {
                        match existing
                            .client
                            .pair_with_code(PairCodeOptions {
                                phone_number: cleaned,
                                ..Default::default()
                            })
                            .await
                        {
                            Ok(code) => {
                                let formatted = format_pair_code(&code);
                                self.mutate_state("session", None, |s| {
                                    s.phase = "pair_code_ready".into();
                                    s.pair_code = Some(formatted);
                                    s.pair_code_expires_at_ms = now_ms() + 180_000;
                                    s.error_message = None;
                                });
                                return Ok(self.snapshot());
                            }
                            Err(_) => {
                                // Fall through to clean restart with `with_pair_code`.
                            }
                        }
                    }
                } else {
                    let snap = self.snapshot();
                    if snap.phase != "idle"
                        && snap.phase != "qr_expired"
                        && snap.phase != "logged_out"
                        && snap.phase != "error"
                    {
                        return Ok(snap);
                    }
                }
            }
            if let Some(old) = slot.take() {
                old.handle.abort();
            }
        }

        let cleaned_pair_phone = match pair_phone {
            Some(ref p) => Some(normalize_phone_digits(p)?),
            None => None,
        };

        self.mutate_state("session", None, |s| {
            s.phase = "connecting".into();
            s.qr_code = None;
            s.pair_code = None;
            s.error_message = None;
        });

        let signal_store = self.open_encrypted_signal_store().await?;
        let engine = Arc::clone(self);

        let mut builder = Bot::builder()
            .with_backend(signal_store)
            .with_device_props(
                DevicePropsOverride::new()
                    .with_os(platform_device_label())
                    .with_platform_type(if cfg!(target_os = "android") {
                        PlatformType::CHROME
                    } else {
                        PlatformType::DESKTOP
                    }),
            )
            .on_event(move |event, client| {
                let eng = Arc::clone(&engine);
                async move {
                    eng.handle_wa_event(event, client).await;
                }
            });

        if let Some(phone) = cleaned_pair_phone {
            builder = builder.with_pair_code(PairCodeOptions {
                phone_number: phone,
                ..Default::default()
            });
        }

        let bot = builder.build().await.map_err(|e| {
            self.mutate_state("session", None, |s| {
                s.phase = "error".into();
                s.error_message = Some(format!("Gagal menyiapkan sesi WhatsApp: {e}"));
            });
            KilatError::NetworkError {
                detail: format!("failed to build WhatsApp client: {e}"),
            }
        })?;

        let client = bot.client();
        let handle = bot.spawn();
        *slot = Some(ActiveBot { handle, client });
        self.spawn_scheduler_if_needed();

        Ok(self.snapshot())
    }

    async fn handle_wa_event(self: &Arc<Self>, event: Arc<Event>, client: Arc<Client>) {
        match &*event {
            Event::PairingQrCode(qr) => {
                let expires = now_ms() + (qr.timeout.as_millis() as i64);
                let code = qr.code.clone();
                self.mutate_state("session", None, |s| {
                    if s.phase != "pair_code_ready" {
                        s.phase = "qr_ready".into();
                    }
                    s.qr_code = Some(code);
                    s.qr_expires_at_ms = expires;
                    s.error_message = None;
                });
            }
            Event::PairingCode(pc) => {
                let expires = now_ms() + (pc.timeout.as_millis() as i64);
                let formatted = format_pair_code(&pc.code);
                self.mutate_state("session", None, |s| {
                    s.phase = "pair_code_ready".into();
                    s.pair_code = Some(formatted);
                    s.pair_code_expires_at_ms = expires;
                    s.error_message = None;
                });
            }
            Event::PairingCodeError(err) => {
                self.mutate_state("session", None, |s| {
                    s.error_message = Some(format!("Gagal membuat kode tautan nomor HP: {err:?}"));
                    if s.qr_code.is_some() {
                        s.phase = "qr_ready".into();
                    } else {
                        s.phase = "error".into();
                    }
                });
            }
            Event::PairingQrCodesExhausted(_) => {
                self.mutate_state("session", None, |s| {
                    if s.phase != "connected" && s.phase != "syncing" {
                        s.phase = "qr_expired".into();
                        s.qr_code = None;
                    }
                });
            }
            Event::PairSuccess(ps) => {
                let pn = ps.id.to_non_ad_string();
                let lid = ps.lid.to_non_ad_string();
                let _ = self.store.put_alias(&lid, &pn);
                let push = {
                    let p = client.push_name();
                    if p.trim().is_empty() {
                        (!ps.business_name.trim().is_empty()).then(|| ps.business_name.clone())
                    } else {
                        Some(p)
                    }
                };
                self.mutate_state("session", None, |s| {
                    s.phase = "syncing".into();
                    s.qr_code = None;
                    s.pair_code = None;
                    s.account_jid = Some(pn);
                    if push.is_some() {
                        s.push_name = push;
                    }
                    s.sync_progress = 5;
                    s.error_message = None;
                });
            }
            Event::PairError(pe) => {
                self.mutate_state("session", None, |s| {
                    s.phase = "error".into();
                    s.error_message = Some(format!("Gagal menautkan perangkat: {pe:?}"));
                });
            }
            Event::Connected(_) => {
                let own_jid = client
                    .pn()
                    .or_else(|| client.lid())
                    .map(|j| j.to_non_ad_string());
                if let (Some(pn), Some(lid)) = (client.pn(), client.lid()) {
                    let _ = self
                        .store
                        .put_alias(&lid.to_non_ad_string(), &pn.to_non_ad_string());
                }
                let push = {
                    let p = client.push_name();
                    (!p.trim().is_empty()).then_some(p)
                };
                self.mutate_state("session", None, |s| {
                    s.phase = "connected".into();
                    s.qr_code = None;
                    s.pair_code = None;
                    if own_jid.is_some() {
                        s.account_jid = own_jid;
                    }
                    if push.is_some() {
                        s.push_name = push;
                    }
                    s.error_message = None;
                });
            }
            Event::SelfPushNameUpdated(u) => {
                let name = u.new_name.clone();
                if !name.trim().is_empty() {
                    self.mutate_state("session", None, |s| {
                        s.push_name = Some(name);
                    });
                }
            }
            Event::HistorySync(lazy) => {
                self.ingest_history_sync(lazy);
            }
            Event::Messages(batch) => {
                let mut last_chat: Option<String> = None;
                for item in batch.iter() {
                    if let Some(chat) = self.ingest_live_message(item, &client) {
                        last_chat = Some(chat);
                    }
                }
                if let Some(chat) = last_chat {
                    self.bump_change("messages", Some(chat));
                }
            }
            Event::Receipt(rcpt) => {
                let target_status = match rcpt.r#type {
                    ReceiptType::Sent | ReceiptType::Sender => Some("sent"),
                    ReceiptType::Delivered => Some("delivered"),
                    ReceiptType::Read | ReceiptType::ReadSelf => Some("read"),
                    ReceiptType::Played | ReceiptType::PlayedSelf => Some("read"),
                    ReceiptType::ServerError => Some("failed"),
                    _ => None,
                };
                if let Some(st) = target_status {
                    let ids: Vec<String> = rcpt.message_ids.iter().map(|m| m.to_string()).collect();
                    if self.store.upgrade_status(&ids, st).unwrap_or(0) > 0 {
                        let chat = self.store.canonical_jid(&rcpt.source.chat.to_non_ad_string());
                        self.bump_change("messages", Some(chat));
                    }
                }
            }
            Event::ChatPresence(cp) => {
                let chat_jid = self.store.canonical_jid(&cp.source.chat.to_non_ad_string());
                let is_group = cp.source.is_group || chat_jid.ends_with("@g.us");
                let sender_jid = self
                    .store
                    .canonical_jid(&cp.source.sender.to_non_ad_string());
                let label_opt = match cp.state {
                    ChatActivity::Typing => {
                        if is_group {
                            let who = self.resolve_sender_label(&sender_jid, false, None);
                            Some(format!("{who} sedang mengetik..."))
                        } else {
                            Some("sedang mengetik...".to_string())
                        }
                    }
                    ChatActivity::RecordingAudio => {
                        if is_group {
                            let who = self.resolve_sender_label(&sender_jid, false, None);
                            Some(format!("{who} merekam audio..."))
                        } else {
                            Some("merekam audio...".to_string())
                        }
                    }
                    ChatActivity::Idle | _ => None,
                };

                let entries = {
                    let mut map = self.typing_map.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(lbl) = label_opt {
                        map.insert(chat_jid.clone(), lbl);
                    } else {
                        map.remove(&chat_jid);
                    }
                    map.iter()
                        .map(|(k, v)| format!("{k}|{v}"))
                        .collect::<Vec<_>>()
                };
                self.mutate_state("presence", Some(chat_jid), |s| {
                    s.typing_entries = entries;
                });
            }
            Event::PinUpdate(p) => {
                let chat_jid = self.store.canonical_jid(&p.jid.to_non_ad_string());
                let _ = self
                    .store
                    .set_chat_pinned(&chat_jid, p.action.pinned.unwrap_or(false));
                self.bump_change("chats", Some(chat_jid));
            }
            Event::ArchiveUpdate(a) => {
                let chat_jid = self.store.canonical_jid(&a.jid.to_non_ad_string());
                let _ = self
                    .store
                    .set_chat_archived(&chat_jid, a.action.archived.unwrap_or(false));
                self.bump_change("chats", Some(chat_jid));
            }
            Event::MuteUpdate(m) => {
                let chat_jid = self.store.canonical_jid(&m.jid.to_non_ad_string());
                let _ = self
                    .store
                    .set_chat_muted(&chat_jid, m.action.muted.unwrap_or(false));
                self.bump_change("chats", Some(chat_jid));
            }
            Event::ContactUpdate(cu) => {
                let mut jid = cu.jid.to_non_ad_string();
                if let (Some(lid), Some(pn)) = (
                    cu.action.lid_jid.as_deref(),
                    cu.action.pn_jid.as_deref(),
                ) {
                    let lid_clean = normalize_existing_jid(lid);
                    let pn_clean = normalize_existing_jid(pn);
                    let _ = self.store.put_alias(&lid_clean, &pn_clean);
                    if jid == lid_clean && !pn_clean.is_empty() {
                        jid = pn_clean;
                    }
                } else {
                    jid = self.store.canonical_jid(&jid);
                }
                let name = cu
                    .action
                    .full_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        cu.action
                            .first_name
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                    });
                if let Some(full_name) = name {
                    let _ = self.store.put_full_name(&jid, full_name);
                    if !jid.ends_with("@g.us") {
                        let _ = self.store.set_chat_name(&jid, full_name);
                    }
                    self.bump_change("chats", Some(jid));
                }
            }
            Event::GroupUpdate(gu) => {
                let gjid = gu.group_jid.to_non_ad_string();
                if let Some(ref notify) = gu.notify {
                    if !notify.trim().is_empty() {
                        let _ = self.store.set_chat_name(&gjid, notify);
                        self.bump_change("chats", Some(gjid));
                    }
                }
            }
            Event::MarkChatAsReadUpdate(mr) => {
                let chat_jid = self.store.canonical_jid(&mr.jid.to_non_ad_string());
                if mr.action.read.unwrap_or(true) {
                    let _ = self.store.mark_chat_read(&chat_jid);
                } else {
                    let _ = self.store.set_chat_unread(&chat_jid, 1);
                }
                self.bump_change("chats", Some(chat_jid));
            }
            Event::DeleteChatUpdate(dc) => {
                let chat_jid = self.store.canonical_jid(&dc.jid.to_non_ad_string());
                let _ = self.store.delete_chat(&chat_jid);
                self.bump_change("chats", Some(chat_jid));
            }
            Event::LoggedOut(_) => {
                let _ = self.store.wipe_all();
                let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db"));
                let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db-wal"));
                let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db-shm"));
                self.typing_map
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clear();
                self.mutate_state("session", None, |s| {
                    s.phase = "logged_out".into();
                    s.account_jid = None;
                    s.push_name = None;
                    s.qr_code = None;
                    s.pair_code = None;
                    s.typing_entries.clear();
                    s.synced_chats = 0;
                    s.sync_progress = 0;
                });
            }
            Event::IncomingCall(call) => {
                use whatsapp_rust::wacore::types::call::CallAction;
                match &call.action {
                    CallAction::Offer {
                        call_id,
                        is_video,
                        caller_pn,
                        ..
                    } => {
                        // Skip stale already-ended offers replayed from the offline queue.
                        if call.call_ended {
                            return;
                        }
                        let raw_caller = caller_pn
                            .as_ref()
                            .map(|j| j.to_non_ad_string())
                            .unwrap_or_else(|| call.from.to_non_ad_string());
                        let caller_jid = self.store.canonical_jid(&raw_caller);
                        let caller_label = call
                            .notify
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(String::from)
                            .unwrap_or_else(|| self.resolve_sender_label(&caller_jid, false, None));
                        let is_video = *is_video;
                        let cid = call_id.clone();
                        #[cfg(feature = "voip")]
                        self.voip.set_incoming(call.as_ref().clone());
                        let ev_json = serde_json::json!({
                            "event": "incoming_call",
                            "call_id": cid,
                            "from": caller_jid,
                            "caller_name": caller_label,
                            "is_video": is_video,
                        });
                        self.api_server.publish_event(&ev_json.to_string());
                        let cfg = self.settings();
                        if !cfg.webhook_url.is_empty() {
                            dispatch_webhook_async(
                                cfg.webhook_url,
                                cfg.webhook_secret,
                                "incoming_call",
                                ev_json,
                            );
                        }
                        self.mutate_state("call", Some(caller_jid.clone()), |s| {
                            s.incoming_call_id = Some(cid);
                            s.incoming_call_from = Some(caller_label);
                            s.incoming_call_jid = Some(caller_jid);
                            s.incoming_call_is_video = is_video;
                        });
                    }
                    CallAction::Terminate { .. } | CallAction::Reject { .. } => {
                        #[cfg(feature = "voip")]
                        self.voip.mark_ended_remotely();
                        self.mutate_state("call", None, |s| {
                            s.incoming_call_id = None;
                            s.incoming_call_from = None;
                            s.incoming_call_jid = None;
                            s.incoming_call_is_video = false;
                        });
                    }
                    // Ignore follow-up signaling stanzas (`Transport`, `RelayLatency`,
                    // `PreAccept`, `Accept`, `VideoState`, `MuteV2`, etc.) so they never
                    // overwrite the stored `CallAction::Offer`.
                    _ => {}
                }
            }
            Event::MissedCall(_) | Event::CallEndedElsewhere(_) => {
                #[cfg(feature = "voip")]
                self.voip.mark_ended_remotely();
                self.mutate_state("call", None, |s| {
                    s.incoming_call_id = None;
                    s.incoming_call_from = None;
                    s.incoming_call_jid = None;
                    s.incoming_call_is_video = false;
                });
            }
            Event::ConnectFailure(cf) => {
                self.mutate_state("session", None, |s| {
                    if s.phase != "connected" {
                        s.phase = "error".into();
                        s.error_message = Some(format!("Koneksi WhatsApp gagal: {cf:?}"));
                    }
                });
            }
            _ => {}
        }
    }

    fn ingest_history_sync(&self, lazy: &LazyHistorySync) {
        let progress = lazy.progress().unwrap_or(50).clamp(0, 100) as i32;
        let mut stream = lazy.stream();
        let mut conv = wa::Conversation::default();
        let mut added_chats: i64 = 0;

        while let Ok(true) = stream.next_conversation_into(&mut conv) {
            if self.ingest_history_conversation(&conv) {
                added_chats += 1;
            }
        }

        if let Ok(rem) = stream.remainder() {
            for mapping in &rem.phone_number_to_lid_mappings {
                if let (Some(lid), Some(pn)) = (mapping.lid_jid.as_deref(), mapping.pn_jid.as_deref()) {
                    let _ = self
                        .store
                        .put_alias(&normalize_existing_jid(lid), &normalize_existing_jid(pn));
                }
            }
            for pn_entry in &rem.pushnames {
                if let (Some(id), Some(name)) = (pn_entry.id.as_deref(), pn_entry.pushname.as_deref()) {
                    let canon = self.store.canonical_jid(&normalize_existing_jid(id));
                    let _ = self.store.put_push_name(&canon, name);
                }
            }
            // Refresh UI once LID aliases & pushnames from history remainder are stored
            if !rem.phone_number_to_lid_mappings.is_empty() || !rem.pushnames.is_empty() {
                self.bump_change("chats", None);
            }
        }

        // Keep WAL compact on disk right after history chunks land!
        self.store.checkpoint_wal();

        let total_chats = self
            .store
            .list_chats()
            .map(|c| c.len() as i64)
            .unwrap_or(added_chats);
        self.mutate_state("chats", None, |s| {
            s.sync_progress = s.sync_progress.max(progress);
            s.synced_chats = total_chats;
            if s.phase == "syncing" && (progress >= 95 || total_chats > 0) {
                s.phase = "connected".into();
            }
        });
    }

    fn ingest_history_conversation(&self, conv: &wa::Conversation) -> bool {
        let raw_id = normalize_existing_jid(&conv.id);
        if raw_id.is_empty()
            || raw_id == "status@broadcast"
            || raw_id.ends_with("@broadcast")
            || raw_id.ends_with("@newsletter")
        {
            return false;
        }

        if let (Some(lid), Some(pn)) = (conv.lid_jid.as_deref(), conv.pn_jid.as_deref()) {
            let _ = self
                .store
                .put_alias(&normalize_existing_jid(lid), &normalize_existing_jid(pn));
        } else if raw_id.ends_with("@lid") {
            if let Some(pn) = conv.pn_jid.as_deref() {
                let _ = self.store.put_alias(&raw_id, &normalize_existing_jid(pn));
            }
        }

        let chat_jid = self.store.canonical_jid(&raw_id);
        let is_group = chat_jid.ends_with("@g.us");
        let title = conv
            .name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| conv.display_name.as_deref().filter(|s| !s.trim().is_empty()));

        if !is_group {
            if let Some(t) = title {
                let _ = self.store.put_full_name(&chat_jid, t);
            }
        }

        let conv_ts = conv
            .last_msg_timestamp
            .or(conv.conversation_timestamp)
            .map(ts_to_ms)
            .unwrap_or(0);
        let unread = conv.unread_count.map(|u| u as i64);
        let archived = conv.archived;
        let pinned = conv.pinned.map(|p| p > 0);

        let _ = self
            .store
            .upsert_chat(&chat_jid, title, is_group, unread, conv_ts, archived, pinned);
        if let Some(mute_end) = conv.mute_end_time {
            if mute_end > 0 {
                let _ = self.store.set_chat_muted(&chat_jid, true);
            }
        }

        for item in &conv.messages {
            let Some(web_msg) = item.message.as_option() else {
                continue;
            };
            self.ingest_web_message_info(&chat_jid, is_group, web_msg);
        }
        true
    }

    fn ingest_web_message_info(&self, chat_jid: &str, is_group: bool, web_msg: &wa::WebMessageInfo) {
        let Some(key) = web_msg.key.as_option() else {
            return;
        };
        let Some(msg_id) = key.id.as_deref().filter(|s| !s.is_empty()) else {
            return;
        };
        let from_me = key.from_me.unwrap_or(false);
        let raw_sender = if from_me {
            self.snapshot().account_jid.unwrap_or_default()
        } else if is_group {
            web_msg
                .participant
                .as_deref()
                .or(key.participant.as_deref())
                .map(normalize_existing_jid)
                .unwrap_or_else(|| chat_jid.to_string())
        } else {
            chat_jid.to_string()
        };
        let sender_jid = self.store.canonical_jid(&raw_sender);

        if let Some(push) = web_msg.push_name.as_deref().filter(|s| !s.trim().is_empty()) {
            if !from_me && !sender_jid.is_empty() {
                let _ = self.store.put_push_name(&sender_jid, push);
            }
        }

        let ts_ms = web_msg
            .message_timestamp
            .map(ts_to_ms)
            .filter(|&t| t > 0)
            .unwrap_or_else(now_ms);

        if web_msg.message_stub_type == Some(wa::web_message_info::StubType::REVOKE) {
            let _ = self.store.insert_message(&NewWaMessage {
                id: msg_id.to_string(),
                chat_jid: chat_jid.to_string(),
                sender_jid: sender_jid.clone(),
                sender_name: self.resolve_sender_label(&sender_jid, from_me, web_msg.push_name.as_deref()),
                is_from_me: from_me,
                body_text: "🚫 Pesan ini telah dihapus".into(),
                timestamp: ts_ms,
                status: map_web_status(web_msg.status, from_me),
                ..Default::default()
            });
            return;
        }

        let Some(proto_msg) = web_msg.message.as_option() else {
            return;
        };

        let Some(extracted) = extract_display_content(proto_msg, &self.store) else {
            return;
        };

        if let Some((target_id, emoji)) = extracted.reaction {
            let sender_key = if from_me { "me" } else { &sender_jid };
            let _ = self
                .store
                .apply_reaction(chat_jid, &target_id, sender_key, &emoji);
            return;
        }

        if let Some((target_id, new_body, is_edit, clear_media)) = extracted.protocol_override {
            let keep_vault = self.settings().anti_delete_enabled;
            let _ = self.store.update_message_body_with_vault(
                chat_jid,
                &target_id,
                &new_body,
                is_edit,
                clear_media,
                keep_vault,
            );
            return;
        }

        let _ = self.store.insert_message(&NewWaMessage {
            id: msg_id.to_string(),
            chat_jid: chat_jid.to_string(),
            sender_jid: sender_jid.clone(),
            sender_name: self.resolve_sender_label(&sender_jid, from_me, web_msg.push_name.as_deref()),
            is_from_me: from_me,
            body_text: extracted.body_text,
            timestamp: ts_ms,
            status: map_web_status(web_msg.status, from_me),
            media_kind: extracted.media_kind,
            media_mime: extracted.media_mime,
            media_file_name: extracted.media_file_name,
            media_size: extracted.media_size,
            media_proto: extracted.media_proto,
            quoted_id: extracted.quoted_id,
            quoted_sender: extracted.quoted_sender,
            quoted_text: extracted.quoted_text,
        });
    }

    fn ingest_live_message(
        self: &Arc<Self>,
        item: &InboundMessage,
        client: &Arc<Client>,
    ) -> Option<String> {
        let info = &item.info;
        if info.is_status_stanza {
            return None;
        }
        let raw_chat = info.source.chat.to_non_ad_string();
        if raw_chat == "status@broadcast"
            || raw_chat.ends_with("@broadcast")
            || raw_chat.ends_with("@newsletter")
        {
            return None;
        }

        if let Some(ref alt) = info.source.sender_alt {
            let a = info.source.sender.to_non_ad_string();
            let b = alt.to_non_ad_string();
            record_pair_if_lid_pn(&self.store, &a, &b);
        }
        if let Some(ref r_alt) = info.source.recipient_alt {
            let b = r_alt.to_non_ad_string();
            record_pair_if_lid_pn(&self.store, &raw_chat, &b);
            if let Some(ref r) = info.source.recipient {
                record_pair_if_lid_pn(&self.store, &r.to_non_ad_string(), &b);
            }
        }

        let chat_jid = self.store.canonical_jid(&raw_chat);
        let is_group = info.source.is_group || chat_jid.ends_with("@g.us");
        let from_me = info.source.is_from_me;
        let sender_jid = self
            .store
            .canonical_jid(&info.source.sender.to_non_ad_string());

        let push = info.push_name.as_str();
        if !from_me && !push.trim().is_empty() {
            let _ = self.store.put_push_name(&sender_jid, push);
        }

        let extracted = extract_display_content(&item.message, &self.store)?;

        if let Some((target_id, emoji)) = extracted.reaction {
            let sender_key = if from_me { "me" } else { &sender_jid };
            if self
                .store
                .apply_reaction(&chat_jid, &target_id, sender_key, &emoji)
                .unwrap_or(false)
            {
                return Some(chat_jid);
            }
            return None;
        }

        if let Some((target_id, new_body, is_edit, clear_media)) = extracted.protocol_override {
            let keep_vault = self.settings().anti_delete_enabled;
            if self
                .store
                .update_message_body_with_vault(
                    &chat_jid,
                    &target_id,
                    &new_body,
                    is_edit,
                    clear_media,
                    keep_vault,
                )
                .unwrap_or(false)
            {
                return Some(chat_jid);
            }
            return None;
        }

        // Clear typing indicator for this chat once a real message arrives
        {
            let mut map = self.typing_map.lock().unwrap_or_else(|p| p.into_inner());
            if map.remove(&chat_jid).is_some() {
                let entries = map.iter().map(|(k, v)| format!("{k}|{v}")).collect();
                if let Ok(mut guard) = self.state.lock() {
                    guard.typing_entries = entries;
                }
            }
        }

        let ts_ms = info.timestamp.as_millis().max(1);
        let _ = self
            .store
            .upsert_chat(&chat_jid, None, is_group, None, ts_ms, None, None);

        if is_group && self.store.chat_needs_name(&chat_jid) {
            self.spawn_group_metadata_fetch(&chat_jid, client);
        }

        let sender_label = self.resolve_sender_label(
            &sender_jid,
            from_me,
            (!push.trim().is_empty()).then_some(push),
        );
        let body_for_hook = extracted.body_text.clone();
        let inserted = self
            .store
            .insert_message(&NewWaMessage {
                id: info.id.to_string(),
                chat_jid: chat_jid.clone(),
                sender_jid,
                sender_name: sender_label,
                is_from_me: from_me,
                body_text: extracted.body_text,
                timestamp: ts_ms,
                status: if from_me { "sent".into() } else { "received".into() },
                media_kind: extracted.media_kind,
                media_mime: extracted.media_mime,
                media_file_name: extracted.media_file_name,
                media_size: extracted.media_size,
                media_proto: extracted.media_proto,
                quoted_id: extracted.quoted_id,
                quoted_sender: extracted.quoted_sender,
                quoted_text: extracted.quoted_text,
            })
            .unwrap_or(false);

        if inserted && !from_me {
            let _ = self.store.increment_unread(&chat_jid);
            // Offline Promise & Task Auto-Radar (< 0.1 ms, zero AI model, zero network)
            if let Some(hint) = detect_promise_hint(&body_for_hook) {
                let _ = self.store.add_promise(
                    &uuid::Uuid::new_v4().to_string(),
                    &chat_jid,
                    Some(info.id.as_str()),
                    &body_for_hook,
                    hint,
                );
            }
            if !self.store.is_chat_locked(&chat_jid) {
                let data = serde_json::json!({
                    "id": info.id.to_string(),
                    "chat_jid": chat_jid,
                    "sender_name": self.resolve_sender_label(&self.store.canonical_jid(&info.source.sender.to_non_ad_string()), false, (!push.trim().is_empty()).then_some(push)),
                    "is_group": is_group,
                    "body_text": body_for_hook,
                    "timestamp": ts_ms,
                });
                let envelope = serde_json::json!({ "event": "message", "data": data });
                self.api_server.publish_event(&envelope.to_string());
                let cfg = self.settings();
                if !cfg.webhook_url.is_empty() {
                    dispatch_webhook_async(cfg.webhook_url, cfg.webhook_secret, "message", data);
                }
            }
        }
        inserted.then_some(chat_jid)
    }

    fn spawn_group_metadata_fetch(self: &Arc<Self>, group_jid: &str, client: &Arc<Client>) {
        {
            let mut set = self
                .group_fetch_inflight
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if !set.insert(group_jid.to_string()) {
                return;
            }
        }
        let Ok(parsed_jid) = group_jid.parse::<Jid>() else {
            return;
        };
        let eng = Arc::clone(self);
        let gjid_str = group_jid.to_string();
        let cli = Arc::clone(client);
        tokio::spawn(async move {
            if let Ok(meta) = cli.groups().fetch_metadata(&parsed_jid).await {
                if let Some(subj) = meta.subject.as_deref().filter(|s| !s.trim().is_empty()) {
                    let _ = eng.store.set_chat_name(&gjid_str, subj);
                    eng.bump_change("chats", Some(gjid_str.clone()));
                }
            }
            eng.group_fetch_inflight
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&gjid_str);
        });
    }

    fn resolve_sender_label(&self, sender_jid: &str, from_me: bool, push_hint: Option<&str>) -> String {
        if from_me {
            return "Anda".into();
        }
        self.store
            .display_name_for(sender_jid)
            .or_else(|| push_hint.map(str::trim).filter(|s| !s.is_empty()).map(String::from))
            .unwrap_or_else(|| fallback_title(sender_jid, false))
    }

    async fn active_client(&self) -> Result<Arc<Client>, KilatError> {
        let slot = self.bot_slot.lock().await;
        let active = slot.as_ref().ok_or_else(|| KilatError::NetworkError {
            detail: "Sesi WhatsApp belum aktif".into(),
        })?;
        Ok(Arc::clone(&active.client))
    }

    // ---------------------------------------------------------------- Actions

    pub fn list_chats(&self) -> Result<Vec<WaChat>, KilatError> {
        self.store.list_chats()
    }

    pub fn list_messages(
        &self,
        chat_jid: &str,
        limit: u32,
        before_ts: Option<i64>,
    ) -> Result<Vec<WaMessage>, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        self.store.list_messages(&canon, limit, before_ts)
    }

    pub fn search_messages(&self, query: &str, limit: u32) -> Result<Vec<WaSearchHit>, KilatError> {
        self.store.search(query, limit)
    }

    pub fn checkpoint_storage(&self) {
        self.store.checkpoint_wal();
    }

    pub fn ensure_chat(&self, phone_or_jid: &str) -> Result<WaChat, KilatError> {
        let target_jid = parse_target_jid(phone_or_jid)?;
        let jid_str = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let is_group = jid_str.ends_with("@g.us");
        self.store
            .upsert_chat(&jid_str, None, is_group, None, now_ms(), Some(false), None)?;
        let chats = self.store.list_chats()?;
        chats
            .into_iter()
            .find(|c| c.jid == jid_str)
            .ok_or_else(|| KilatError::ValidationError {
                detail: "Gagal membuka percakapan".into(),
            })
    }

    pub async fn send_text(&self, chat_or_phone: &str, body_text: &str) -> Result<WaMessage, KilatError> {
        self.send_text_inner(chat_or_phone, body_text, None, None, None)
            .await
    }

    pub async fn send_reply(
        &self,
        chat_or_phone: &str,
        body_text: &str,
        quoted_id: &str,
        quoted_sender_jid: &str,
        quoted_text: &str,
    ) -> Result<WaMessage, KilatError> {
        self.send_text_inner(
            chat_or_phone,
            body_text,
            Some(quoted_id.to_string()),
            Some(quoted_sender_jid.to_string()),
            Some(quoted_text.to_string()),
        )
        .await
    }

    async fn send_text_inner(
        &self,
        chat_or_phone: &str,
        body_text: &str,
        quoted_id: Option<String>,
        quoted_sender_jid: Option<String>,
        quoted_text: Option<String>,
    ) -> Result<WaMessage, KilatError> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "Pesan tidak boleh kosong".into(),
            });
        }
        let target_jid = parse_target_jid(chat_or_phone)?;
        let chat_jid = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let is_group = chat_jid.ends_with("@g.us");

        let client = self.active_client().await?;
        let sent = if let Some(ref qid) = quoted_id {
            let mut ctx = wa::ContextInfo::default();
            ctx.stanza_id = Some(qid.clone());
            if let Some(ref qsender) = quoted_sender_jid {
                if !qsender.trim().is_empty() {
                    ctx.participant = Some(qsender.clone());
                }
            }
            if let Some(ref qtxt) = quoted_text {
                ctx.quoted_message = MessageField::some(wa::Message::text(qtxt.clone()));
            }
            let mut ext = wa::message::ExtendedTextMessage::default();
            ext.text = Some(trimmed.to_string());
            ext.context_info = MessageField::some(ctx);
            let mut msg = wa::Message::default();
            msg.extended_text_message = MessageField::some(ext);
            client.send_message(target_jid, msg).await
        } else {
            client.send_text(target_jid, trimmed.to_string()).await
        }
        .map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal mengirim pesan WhatsApp: {e}"),
        })?;

        let ts = now_ms();
        let own_jid = self.snapshot().account_jid.unwrap_or_default();
        self.store
            .upsert_chat(&chat_jid, None, is_group, None, ts, Some(false), None)?;
        let msg_id = sent.message_id.to_string();
        let quoted_sender_label = quoted_sender_jid.as_deref().map(|sj| {
            if sj == own_jid || sj == "me" {
                "Anda".into()
            } else {
                self.resolve_sender_label(sj, false, None)
            }
        });
        self.store.insert_message(&NewWaMessage {
            id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            sender_jid: own_jid,
            sender_name: "Anda".into(),
            is_from_me: true,
            body_text: trimmed.to_string(),
            timestamp: ts,
            status: "sent".into(),
            quoted_id,
            quoted_sender: quoted_sender_label,
            quoted_text,
            ..Default::default()
        })?;
        self.bump_change("messages", Some(chat_jid.clone()));

        self.store
            .get_message(&chat_jid, &msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "sent message missing from local store".into(),
            })
    }

    pub async fn send_reaction(
        &self,
        chat_jid: &str,
        message_id: &str,
        sender_jid: &str,
        target_from_me: bool,
        emoji: &str,
    ) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let is_group = canon.ends_with("@g.us");

        let mut key = wa::MessageKey::default();
        key.remote_jid = Some(target_jid.to_string());
        key.id = Some(message_id.to_string());
        key.from_me = Some(target_from_me);
        if is_group && !target_from_me && !sender_jid.trim().is_empty() {
            key.participant = Some(sender_jid.to_string());
        }

        let client = self.active_client().await?;
        client
            .send_reaction_raw(target_jid, key, emoji.trim())
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengirim reaksi: {e}"),
            })?;

        let _ = self.store.apply_reaction(&canon, message_id, "me", emoji.trim());
        self.bump_change("messages", Some(canon));
        Ok(())
    }

    pub async fn edit_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        new_text: &str,
    ) -> Result<(), KilatError> {
        let trimmed = new_text.trim();
        if trimmed.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "Teks edit tidak boleh kosong".into(),
            });
        }
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let client = self.active_client().await?;

        let parsed_msg_id = MessageId::new(message_id).map_err(|e| KilatError::ValidationError {
            detail: format!("ID pesan tidak valid: {e}"),
        })?;
        let msg_ref = MessageRef::new(&target_jid, parsed_msg_id, None, true).map_err(|e| {
            KilatError::ValidationError {
                detail: format!("Referensi pesan tidak valid: {e}"),
            }
        })?;
        client
            .edit_message(EditRequest::new(msg_ref, wa::Message::text(trimmed.to_string())))
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengedit pesan: {e}"),
            })?;

        let _ = self
            .store
            .update_message_body(&canon, message_id, trimmed, true, false);
        self.bump_change("messages", Some(canon));
        Ok(())
    }

    pub async fn revoke_message(&self, chat_jid: &str, message_id: &str) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let client = self.active_client().await?;

        client
            .revoke_message_raw(target_jid, message_id.to_string(), RevokeType::Sender)
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal menghapus pesan untuk semua orang: {e}"),
            })?;

        let _ = self.store.update_message_body(
            &canon,
            message_id,
            "🚫 Pesan ini telah dihapus",
            false,
            true,
        );
        self.bump_change("messages", Some(canon));
        Ok(())
    }

    pub async fn set_chat_pinned(&self, chat_jid: &str, pinned: bool) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        // Always persist pin locally FIRST so pinning works instantaneously even offline
        // or when WhatsApp mobile enforces its 3-pin app-state limit.
        self.store.set_chat_pinned(&canon, pinned)?;
        self.bump_change("chats", Some(canon));
        if let Ok(client) = self.active_client().await {
            let _ = if pinned {
                client.chat_actions().pin_chat(&target_jid).await
            } else {
                client.chat_actions().unpin_chat(&target_jid).await
            };
        }
        Ok(())
    }

    pub async fn set_chat_archived(&self, chat_jid: &str, archived: bool) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        self.store.set_chat_archived(&canon, archived)?;
        self.bump_change("chats", Some(canon));
        if let Ok(client) = self.active_client().await {
            let _ = if archived {
                client.chat_actions().archive_chat(&target_jid, None).await
            } else {
                client.chat_actions().unarchive_chat(&target_jid, None).await
            };
        }
        Ok(())
    }

    pub async fn set_chat_muted(&self, chat_jid: &str, muted: bool) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        self.store.set_chat_muted(&canon, muted)?;
        self.bump_change("chats", Some(canon));
        if let Ok(client) = self.active_client().await {
            let _ = if muted {
                client.chat_actions().mute_chat(&target_jid).await
            } else {
                client.chat_actions().unmute_chat(&target_jid).await
            };
        }
        Ok(())
    }

    pub async fn set_chat_unread(&self, chat_jid: &str, unread: bool) -> Result<(), KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let canon = self.store.canonical_jid(&target_jid.to_non_ad_string());
        if !unread {
            let _ = self.mark_chat_read(&canon).await?;
            return Ok(());
        }
        if let Ok(client) = self.active_client().await {
            let _ = client
                .chat_actions()
                .mark_chat_as_read(&target_jid, false, None)
                .await;
        }
        self.store.set_chat_unread(&canon, 1)?;
        self.bump_change("chats", Some(canon));
        Ok(())
    }

    /// Lazily fetches a small preview profile picture URL for one visible chat/contact.
    pub async fn fetch_profile_picture_url(&self, chat_jid: &str) -> Result<Option<String>, KilatError> {
        let target_jid = parse_target_jid(chat_jid)?;
        let client = self.active_client().await?;
        let target = if target_jid.is_group() {
            ProfilePictureTarget::Group(&target_jid)
        } else {
            ProfilePictureTarget::Contact(&target_jid)
        };
        let req = ProfilePictureRequest::new(target, ProfilePictureType::Preview)
            .timeout(Some(Duration::from_secs(6)));
        match client.pictures().lookup(req).await {
            Ok(outcome) => Ok(outcome.into_found().map(|p| p.url)),
            Err(_) => Ok(None),
        }
    }

    pub async fn send_media(
        &self,
        chat_or_phone: &str,
        file_name: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        caption: &str,
    ) -> Result<WaMessage, KilatError> {
        if bytes.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "File lampiran kosong".into(),
            });
        }
        if bytes.len() > MAX_WA_MEDIA_BYTES {
            return Err(KilatError::ValidationError {
                detail: "Ukuran file melebihi batas 50 MB".into(),
            });
        }

        let clean_name = sanitize_attachment_filename(file_name);
        let clean_mime = if mime_type.trim().is_empty() {
            "application/octet-stream".to_string()
        } else {
            mime_type.trim().to_string()
        };
        let caption_opt = {
            let c = caption.trim();
            (!c.is_empty()).then(|| c.to_string())
        };

        let (media_type, kind_str) = if clean_mime.starts_with("image/") {
            (MediaType::Image, "image")
        } else if clean_mime.starts_with("video/") {
            (MediaType::Video, "video")
        } else if clean_mime.starts_with("audio/") {
            (MediaType::Audio, "audio")
        } else {
            (MediaType::Document, "document")
        };

        let target_jid = parse_target_jid(chat_or_phone)?;
        let chat_jid = self.store.canonical_jid(&target_jid.to_non_ad_string());
        let is_group = chat_jid.ends_with("@g.us");
        let byte_len = bytes.len() as i64;
        let cached_bytes = bytes.clone();

        let client = self.active_client().await?;
        let uploaded = client
            .upload(bytes, media_type, UploadOptions::new())
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengunggah media ke WhatsApp: {e}"),
            })?;

        let mut wa_msg = wa::Message::default();
        match kind_str {
            "image" => {
                let mut img = wa::message::ImageMessage::default();
                img.url = Some(uploaded.url);
                img.direct_path = Some(uploaded.direct_path);
                img.media_key = Some(uploaded.media_key.to_vec());
                img.file_enc_sha256 = Some(uploaded.file_enc_sha256.to_vec());
                img.file_sha256 = Some(uploaded.file_sha256.to_vec());
                img.file_length = Some(uploaded.file_length);
                img.media_key_timestamp = Some(uploaded.media_key_timestamp);
                img.mimetype = Some(clean_mime.clone());
                img.caption = caption_opt.clone();
                wa_msg.image_message = MessageField::some(img);
            }
            "video" => {
                let mut vid = wa::message::VideoMessage::default();
                vid.url = Some(uploaded.url);
                vid.direct_path = Some(uploaded.direct_path);
                vid.media_key = Some(uploaded.media_key.to_vec());
                vid.file_enc_sha256 = Some(uploaded.file_enc_sha256.to_vec());
                vid.file_sha256 = Some(uploaded.file_sha256.to_vec());
                vid.file_length = Some(uploaded.file_length);
                vid.media_key_timestamp = Some(uploaded.media_key_timestamp);
                vid.mimetype = Some(clean_mime.clone());
                vid.caption = caption_opt.clone();
                wa_msg.video_message = MessageField::some(vid);
            }
            "audio" => {
                let mut aud = wa::message::AudioMessage::default();
                aud.url = Some(uploaded.url);
                aud.direct_path = Some(uploaded.direct_path);
                aud.media_key = Some(uploaded.media_key.to_vec());
                aud.file_enc_sha256 = Some(uploaded.file_enc_sha256.to_vec());
                aud.file_sha256 = Some(uploaded.file_sha256.to_vec());
                aud.file_length = Some(uploaded.file_length);
                aud.media_key_timestamp = Some(uploaded.media_key_timestamp);
                aud.mimetype = Some(clean_mime.clone());
                wa_msg.audio_message = MessageField::some(aud);
            }
            _ => {
                let mut doc = wa::message::DocumentMessage::default();
                doc.url = Some(uploaded.url);
                doc.direct_path = Some(uploaded.direct_path);
                doc.media_key = Some(uploaded.media_key.to_vec());
                doc.file_enc_sha256 = Some(uploaded.file_enc_sha256.to_vec());
                doc.file_sha256 = Some(uploaded.file_sha256.to_vec());
                doc.file_length = Some(uploaded.file_length);
                doc.media_key_timestamp = Some(uploaded.media_key_timestamp);
                doc.mimetype = Some(clean_mime.clone());
                doc.file_name = Some(clean_name.clone());
                doc.title = Some(clean_name.clone());
                doc.caption = caption_opt.clone();
                wa_msg.document_message = MessageField::some(doc);
            }
        }

        let proto_bytes = wa_msg.encode_to_vec();
        let sent = client
            .send_message(target_jid, wa_msg)
            .await
            .map_err(|e| KilatError::NetworkError {
                detail: format!("Gagal mengirim media WhatsApp: {e}"),
            })?;

        let ts = now_ms();
        let display_body = caption_opt.unwrap_or_else(|| default_media_label(kind_str, &clean_name));
        let own_jid = self.snapshot().account_jid.unwrap_or_default();
        self.store
            .upsert_chat(&chat_jid, None, is_group, None, ts, Some(false), None)?;
        let msg_id = sent.message_id.to_string();
        self.store.insert_message(&NewWaMessage {
            id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            sender_jid: own_jid,
            sender_name: "Anda".into(),
            is_from_me: true,
            body_text: display_body,
            timestamp: ts,
            status: "sent".into(),
            media_kind: Some(kind_str.into()),
            media_mime: Some(clean_mime),
            media_file_name: Some(clean_name),
            media_size: byte_len,
            media_proto: Some(proto_bytes),
            ..Default::default()
        })?;
        // Persist sent image/video/file in the local AES-256-GCM media cache so it is
        // immediately available in Shared Media and included in Google Drive E2EE backups.
        crate::gdrive_backup::save_cached_media(
            &self.data_dir,
            &self.master_key,
            &chat_jid,
            &msg_id,
            &cached_bytes,
        );
        self.bump_change("messages", Some(chat_jid.clone()));

        self.store
            .get_message(&chat_jid, &msg_id)?
            .ok_or_else(|| KilatError::StorageError {
                detail: "sent media missing from local store".into(),
            })
    }

    pub async fn download_media(&self, chat_jid: &str, message_id: &str) -> Result<Vec<u8>, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        // 1. Check local AES-256-GCM encrypted media cache first (instant, offline, never expires!)
        if let Some(cached) =
            crate::gdrive_backup::load_cached_media(&self.data_dir, &self.master_key, &canon, message_id)
        {
            return Ok(cached);
        }

        let raw_proto = self
            .store
            .media_proto(&canon, message_id)?
            .ok_or_else(|| KilatError::ValidationError {
                detail: "Data media tidak tersedia untuk pesan ini".into(),
            })?;
        let decoded = wa::Message::decode_from_slice(&raw_proto).map_err(|e| {
            KilatError::StorageError {
                detail: format!("corrupt media metadata: {e}"),
            }
        })?;
        let base = decoded.get_base_message();
        let client = self.active_client().await?;
        let limits = DownloadLimits::new(60 * 1024 * 1024, (MAX_WA_MEDIA_BYTES as u64) + 1024);

        let result = if let Some(img) = base.image_message.as_option() {
            client.download(img, limits).await
        } else if let Some(doc) = base.document_message.as_option() {
            client.download(doc, limits).await
        } else if let Some(vid) = base.video_message.as_option() {
            client.download(vid, limits).await
        } else if let Some(ptv) = base.ptv_message.as_option() {
            client.download(ptv, limits).await
        } else if let Some(aud) = base.audio_message.as_option() {
            client.download(aud, limits).await
        } else if let Some(stk) = base.sticker_message.as_option() {
            client.download(stk, limits).await
        } else {
            return Err(KilatError::ValidationError {
                detail: "Tipe media belum didukung untuk diunduh".into(),
            });
        };

        let bytes = result.map_err(|e| KilatError::NetworkError {
            detail: format!("Gagal mengunduh media dari WhatsApp CDN: {e}"),
        })?;
        // 2. Persist encrypted copy locally so shared media never disappears even if CDN expires
        crate::gdrive_backup::save_cached_media(
            &self.data_dir,
            &self.master_key,
            &canon,
            message_id,
            &bytes,
        );
        Ok(bytes)
    }

    pub fn get_media_cache_stats(&self) -> crate::gdrive_backup::MediaCacheStats {
        crate::gdrive_backup::media_cache_stats(&self.data_dir)
    }

    pub fn clear_media_cache(&self) -> Result<(), KilatError> {
        crate::gdrive_backup::clear_media_cache(&self.data_dir)
    }

    pub fn get_gdrive_status(&self) -> crate::gdrive_backup::GDriveBackupStatus {
        let client_id = self.store.get_setting("gdrive_client_id").unwrap_or_default();
        let refresh = self.store.get_setting("gdrive_refresh_token").unwrap_or_default();
        let account_email = self.store.get_setting("gdrive_email").unwrap_or_default();
        let last_backup_at_ms = self
            .store
            .get_setting("gdrive_last_backup_ms")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let last_backup_size = self
            .store
            .get_setting("gdrive_last_backup_size")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        crate::gdrive_backup::GDriveBackupStatus {
            configured: !client_id.trim().is_empty(),
            connected: !client_id.trim().is_empty() && !refresh.trim().is_empty(),
            client_id,
            account_email,
            last_backup_at_ms,
            last_backup_size,
        }
    }

    pub fn configure_gdrive_oauth(
        &self,
        client_id: &str,
        client_secret: &str,
    ) -> Result<(), KilatError> {
        self.store.set_setting("gdrive_client_id", client_id.trim())?;
        self.store
            .set_setting("gdrive_client_secret", client_secret.trim())?;
        Ok(())
    }

    pub fn connect_gdrive_oauth(&self) -> Result<crate::gdrive_backup::GDriveBackupStatus, KilatError> {
        let client_id = self.store.get_setting("gdrive_client_id").unwrap_or_default();
        let client_secret = self
            .store
            .get_setting("gdrive_client_secret")
            .unwrap_or_default();
        let res = crate::gdrive_backup::run_gdrive_oauth_loopback(&client_id, &client_secret)?;
        self.store
            .set_setting("gdrive_refresh_token", &res.refresh_token)?;
        self.store.set_setting("gdrive_email", &res.account_email)?;
        Ok(self.get_gdrive_status())
    }

    pub fn disconnect_gdrive(&self) -> Result<(), KilatError> {
        self.store.set_setting("gdrive_refresh_token", "")?;
        self.store.set_setting("gdrive_email", "")?;
        Ok(())
    }

    pub fn backup_to_gdrive(
        &self,
        password: &str,
    ) -> Result<crate::gdrive_backup::GDriveBackupStatus, KilatError> {
        let client_id = self.store.get_setting("gdrive_client_id").unwrap_or_default();
        let client_secret = self
            .store
            .get_setting("gdrive_client_secret")
            .unwrap_or_default();
        let refresh = self
            .store
            .get_setting("gdrive_refresh_token")
            .unwrap_or_default();

        self.store.checkpoint_wal();
        let mut files = std::collections::BTreeMap::new();
        for name in ["wa_messages.db", "wa_signal.db"] {
            let p = self.data_dir.join(name);
            if let Ok(bytes) = std::fs::read(&p) {
                files.insert(name.to_string(), bytes);
            }
        }
        // Include locally cached/sent AES-256-GCM media files (newest first, up to 200 MB cap)
        let cache_dir = self.data_dir.join("media_cache");
        if let Ok(entries) = std::fs::read_dir(&cache_dir) {
            let mut media_entries: Vec<(String, std::path::PathBuf, std::time::SystemTime)> =
                entries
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
            const MAX_BACKUP_MEDIA_BYTES: usize = 200 * 1024 * 1024;
            for (fname, path, _) in media_entries {
                if let Ok(bytes) = std::fs::read(&path) {
                    if media_total.saturating_add(bytes.len()) > MAX_BACKUP_MEDIA_BYTES {
                        continue;
                    }
                    media_total = media_total.saturating_add(bytes.len());
                    files.insert(format!("media_cache/{fname}"), bytes);
                }
            }
        }
        if files.is_empty() {
            return Err(KilatError::ValidationError {
                detail: "Belum ada database lokal untuk dibackup.".into(),
            });
        }
        let archive = crate::gdrive_backup::pack_and_encrypt_backup(&files, password)?;
        crate::gdrive_backup::upload_backup_to_gdrive(
            &client_id,
            &client_secret,
            &refresh,
            &archive,
        )?;
        let now = crate::wa_store::now_ms();
        self.store
            .set_setting("gdrive_last_backup_ms", &now.to_string())?;
        self.store
            .set_setting("gdrive_last_backup_size", &archive.len().to_string())?;
        Ok(self.get_gdrive_status())
    }

    pub fn restore_from_gdrive(&self, password: &str) -> Result<String, KilatError> {
        let client_id = self.store.get_setting("gdrive_client_id").unwrap_or_default();
        let client_secret = self
            .store
            .get_setting("gdrive_client_secret")
            .unwrap_or_default();
        let refresh = self
            .store
            .get_setting("gdrive_refresh_token")
            .unwrap_or_default();

        let archive =
            crate::gdrive_backup::download_backup_from_gdrive(&client_id, &client_secret, &refresh)?;
        let files = crate::gdrive_backup::decrypt_and_unpack_backup(&archive, password)?;
        let mut restored_db = 0usize;
        for name in ["wa_messages.db", "wa_signal.db"] {
            if let Some(bytes) = files.get(name) {
                let dest = self.data_dir.join(name);
                let tmp = self.data_dir.join(format!("{name}.restore"));
                std::fs::write(&tmp, bytes).map_err(|e| KilatError::StorageError {
                    detail: format!("gagal menulis restore {name}: {e}"),
                })?;
                let _ = std::fs::remove_file(self.data_dir.join(format!("{name}-wal")));
                let _ = std::fs::remove_file(self.data_dir.join(format!("{name}-shm")));
                std::fs::rename(&tmp, &dest).map_err(|e| KilatError::StorageError {
                    detail: format!("gagal mengganti {name}: {e}"),
                })?;
                restored_db += 1;
            }
        }
        let mut restored_media = 0usize;
        let cache_dir = self.data_dir.join("media_cache");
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
            "Berhasil memulihkan {restored_db} database & {restored_media} media terenkripsi dari Google Drive. Silakan buka ulang Kilat."
        ))
    }

    pub async fn mark_chat_read(&self, chat_jid: &str) -> Result<u32, KilatError> {
        let canon = self.store.canonical_jid(chat_jid);
        let pending = self.store.mark_chat_read(&canon)?;
        if pending.is_empty() {
            return Ok(0);
        }
        let count = pending.len() as u32;
        self.bump_change("chats", Some(canon.clone()));

        // Ghost Mode: clear local unread counter ONLY — never send blue-tick receipt to WhatsApp!
        if self.settings().ghost_mode {
            return Ok(count);
        }

        if let (Ok(client), Ok(parsed_chat)) = (self.active_client().await, canon.parse::<Jid>()) {
            let is_group = canon.ends_with("@g.us");
            if is_group {
                for (msg_id, sender_str) in &pending {
                    let sender_jid = sender_str.parse::<Jid>().ok();
                    let ids = [msg_id.as_str()];
                    let _ = client
                        .mark_as_read(&parsed_chat, sender_jid.as_ref(), &ids)
                        .await;
                }
            } else {
                let id_refs: Vec<&str> = pending.iter().map(|(id, _)| id.as_str()).collect();
                let _ = client.mark_as_read(&parsed_chat, None, &id_refs).await;
            }
        }
        Ok(count)
    }

    pub async fn logout(self: &Arc<Self>) -> Result<(), KilatError> {
        #[cfg(feature = "voip")]
        self.voip.hangup().await;
        let existing = {
            let mut slot = self.bot_slot.lock().await;
            slot.take()
        };
        if let Some(active) = existing {
            let _ = active.client.logout().await;
            let _ = tokio::time::timeout(Duration::from_secs(3), active.handle.shutdown()).await;
        }
        let _ = self.store.wipe_all();
        let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db"));
        let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db-wal"));
        let _ = std::fs::remove_file(self.data_dir.join("wa_signal.db-shm"));
        self.typing_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        self.mutate_state("session", None, |s| {
            *s = WaSessionSnapshot {
                phase: "logged_out".into(),
                revision: s.revision,
                ..WaSessionSnapshot::default()
            };
        });
        Ok(())
    }

    // ---------------------------------------------------------------- VoIP Call / VC

    pub async fn start_call(&self, chat_or_phone: &str, is_video: bool) -> Result<String, KilatError> {
        #[cfg(feature = "voip")]
        {
            if chat_or_phone.trim().ends_with("@g.us") {
                return Err(KilatError::ValidationError {
                    detail: "Panggilan grup belum didukung; silakan pilih chat pribadi (1-on-1).".into(),
                });
            }
            let canon = self.store.canonical_jid(chat_or_phone);
            let target_jid = parse_target_jid(&canon)?;
            let client = self.active_client().await?;
            let call_id = self.voip.start_outgoing(&client, &target_jid, is_video).await?;
            // Do NOT populate incoming_call_id for outgoing calls — otherwise the UI
            // confuses an outgoing call with an incoming call banner.
            self.mutate_state("call_outgoing", Some(target_jid.to_non_ad_string()), |s| {
                s.incoming_call_id = None;
                s.incoming_call_from = None;
                s.incoming_call_jid = None;
                s.incoming_call_is_video = is_video;
            });
            Ok(call_id)
        }
        #[cfg(not(feature = "voip"))]
        {
            let _ = (chat_or_phone, is_video);
            Err(KilatError::ValidationError {
                detail: "Build ini dikompilasi tanpa fitur voip.".into(),
            })
        }
    }

    pub async fn accept_call(&self, is_video: bool) -> Result<String, KilatError> {
        #[cfg(feature = "voip")]
        {
            let client = self.active_client().await?;
            let call_id = self.voip.accept_incoming(&client, is_video).await?;
            self.mutate_state("call", None, |s| {
                s.incoming_call_id = None;
                s.incoming_call_from = None;
                s.incoming_call_jid = None;
                s.incoming_call_is_video = false;
            });
            return Ok(call_id);
        }
        #[cfg(not(feature = "voip"))]
        {
            let _ = is_video;
            Err(KilatError::ValidationError {
                detail: "Build ini dikompilasi tanpa fitur voip.".into(),
            })
        }
    }

    pub async fn reject_call(&self) -> Result<(), KilatError> {
        #[cfg(feature = "voip")]
        {
            if let Ok(client) = self.active_client().await {
                self.voip.reject_incoming(&client).await?;
            }
        }
        self.mutate_state("call", None, |s| {
            s.incoming_call_id = None;
            s.incoming_call_from = None;
            s.incoming_call_jid = None;
            s.incoming_call_is_video = false;
        });
        Ok(())
    }

    pub async fn hangup_call(&self) {
        #[cfg(feature = "voip")]
        self.voip.hangup().await;
        self.mutate_state("call", None, |s| {
            s.incoming_call_id = None;
            s.incoming_call_from = None;
            s.incoming_call_jid = None;
            s.incoming_call_is_video = false;
        });
    }

    pub async fn set_call_muted(&self, muted: bool) -> Result<(), KilatError> {
        #[cfg(feature = "voip")]
        {
            return self.voip.set_muted(muted).await;
        }
        #[cfg(not(feature = "voip"))]
        {
            let _ = muted;
            Ok(())
        }
    }

    pub async fn set_call_video_enabled(&self, enabled: bool) -> Result<(), KilatError> {
        #[cfg(feature = "voip")]
        {
            return self.voip.set_video_enabled(enabled).await;
        }
        #[cfg(not(feature = "voip"))]
        {
            let _ = enabled;
            Ok(())
        }
    }

    pub fn push_call_audio_pcm(&self, samples: Vec<i16>) {
        #[cfg(feature = "voip")]
        self.voip.push_mic_pcm(samples);
        #[cfg(not(feature = "voip"))]
        let _ = samples;
    }

    pub async fn pop_call_audio_pcm(&self, timeout_ms: u64) -> Vec<i16> {
        #[cfg(feature = "voip")]
        return self.voip.pop_speaker_pcm(timeout_ms).await;
        #[cfg(not(feature = "voip"))]
        {
            let _ = timeout_ms;
            Vec::new()
        }
    }

    pub fn push_call_video_h264(&self, annex_b: Vec<u8>) {
        #[cfg(feature = "voip")]
        self.voip.push_camera_h264(annex_b);
        #[cfg(not(feature = "voip"))]
        let _ = annex_b;
    }

    pub fn get_call_phase(&self) -> String {
        #[cfg(feature = "voip")]
        {
            return self.voip.call_phase();
        }
        #[cfg(not(feature = "voip"))]
        {
            "idle".to_string()
        }
    }

    pub fn get_call_last_error(&self) -> Option<String> {
        #[cfg(feature = "voip")]
        {
            return self.voip.call_last_error();
        }
        #[cfg(not(feature = "voip"))]
        {
            None
        }
    }

    pub async fn pop_call_video_h264(&self, timeout_ms: u64) -> Vec<u8> {
        #[cfg(feature = "voip")]
        return self.voip.pop_peer_video_h264(timeout_ms).await;
        #[cfg(not(feature = "voip"))]
        {
            let _ = timeout_ms;
            Vec::new()
        }
    }
}

// ============================================================================
// Message Extraction & JID / Phone Helpers
// ============================================================================

struct ExtractedContent {
    body_text: String,
    media_kind: Option<String>,
    media_mime: Option<String>,
    media_file_name: Option<String>,
    media_size: i64,
    media_proto: Option<Vec<u8>>,
    quoted_id: Option<String>,
    quoted_sender: Option<String>,
    quoted_text: Option<String>,
    /// `(target_message_id, emoji)` — empty emoji removes reaction.
    reaction: Option<(String, String)>,
    /// `(target_message_id, replacement_body, is_edit, clear_media)` for edits and revokes.
    protocol_override: Option<(String, String, bool, bool)>,
}

fn extract_quote(
    ctx_opt: Option<&wa::ContextInfo>,
    store: &WaStore,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(ctx) = ctx_opt else {
        return (None, None, None);
    };
    let Some(qid) = ctx.stanza_id.as_deref().filter(|s| !s.is_empty()) else {
        return (None, None, None);
    };
    let qsender = ctx.participant.as_deref().map(|p| {
        let canon = store.canonical_jid(&normalize_existing_jid(p));
        store
            .display_name_for(&canon)
            .unwrap_or_else(|| fallback_title(&canon, false))
    });
    let qtext = ctx.quoted_message.as_option().and_then(|qm| {
        let b = qm.get_base_message();
        if let Some(t) = b.text_content() {
            Some(t.chars().take(160).collect())
        } else if b.image_message.as_option().is_some() {
            Some("📷 Foto".into())
        } else if b.video_message.as_option().is_some() {
            Some("🎬 Video".into())
        } else if b.audio_message.as_option().is_some() {
            Some("🎤 Pesan Suara".into())
        } else if b.document_message.as_option().is_some() {
            Some("📄 Dokumen".into())
        } else {
            None
        }
    });
    (Some(qid.to_string()), qsender, qtext)
}

fn extract_display_content(raw_msg: &wa::Message, store: &WaStore) -> Option<ExtractedContent> {
    let base = raw_msg.get_base_message();

    // Handle protocol edits & revokes
    if let Some(pm) = base.protocol_message.as_option() {
        let target_id = pm
            .key
            .as_option()
            .and_then(|k| k.id.as_deref())
            .filter(|s| !s.is_empty())
            .map(String::from);
        if pm.r#type == Some(wa::message::protocol_message::Type::REVOKE) {
            if let Some(tid) = target_id {
                return Some(ExtractedContent {
                    body_text: String::new(),
                    media_kind: None,
                    media_mime: None,
                    media_file_name: None,
                    media_size: 0,
                    media_proto: None,
                    quoted_id: None,
                    quoted_sender: None,
                    quoted_text: None,
                    reaction: None,
                    protocol_override: Some((tid, "🚫 Pesan ini telah dihapus".into(), false, true)),
                });
            }
        } else if pm.r#type == Some(wa::message::protocol_message::Type::MESSAGE_EDIT) {
            if let (Some(tid), Some(edited)) = (target_id, pm.edited_message.as_option()) {
                if let Some(text) = edited.text_content() {
                    return Some(ExtractedContent {
                        body_text: String::new(),
                        media_kind: None,
                        media_mime: None,
                        media_file_name: None,
                        media_size: 0,
                        media_proto: None,
                        quoted_id: None,
                        quoted_sender: None,
                        quoted_text: None,
                        reaction: None,
                        protocol_override: Some((tid, text.to_string(), true, false)),
                    });
                }
            }
        }
        return None;
    }

    // Handle live & synced emoji reactions
    if let Some(react) = base.reaction_message.as_option() {
        let target_id = react
            .key
            .as_option()
            .and_then(|k| k.id.as_deref())
            .filter(|s| !s.is_empty())
            .map(String::from)?;
        let emoji = react.text.clone().unwrap_or_default();
        return Some(ExtractedContent {
            body_text: String::new(),
            media_kind: None,
            media_mime: None,
            media_file_name: None,
            media_size: 0,
            media_proto: None,
            quoted_id: None,
            quoted_sender: None,
            quoted_text: None,
            reaction: Some((target_id, emoji)),
            protocol_override: None,
        });
    }

    if let Some(img) = base.image_message.as_option() {
        let (qid, qsender, qtext) = extract_quote(img.context_info.as_option(), store);
        let mime = img.mimetype.clone().unwrap_or_else(|| "image/jpeg".into());
        let fname = format!("photo.{}", mime_extension(&mime, "jpg"));
        let body = img
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| "📷 Foto".into());
        return Some(ExtractedContent {
            body_text: body,
            media_kind: Some("image".into()),
            media_mime: Some(mime),
            media_file_name: Some(fname),
            media_size: img.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: qid,
            quoted_sender: qsender,
            quoted_text: qtext,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(doc) = base.document_message.as_option() {
        let (qid, qsender, qtext) = extract_quote(doc.context_info.as_option(), store);
        let mime = doc
            .mimetype
            .clone()
            .unwrap_or_else(|| "application/octet-stream".into());
        let raw_name = doc
            .file_name
            .as_deref()
            .or(doc.title.as_deref())
            .unwrap_or("dokumen");
        let fname = sanitize_attachment_filename(raw_name);
        let body = doc
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| default_media_label("document", &fname));
        return Some(ExtractedContent {
            body_text: body,
            media_kind: Some("document".into()),
            media_mime: Some(mime),
            media_file_name: Some(fname),
            media_size: doc.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: qid,
            quoted_sender: qsender,
            quoted_text: qtext,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(vid) = base.video_message.as_option() {
        let (qid, qsender, qtext) = extract_quote(vid.context_info.as_option(), store);
        let mime = vid.mimetype.clone().unwrap_or_else(|| "video/mp4".into());
        let fname = format!("video.{}", mime_extension(&mime, "mp4"));
        let body = vid
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| "🎬 Video".into());
        return Some(ExtractedContent {
            body_text: body,
            media_kind: Some("video".into()),
            media_mime: Some(mime),
            media_file_name: Some(fname),
            media_size: vid.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: qid,
            quoted_sender: qsender,
            quoted_text: qtext,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(ptv) = base.ptv_message.as_option() {
        let (qid, qsender, qtext) = extract_quote(ptv.context_info.as_option(), store);
        let mime = ptv.mimetype.clone().unwrap_or_else(|| "video/mp4".into());
        let fname = format!("video-note.{}", mime_extension(&mime, "mp4"));
        let body = ptv
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| "Video Note".into());
        return Some(ExtractedContent {
            body_text: body,
            media_kind: Some("ptv".into()),
            media_mime: Some(mime),
            media_file_name: Some(fname),
            media_size: ptv.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: qid,
            quoted_sender: qsender,
            quoted_text: qtext,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(aud) = base.audio_message.as_option() {
        let (qid, qsender, qtext) = extract_quote(aud.context_info.as_option(), store);
        let mime = aud.mimetype.clone().unwrap_or_else(|| "audio/ogg".into());
        let is_ptt = aud.ptt.unwrap_or(false);
        let secs = aud.seconds.unwrap_or(0);
        let label = if is_ptt {
            if secs > 0 {
                format!("🎤 Pesan Suara ({secs} dtk)")
            } else {
                "🎤 Pesan Suara".into()
            }
        } else {
            "🎵 Audio".into()
        };
        return Some(ExtractedContent {
            body_text: label,
            media_kind: Some("audio".into()),
            media_mime: Some(mime),
            media_file_name: Some("voice.ogg".into()),
            media_size: aud.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: qid,
            quoted_sender: qsender,
            quoted_text: qtext,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(stk) = base.sticker_message.as_option() {
        let mime = stk.mimetype.clone().unwrap_or_else(|| "image/webp".into());
        return Some(ExtractedContent {
            body_text: "🏷️ Stiker".into(),
            media_kind: Some("sticker".into()),
            media_mime: Some(mime),
            media_file_name: Some("sticker.webp".into()),
            media_size: stk.file_length.unwrap_or(0) as i64,
            media_proto: Some(base.encode_to_vec()),
            quoted_id: None,
            quoted_sender: None,
            quoted_text: None,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(text) = base.text_content() {
        if !text.trim().is_empty() {
            let (qid, qsender, qtext) = extract_quote(
                base.extended_text_message
                    .as_option()
                    .and_then(|e| e.context_info.as_option()),
                store,
            );
            return Some(ExtractedContent {
                body_text: text.to_string(),
                media_kind: None,
                media_mime: None,
                media_file_name: None,
                media_size: 0,
                media_proto: None,
                quoted_id: qid,
                quoted_sender: qsender,
                quoted_text: qtext,
                reaction: None,
                protocol_override: None,
            });
        }
    }

    if let Some(loc) = base.location_message.as_option() {
        let name = loc.name.as_deref().unwrap_or("Lokasi");
        return Some(ExtractedContent {
            body_text: format!("📍 {name}"),
            media_kind: None,
            media_mime: None,
            media_file_name: None,
            media_size: 0,
            media_proto: None,
            quoted_id: None,
            quoted_sender: None,
            quoted_text: None,
            reaction: None,
            protocol_override: None,
        });
    }

    if let Some(ct) = base.contact_message.as_option() {
        let name = ct.display_name.as_deref().unwrap_or("Kontak");
        return Some(ExtractedContent {
            body_text: format!("👤 Kontak: {name}"),
            media_kind: None,
            media_mime: None,
            media_file_name: None,
            media_size: 0,
            media_proto: None,
            quoted_id: None,
            quoted_sender: None,
            quoted_text: None,
            reaction: None,
            protocol_override: None,
        });
    }

    None
}

fn default_media_label(kind: &str, file_name: &str) -> String {
    match kind {
        "image" => "📷 Foto".into(),
        "video" => "🎬 Video".into(),
        "audio" => "🎤 Pesan Suara".into(),
        _ => format!("📄 {file_name}"),
    }
}

fn mime_extension(mime: &str, fallback: &str) -> &'static str {
    let sub = mime.split('/').nth(1).unwrap_or("").split(';').next().unwrap_or("");
    match sub {
        "png" => "png",
        "webp" => "webp",
        "gif" => "gif",
        "heic" => "heic",
        "jpeg" | "jpg" => "jpg",
        "mp4" => "mp4",
        "ogg" => "ogg",
        "mpeg" | "mp3" => "mp3",
        "pdf" => "pdf",
        _ => match fallback {
            "png" => "png",
            "mp4" => "mp4",
            "ogg" => "ogg",
            _ => "jpg",
        },
    }
}

fn ts_to_ms(raw: u64) -> i64 {
    if raw > 1_000_000_000_000 {
        raw as i64
    } else {
        (raw as i64).saturating_mul(1000)
    }
}

fn map_web_status(status: Option<wa::web_message_info::Status>, from_me: bool) -> String {
    if !from_me {
        return "received".into();
    }
    match status {
        Some(wa::web_message_info::Status::ERROR) => "failed".into(),
        Some(wa::web_message_info::Status::PENDING) => "pending".into(),
        Some(wa::web_message_info::Status::SERVER_ACK) => "sent".into(),
        Some(wa::web_message_info::Status::DELIVERY_ACK) => "delivered".into(),
        Some(wa::web_message_info::Status::READ) | Some(wa::web_message_info::Status::PLAYED) => {
            "read".into()
        }
        _ => "sent".into(),
    }
}

fn record_pair_if_lid_pn(store: &WaStore, a: &str, b: &str) {
    if a.ends_with("@lid") && b.ends_with("@s.whatsapp.net") {
        let _ = store.put_alias(a, b);
    } else if b.ends_with("@lid") && a.ends_with("@s.whatsapp.net") {
        let _ = store.put_alias(b, a);
    }
}

fn normalize_existing_jid(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(parsed) = trimmed.parse::<Jid>() {
        let non_ad = parsed.to_non_ad_string();
        if let Some(num) = non_ad.strip_suffix("@c.us") {
            return format!("{num}@s.whatsapp.net");
        }
        return non_ad;
    }
    if let Some(num) = trimmed.strip_suffix("@c.us") {
        return format!("{num}@s.whatsapp.net");
    }
    trimmed.to_string()
}

fn platform_device_label() -> &'static str {
    if cfg!(target_os = "android") {
        "Kilat Android"
    } else if cfg!(target_os = "windows") {
        "Kilat Windows"
    } else if cfg!(target_os = "linux") {
        "Kilat Linux"
    } else if cfg!(target_os = "macos") {
        "Kilat macOS"
    } else {
        "Kilat"
    }
}

pub fn normalize_phone_digits(raw: &str) -> Result<String, KilatError> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    let normalized = if let Some(rest) = digits.strip_prefix("08") {
        format!("628{rest}")
    } else {
        digits
    };
    if normalized.len() < 7 || normalized.len() > 16 {
        return Err(KilatError::ValidationError {
            detail: "Masukkan nomor WhatsApp lengkap dengan kode negara (contoh: 628123456789)".into(),
        });
    }
    Ok(normalized)
}

fn parse_target_jid(chat_or_phone: &str) -> Result<Jid, KilatError> {
    let trimmed = chat_or_phone.trim();
    if trimmed.contains('@') {
        let norm = normalize_existing_jid(trimmed);
        return norm.parse::<Jid>().map_err(|_| KilatError::ValidationError {
            detail: "Format ID percakapan WhatsApp tidak valid".into(),
        });
    }
    let digits = normalize_phone_digits(trimmed)?;
    format!("{digits}@s.whatsapp.net")
        .parse::<Jid>()
        .map_err(|_| KilatError::ValidationError {
            detail: "Nomor WhatsApp tidak valid".into(),
        })
}

fn format_pair_code(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if clean.len() == 8 {
        format!("{}-{}", &clean[..4], &clean[4..])
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_normalization_handles_indonesian_and_international_formats() {
        assert_eq!(normalize_phone_digits("0812-3456-7890").unwrap(), "6281234567890");
        assert_eq!(normalize_phone_digits("+62 812 3456 7890").unwrap(), "6281234567890");
        assert_eq!(normalize_phone_digits("15551234567").unwrap(), "15551234567");
        assert!(normalize_phone_digits("123").is_err());
    }

    #[test]
    fn encrypted_signal_store_rejects_unencrypted_sqlite_and_wrong_key() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("kilat-wa-sig-{}", uuid::Uuid::new_v4()));
        let key = Zeroizing::new([42u8; 32]);
        let engine = WhatsAppEngine::open(dir.clone(), key).unwrap();
        rt.block_on(async {
            let _store = engine.open_encrypted_signal_store().await.unwrap();
        });
        let raw = std::fs::read(dir.join("wa_signal.db")).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"));

        let wrong_engine = WhatsAppEngine::open(dir.clone(), Zeroizing::new([42u8; 32])).unwrap();
        rt.block_on(async {
            assert!(wrong_engine.open_encrypted_signal_store().await.is_ok());
        });
        let bad_dir = std::env::temp_dir().join(format!("kilat-wa-sig2-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::copy(dir.join("wa_signal.db"), bad_dir.join("wa_signal.db")).unwrap();
        let bad_engine = WhatsAppEngine::open(bad_dir.clone(), Zeroizing::new([99u8; 32])).unwrap();
        rt.block_on(async {
            assert!(bad_engine.open_encrypted_signal_store().await.is_err());
        });
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(bad_dir);
    }
}
