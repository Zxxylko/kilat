//! SQLCipher-encrypted local mirror of WhatsApp chats, contacts, quotes, reactions and messages.
//!
//! Everything synced from the linked WhatsApp account lands here, encrypted at rest
//! with the Keychain-held master key, indexed with FTS5 for instant offline search,
//! and kept compact via `PRAGMA wal_checkpoint(TRUNCATE)` + incremental vacuum.
//! Never logs JIDs, phone numbers or message bodies.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use zeroize::Zeroizing;

use crate::cyber_dossier::{
    phone_country_hint, MessageRevision, NameHistoryEntry, SenderDossier, VaultItem,
};
use crate::cyber_shield::{
    compute_caller_trust, CallerSignals, CallerTrustReport, InnerCircleEntry, WatchlistEntry,
};
use crate::error::KilatError;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after unix epoch")
        .as_millis() as i64
}

fn storage_err(e: impl std::fmt::Display) -> KilatError {
    KilatError::StorageError {
        detail: format!("wa store: {e}"),
    }
}

/// Aggregated reaction pill displayed below a message bubble.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaReaction {
    pub emoji: String,
    pub count: u32,
    pub from_me: bool,
}

/// A WhatsApp conversation (DM `@s.whatsapp.net`/`@lid` or group `@g.us`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaChat {
    pub jid: String,
    pub title: String,
    pub is_group: bool,
    pub unread_count: i64,
    /// Unix milliseconds of the newest message (0 when unknown).
    pub last_message_at: i64,
    pub last_preview: Option<String>,
    pub last_from_me: bool,
    pub archived: bool,
    pub pinned: bool,
    pub muted: bool,
    pub locked: bool,
}

/// Scheduled outbound message queued encrypted inside SQLCipher.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaScheduledMessage {
    pub id: String,
    pub chat_jid: String,
    pub chat_title: String,
    pub body_text: String,
    pub send_at_ms: i64,
    pub status: String,
}

/// Persistent feature & local API preferences (non-secret values only; API token lives in Keychain).
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaFeatureSettings {
    pub ghost_mode: bool,
    pub anti_delete_enabled: bool,
    pub api_enabled: bool,
    pub api_port: u16,
    pub webhook_url: String,
    pub webhook_secret: String,
}

/// 2-way daily chat streak ("Api Streak") + 12-week (84-day) activity heatmap.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaStreakInfo {
    pub chat_jid: String,
    pub current_days: u32,
    pub best_days: u32,
    pub total_days: u32,
    /// True when both sides already exchanged >=1 message today.
    pub active_today: bool,
    /// True when streak is alive from yesterday, not yet completed today (needs message!).
    pub at_risk: bool,
    /// 84 daily message counts ordered oldest -> newest (last element = today).
    pub heatmap_counts: Vec<u32>,
}

/// Private encrypted memory card per contact/chat (stored only in local SQLCipher).
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaMemoryCard {
    pub chat_jid: String,
    pub full_name: String,
    pub private_note: String,
    pub pin_note: bool,
}

/// Promise / deadline item captured manually or by the offline Promise Auto-Radar.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaPromiseItem {
    pub id: String,
    pub chat_jid: String,
    pub chat_title: String,
    pub message_id: Option<String>,
    pub summary: String,
    pub due_hint: String,
    pub done: bool,
    pub created_at: i64,
}

impl Default for WaFeatureSettings {
    fn default() -> Self {
        Self {
            ghost_mode: false,
            anti_delete_enabled: true,
            api_enabled: false,
            api_port: 8787,
            webhook_url: String::new(),
            webhook_secret: String::new(),
        }
    }
}

/// A single WhatsApp message as shown in the timeline.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaMessage {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub sender_name: String,
    pub is_from_me: bool,
    pub body_text: String,
    /// Unix milliseconds.
    pub timestamp: i64,
    /// `pending` | `sent` | `delivered` | `read` | `received` | `failed`
    pub status: String,
    /// `image` | `video` | `audio` | `document` | `sticker` | None
    pub media_kind: Option<String>,
    pub media_mime: Option<String>,
    pub media_file_name: Option<String>,
    pub media_size: i64,
    pub quoted_id: Option<String>,
    pub quoted_sender: Option<String>,
    pub quoted_text: Option<String>,
    pub reactions: Vec<WaReaction>,
    pub is_edited: bool,
    pub deleted_original_body: Option<String>,
}

/// FTS5 hit across all synced chats.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WaSearchHit {
    pub message_id: String,
    pub chat_jid: String,
    pub chat_title: String,
    pub sender_name: String,
    pub body_text: String,
    pub timestamp: i64,
}

/// Values written for one message row.
#[derive(Debug, Clone, Default)]
pub struct NewWaMessage {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub sender_name: String,
    pub is_from_me: bool,
    pub body_text: String,
    pub timestamp: i64,
    pub status: String,
    pub media_kind: Option<String>,
    pub media_mime: Option<String>,
    pub media_file_name: Option<String>,
    pub media_size: i64,
    /// Encoded `wa::Message` for media re-download (keys stay inside SQLCipher).
    pub media_proto: Option<Vec<u8>>,
    pub quoted_id: Option<String>,
    pub quoted_sender: Option<String>,
    pub quoted_text: Option<String>,
}

pub struct WaStore {
    conn: Mutex<Connection>,
}

fn status_rank(s: &str) -> i32 {
    match s {
        "failed" => 0,
        "pending" => 1,
        "sent" => 2,
        "delivered" => 3,
        "read" | "played" => 4,
        _ => 0,
    }
}

fn ensure_column(conn: &Connection, table: &str, col: &str, ddl: &str) -> Result<(), KilatError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table});"))
        .map_err(storage_err)?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(storage_err)?
        .filter_map(Result::ok)
        .collect();
    if !cols.iter().any(|c| c == col) {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {ddl};"), [])
            .map_err(storage_err)?;
    }
    Ok(())
}

impl WaStore {
    pub fn open(path: &Path, master_key: &[u8; 32]) -> Result<Self, KilatError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(storage_err)?;
        }
        let conn = Connection::open(path).map_err(storage_err)?;
        let key_hex = Zeroizing::new(hex::encode(master_key));
        let pragma = Zeroizing::new(format!(
            "PRAGMA key = \"x'{}'\"; PRAGMA cipher_memory_security = ON;",
            *key_hex
        ));
        conn.execute_batch(&pragma).map_err(storage_err)?;
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master;", [], |r| r.get(0))
            .map_err(|_| KilatError::StorageError {
                detail: "wa store: SQLCipher key verification failed".into(),
            })?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA cache_size = -512;
            PRAGMA mmap_size = 0;
            PRAGMA auto_vacuum = INCREMENTAL;
            PRAGMA secure_delete = ON;
            PRAGMA optimize;

            CREATE TABLE IF NOT EXISTS wa_chats (
                jid           TEXT PRIMARY KEY,
                name          TEXT,
                is_group      INTEGER NOT NULL DEFAULT 0,
                unread        INTEGER NOT NULL DEFAULT 0,
                last_ts       INTEGER NOT NULL DEFAULT 0,
                archived      INTEGER NOT NULL DEFAULT 0,
                pinned        INTEGER NOT NULL DEFAULT 0,
                muted         INTEGER NOT NULL DEFAULT 0,
                locked        INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS wa_scheduled_messages (
                id            TEXT PRIMARY KEY,
                chat_jid      TEXT NOT NULL,
                body          TEXT NOT NULL,
                send_at_ms    INTEGER NOT NULL,
                status        TEXT NOT NULL DEFAULT 'scheduled'
            );
            CREATE INDEX IF NOT EXISTS idx_wa_sched_due ON wa_scheduled_messages(status, send_at_ms);
            CREATE TABLE IF NOT EXISTS wa_settings (
                key           TEXT PRIMARY KEY,
                value         TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wa_contacts (
                jid           TEXT PRIMARY KEY,
                full_name     TEXT,
                push_name     TEXT,
                note          TEXT NOT NULL DEFAULT '',
                pin_note      INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS wa_promises (
                id            TEXT PRIMARY KEY,
                chat_jid      TEXT NOT NULL,
                message_id    TEXT,
                summary       TEXT NOT NULL,
                due_hint      TEXT NOT NULL DEFAULT '',
                done          INTEGER NOT NULL DEFAULT 0,
                created_at    INTEGER NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_wa_promises_msg ON wa_promises(chat_jid, message_id) WHERE message_id IS NOT NULL;
            CREATE TABLE IF NOT EXISTS wa_trusted_circle (
                chat_jid       TEXT PRIMARY KEY,
                safe_word_hint TEXT NOT NULL DEFAULT '',
                backup_jid     TEXT NOT NULL DEFAULT '',
                added_at       INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wa_watchlist (
                chat_jid       TEXT PRIMARY KEY,
                note           TEXT NOT NULL DEFAULT '',
                flagged_at     INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wa_message_revisions (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_jid       TEXT NOT NULL,
                message_id     TEXT NOT NULL,
                old_body       TEXT NOT NULL,
                edited_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_wa_revisions_msg ON wa_message_revisions(chat_jid, message_id);
            CREATE TABLE IF NOT EXISTS wa_evidence_vault (
                chat_jid       TEXT NOT NULL,
                message_id     TEXT NOT NULL,
                tag            TEXT NOT NULL DEFAULT 'Penting',
                note           TEXT NOT NULL DEFAULT '',
                saved_at       INTEGER NOT NULL,
                PRIMARY KEY (chat_jid, message_id)
            );
            CREATE TABLE IF NOT EXISTS wa_name_history (
                id             INTEGER PRIMARY KEY AUTOINCREMENT,
                jid            TEXT NOT NULL,
                name           TEXT NOT NULL,
                source         TEXT NOT NULL,
                recorded_at    INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_wa_name_hist_jid ON wa_name_history(jid, recorded_at DESC);
            CREATE TABLE IF NOT EXISTS wa_jid_alias (
                lid           TEXT PRIMARY KEY,
                pn            TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wa_messages (
                rowid          INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_jid       TEXT NOT NULL,
                id             TEXT NOT NULL,
                sender_jid     TEXT NOT NULL,
                sender_name    TEXT NOT NULL DEFAULT '',
                from_me        INTEGER NOT NULL DEFAULT 0,
                body           TEXT NOT NULL DEFAULT '',
                ts             INTEGER NOT NULL,
                status         TEXT NOT NULL,
                media_kind     TEXT,
                media_mime     TEXT,
                media_name     TEXT,
                media_size     INTEGER NOT NULL DEFAULT 0,
                media_proto    BLOB,
                quoted_id      TEXT,
                quoted_sender  TEXT,
                quoted_text    TEXT,
                reactions_json        TEXT NOT NULL DEFAULT '{}',
                is_edited             INTEGER NOT NULL DEFAULT 0,
                deleted_original_body TEXT,
                UNIQUE(chat_jid, id)
            );
            CREATE INDEX IF NOT EXISTS idx_wa_messages_chat_ts ON wa_messages(chat_jid, ts);
            CREATE INDEX IF NOT EXISTS idx_wa_messages_id ON wa_messages(id);

            CREATE VIRTUAL TABLE IF NOT EXISTS wa_messages_fts USING fts5(
                body, content='wa_messages', content_rowid='rowid', tokenize='unicode61'
            );
            CREATE TRIGGER IF NOT EXISTS wa_messages_ai AFTER INSERT ON wa_messages BEGIN
                INSERT INTO wa_messages_fts(rowid, body) VALUES (new.rowid, new.body);
            END;
            CREATE TRIGGER IF NOT EXISTS wa_messages_ad AFTER DELETE ON wa_messages BEGIN
                INSERT INTO wa_messages_fts(wa_messages_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
            END;
            CREATE TRIGGER IF NOT EXISTS wa_messages_au AFTER UPDATE OF body ON wa_messages BEGIN
                INSERT INTO wa_messages_fts(wa_messages_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
                INSERT INTO wa_messages_fts(rowid, body) VALUES (new.rowid, new.body);
            END;
            ",
        )
        .map_err(storage_err)?;

        // Idempotent migrations for existing encrypted databases created before v1.1
        ensure_column(&conn, "wa_chats", "muted", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "wa_chats", "locked", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "wa_contacts", "note", "TEXT NOT NULL DEFAULT ''")?;
        ensure_column(&conn, "wa_contacts", "pin_note", "INTEGER NOT NULL DEFAULT 0")?;
        ensure_column(&conn, "wa_messages", "quoted_id", "TEXT")?;
        ensure_column(&conn, "wa_messages", "quoted_sender", "TEXT")?;
        ensure_column(&conn, "wa_messages", "quoted_text", "TEXT")?;
        ensure_column(
            &conn,
            "wa_messages",
            "reactions_json",
            "TEXT NOT NULL DEFAULT '{}'",
        )?;
        ensure_column(
            &conn,
            "wa_messages",
            "is_edited",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(&conn, "wa_messages", "deleted_original_body", "TEXT")?;

        // Reclaim any oversized WAL from earlier HistorySync runs on startup
        let _ = conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(200); PRAGMA shrink_memory;",
        );

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Truncates the WAL file, reclaims free pages, and frees SQLCipher page cache RAM.
    pub fn checkpoint_wal(&self) {
        let conn = self.lock();
        let _ = conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(200); PRAGMA shrink_memory;",
        );
    }

    // ---------------------------------------------------------------- aliases

    pub fn put_alias(&self, lid: &str, pn: &str) -> Result<(), KilatError> {
        if lid.is_empty() || pn.is_empty() || lid == pn {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction().map_err(storage_err)?;
        tx.execute(
            "INSERT INTO wa_jid_alias(lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
            params![lid, pn],
        )
        .map_err(storage_err)?;
        let lid_exists: bool = tx
            .query_row("SELECT 1 FROM wa_chats WHERE jid = ?1", params![lid], |_| {
                Ok(true)
            })
            .optional()
            .map_err(storage_err)?
            .unwrap_or(false);
        if lid_exists {
            tx.execute(
                "INSERT INTO wa_chats(jid, name, is_group, unread, last_ts, archived, pinned, muted)
                 SELECT ?2, name, is_group, unread, last_ts, archived, pinned, muted FROM wa_chats WHERE jid = ?1
                 ON CONFLICT(jid) DO UPDATE SET
                    unread = wa_chats.unread + excluded.unread,
                    last_ts = MAX(wa_chats.last_ts, excluded.last_ts),
                    name = COALESCE(wa_chats.name, excluded.name)",
                params![lid, pn],
            )
            .map_err(storage_err)?;
            tx.execute(
                "UPDATE OR IGNORE wa_messages SET chat_jid = ?2 WHERE chat_jid = ?1",
                params![lid, pn],
            )
            .map_err(storage_err)?;
            tx.execute("DELETE FROM wa_messages WHERE chat_jid = ?1", params![lid])
                .map_err(storage_err)?;
            tx.execute("DELETE FROM wa_chats WHERE jid = ?1", params![lid])
                .map_err(storage_err)?;
        }
        tx.commit().map_err(storage_err)
    }

    pub fn canonical_jid(&self, jid: &str) -> String {
        if !jid.ends_with("@lid") {
            return jid.to_string();
        }
        let conn = self.lock();
        conn.query_row(
            "SELECT pn FROM wa_jid_alias WHERE lid = ?1",
            params![jid],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_else(|| jid.to_string())
    }

    // ---------------------------------------------------------------- contacts

    pub fn put_push_name(&self, jid: &str, push_name: &str) -> Result<(), KilatError> {
        let clean = push_name.trim();
        if jid.is_empty() || clean.is_empty() {
            return Ok(());
        }
        let conn = self.lock();
        let prev: Option<String> = conn
            .query_row(
                "SELECT push_name FROM wa_contacts WHERE jid = ?1",
                params![jid],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten();
        conn.execute(
            "INSERT INTO wa_contacts(jid, push_name) VALUES (?1, ?2)
             ON CONFLICT(jid) DO UPDATE SET push_name = excluded.push_name",
            params![jid, clean],
        )
        .map_err(storage_err)?;
        if prev.as_deref() != Some(clean) {
            let _ = conn.execute(
                "INSERT INTO wa_name_history(jid, name, source, recorded_at) VALUES (?1, ?2, 'push_name', ?3)",
                params![jid, clean, now_ms()],
            );
        }
        Ok(())
    }

    pub fn put_full_name(&self, jid: &str, full_name: &str) -> Result<(), KilatError> {
        let clean = full_name.trim();
        if jid.is_empty() || clean.is_empty() {
            return Ok(());
        }
        let conn = self.lock();
        let prev: Option<String> = conn
            .query_row(
                "SELECT full_name FROM wa_contacts WHERE jid = ?1",
                params![jid],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten();
        conn.execute(
            "INSERT INTO wa_contacts(jid, full_name) VALUES (?1, ?2)
             ON CONFLICT(jid) DO UPDATE SET full_name = excluded.full_name",
            params![jid, clean],
        )
        .map_err(storage_err)?;
        // Immediately reflect phone address-book name in 1:1 chat rows
        if !jid.ends_with("@g.us") {
            let _ = conn.execute(
                "UPDATE wa_chats SET name = ?2 WHERE jid = ?1 AND is_group = 0",
                params![jid, clean],
            );
        }
        if prev.as_deref() != Some(clean) {
            let _ = conn.execute(
                "INSERT INTO wa_name_history(jid, name, source, recorded_at) VALUES (?1, ?2, 'full_name', ?3)",
                params![jid, clean, now_ms()],
            );
        }
        Ok(())
    }

    pub fn display_name_for(&self, jid: &str) -> Option<String> {
        let conn = self.lock();
        conn.query_row(
            "SELECT COALESCE(NULLIF(full_name, ''), NULLIF(push_name, '')) FROM wa_contacts WHERE jid = ?1",
            params![jid],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten()
    }

    // ---------------------------------------------------------------- chats

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_chat(
        &self,
        jid: &str,
        name: Option<&str>,
        is_group: bool,
        unread: Option<i64>,
        last_ts: i64,
        archived: Option<bool>,
        pinned: Option<bool>,
    ) -> Result<(), KilatError> {
        let name = name.map(str::trim).filter(|n| !n.is_empty());
        self.lock()
            .execute(
                "INSERT INTO wa_chats(jid, name, is_group, unread, last_ts, archived, pinned)
                 VALUES (?1, ?2, ?3, COALESCE(?4, 0), ?5, COALESCE(?6, 0), COALESCE(?7, 0))
                 ON CONFLICT(jid) DO UPDATE SET
                    name = COALESCE(excluded.name, wa_chats.name),
                    unread = COALESCE(?4, wa_chats.unread),
                    last_ts = MAX(wa_chats.last_ts, excluded.last_ts),
                    archived = COALESCE(?6, wa_chats.archived),
                    pinned = COALESCE(?7, wa_chats.pinned)",
                params![
                    jid,
                    name,
                    is_group as i64,
                    unread,
                    last_ts,
                    archived.map(|b| b as i64),
                    pinned.map(|b| b as i64)
                ],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn set_chat_name(&self, jid: &str, name: &str) -> Result<(), KilatError> {
        self.upsert_chat(jid, Some(name), jid.ends_with("@g.us"), None, 0, None, None)
    }

    pub fn set_chat_pinned(&self, jid: &str, pinned: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET pinned = ?2 WHERE jid = ?1",
                params![jid, pinned as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn set_chat_archived(&self, jid: &str, archived: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET archived = ?2 WHERE jid = ?1",
                params![jid, archived as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn set_chat_muted(&self, jid: &str, muted: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET muted = ?2 WHERE jid = ?1",
                params![jid, muted as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn set_chat_unread(&self, jid: &str, unread: i64) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET unread = ?2 WHERE jid = ?1",
                params![jid, unread.max(0)],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn set_chat_locked(&self, jid: &str, locked: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET locked = ?2 WHERE jid = ?1",
                params![jid, locked as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn is_chat_locked(&self, jid: &str) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT locked FROM wa_chats WHERE jid = ?1",
            params![jid],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
            != 0
    }

    // ---------------------------------------------------------------- settings

    pub fn get_setting(&self, key: &str) -> Option<String> {
        let conn = self.lock();
        conn.query_row(
            "SELECT value FROM wa_settings WHERE key = ?1",
            params![key],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), KilatError> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO wa_settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn load_settings(&self) -> WaFeatureSettings {
        let conn = self.lock();
        let get = |k: &str| -> Option<String> {
            conn.query_row(
                "SELECT value FROM wa_settings WHERE key = ?1",
                params![k],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
        };
        let d = WaFeatureSettings::default();
        WaFeatureSettings {
            ghost_mode: get("ghost_mode").map(|v| v == "1").unwrap_or(d.ghost_mode),
            anti_delete_enabled: get("anti_delete_enabled")
                .map(|v| v == "1")
                .unwrap_or(d.anti_delete_enabled),
            api_enabled: get("api_enabled")
                .map(|v| v == "1")
                .unwrap_or(d.api_enabled),
            api_port: get("api_port")
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|&p| p >= 1024)
                .unwrap_or(d.api_port),
            webhook_url: get("webhook_url").unwrap_or(d.webhook_url),
            webhook_secret: get("webhook_secret").unwrap_or(d.webhook_secret),
        }
    }

    pub fn save_settings(&self, s: &WaFeatureSettings) -> Result<(), KilatError> {
        let conn = self.lock();
        let put = |k: &str, v: &str| -> Result<(), KilatError> {
            conn.execute(
                "INSERT INTO wa_settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )
            .map_err(storage_err)?;
            Ok(())
        };
        put("ghost_mode", if s.ghost_mode { "1" } else { "0" })?;
        put(
            "anti_delete_enabled",
            if s.anti_delete_enabled { "1" } else { "0" },
        )?;
        put("api_enabled", if s.api_enabled { "1" } else { "0" })?;
        put("api_port", &s.api_port.max(1024).to_string())?;
        put("webhook_url", s.webhook_url.trim())?;
        put("webhook_secret", s.webhook_secret.trim())?;
        Ok(())
    }

    // ---------------------------------------------------------------- scheduled send

    pub fn schedule_message(
        &self,
        id: &str,
        chat_jid: &str,
        body: &str,
        send_at_ms: i64,
    ) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "INSERT INTO wa_scheduled_messages(id, chat_jid, body, send_at_ms, status)
                 VALUES (?1, ?2, ?3, ?4, 'scheduled')",
                params![id, chat_jid, body, send_at_ms],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn list_scheduled_messages(&self) -> Result<Vec<WaScheduledMessage>, KilatError> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.chat_jid,
                        COALESCE(NULLIF(c.name, ''), NULLIF(ct.full_name, ''), NULLIF(ct.push_name, '')),
                        s.body, s.send_at_ms, s.status
                 FROM wa_scheduled_messages s
                 LEFT JOIN wa_chats c ON c.jid = s.chat_jid
                 LEFT JOIN wa_contacts ct ON ct.jid = s.chat_jid
                 WHERE s.status = 'scheduled'
                 ORDER BY s.send_at_ms ASC LIMIT 100",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |r| {
                let jid: String = r.get(1)?;
                let name: Option<String> = r.get(2)?;
                Ok(WaScheduledMessage {
                    id: r.get(0)?,
                    chat_title: name
                        .unwrap_or_else(|| fallback_title(&jid, jid.ends_with("@g.us"))),
                    chat_jid: jid,
                    body_text: r.get(3)?,
                    send_at_ms: r.get(4)?,
                    status: r.get(5)?,
                })
            })
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    pub fn take_due_scheduled_messages(&self, now: i64) -> Result<Vec<(String, String, String)>, KilatError> {
        let mut conn = self.lock();
        let tx = conn.transaction().map_err(storage_err)?;
        let due = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, chat_jid, body FROM wa_scheduled_messages
                     WHERE status = 'scheduled' AND send_at_ms <= ?1
                     ORDER BY send_at_ms ASC LIMIT 20",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<(String, String, String)>, _>>()
                .map_err(storage_err)?
        };
        for (id, _, _) in &due {
            tx.execute(
                "UPDATE wa_scheduled_messages SET status = 'sending' WHERE id = ?1",
                params![id],
            )
            .map_err(storage_err)?;
        }
        tx.commit().map_err(storage_err)?;
        Ok(due)
    }

    pub fn finish_scheduled_message(&self, id: &str, ok: bool) -> Result<(), KilatError> {
        let conn = self.lock();
        if ok {
            conn.execute(
                "DELETE FROM wa_scheduled_messages WHERE id = ?1",
                params![id],
            )
            .map_err(storage_err)?;
        } else {
            conn.execute(
                "UPDATE wa_scheduled_messages SET status = 'failed' WHERE id = ?1",
                params![id],
            )
            .map_err(storage_err)?;
        }
        Ok(())
    }

    pub fn cancel_scheduled_message(&self, id: &str) -> Result<(), KilatError> {
        self.lock()
            .execute("DELETE FROM wa_scheduled_messages WHERE id = ?1", params![id])
            .map_err(storage_err)?;
        Ok(())
    }

    // ---------------------------------------------------------------- memory cards & contacts

    pub fn get_memory_card(&self, jid: &str) -> WaMemoryCard {
        let conn = self.lock();
        let row = conn
            .query_row(
                "SELECT COALESCE(full_name, ''), COALESCE(note, ''), COALESCE(pin_note, 0)
                 FROM wa_contacts WHERE jid = ?1",
                params![jid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .optional()
            .ok()
            .flatten();
        let (full_name, private_note, pin_note) = row.unwrap_or_default();
        WaMemoryCard {
            chat_jid: jid.to_string(),
            full_name,
            private_note,
            pin_note,
        }
    }

    pub fn save_memory_note(&self, jid: &str, note: &str, pin_note: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "INSERT INTO wa_contacts(jid, note, pin_note) VALUES (?1, ?2, ?3)
                 ON CONFLICT(jid) DO UPDATE SET note = excluded.note, pin_note = excluded.pin_note",
                params![jid, note.trim(), pin_note as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    // ---------------------------------------------------------------- 2-way streaks ("Api Streak")

    /// Computes strict 2-way daily chat streaks & 84-day heatmap across all chats in one SQL pass.
    pub fn list_streaks(&self, tz_offset_secs: i64) -> Result<Vec<WaStreakInfo>, KilatError> {
        let offset_ms = tz_offset_secs.saturating_mul(1000);
        let today_day = (now_ms().saturating_add(offset_ms)).div_euclid(86_400_000);
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT chat_jid,
                        ((ts + ?1) / 86400000) AS day_idx,
                        SUM(CASE WHEN from_me = 1 THEN 1 ELSE 0 END) AS out_cnt,
                        SUM(CASE WHEN from_me = 0 THEN 1 ELSE 0 END) AS in_cnt,
                        COUNT(*) AS total_cnt
                 FROM wa_messages
                 WHERE ts > 0
                 GROUP BY chat_jid, day_idx
                 ORDER BY chat_jid ASC, day_idx ASC",
            )
            .map_err(storage_err)?;

        let mut grouped: BTreeMap<String, Vec<(i64, i64, i64, i64)>> = BTreeMap::new();
        let rows = stmt
            .query_map(params![offset_ms], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(storage_err)?;
        for row in rows {
            let (jid, day, out_c, in_c, tot) = row.map_err(storage_err)?;
            grouped.entry(jid).or_default().push((day, out_c, in_c, tot));
        }

        let mut results = Vec::with_capacity(grouped.len());
        for (jid, days) in grouped {
            results.push(calculate_streak_info(jid, &days, today_day));
        }
        Ok(results)
    }

    pub fn get_streak(&self, chat_jid: &str, tz_offset_secs: i64) -> Result<WaStreakInfo, KilatError> {
        let offset_ms = tz_offset_secs.saturating_mul(1000);
        let today_day = (now_ms().saturating_add(offset_ms)).div_euclid(86_400_000);
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT ((ts + ?2) / 86400000) AS day_idx,
                        SUM(CASE WHEN from_me = 1 THEN 1 ELSE 0 END) AS out_cnt,
                        SUM(CASE WHEN from_me = 0 THEN 1 ELSE 0 END) AS in_cnt,
                        COUNT(*) AS total_cnt
                 FROM wa_messages
                 WHERE chat_jid = ?1 AND ts > 0
                 GROUP BY day_idx
                 ORDER BY day_idx ASC",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![chat_jid, offset_ms], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
            })
            .map_err(storage_err)?;
        let days = rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)?;
        Ok(calculate_streak_info(chat_jid.to_string(), &days, today_day))
    }

    // ---------------------------------------------------------------- promise & task auto-radar

    pub fn add_promise(
        &self,
        id: &str,
        chat_jid: &str,
        message_id: Option<&str>,
        summary: &str,
        due_hint: &str,
    ) -> Result<Option<WaPromiseItem>, KilatError> {
        let trimmed: String = summary.trim().chars().take(180).collect();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let ts = now_ms();
        let changed = self
            .lock()
            .execute(
                "INSERT OR IGNORE INTO wa_promises(id, chat_jid, message_id, summary, due_hint, done, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                params![id, chat_jid, message_id, trimmed, due_hint.trim(), ts],
            )
            .map_err(storage_err)?;
        if changed == 0 {
            return Ok(None);
        }
        Ok(Some(WaPromiseItem {
            id: id.to_string(),
            chat_title: self.chat_title(chat_jid),
            chat_jid: chat_jid.to_string(),
            message_id: message_id.map(String::from),
            summary: trimmed,
            due_hint: due_hint.trim().to_string(),
            done: false,
            created_at: ts,
        }))
    }

    pub fn list_promises(&self) -> Result<Vec<WaPromiseItem>, KilatError> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT p.id, p.chat_jid,
                        COALESCE(NULLIF(c.name, ''), NULLIF(ct.full_name, ''), NULLIF(ct.push_name, '')),
                        p.message_id, p.summary, p.due_hint, p.done, p.created_at
                 FROM wa_promises p
                 LEFT JOIN wa_chats c ON c.jid = p.chat_jid
                 LEFT JOIN wa_contacts ct ON ct.jid = p.chat_jid
                 ORDER BY p.done ASC, p.created_at DESC
                 LIMIT 200",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |r| {
                let jid: String = r.get(1)?;
                let title: Option<String> = r.get(2)?;
                Ok(WaPromiseItem {
                    id: r.get(0)?,
                    chat_title: title
                        .unwrap_or_else(|| fallback_title(&jid, jid.ends_with("@g.us"))),
                    chat_jid: jid,
                    message_id: r.get(3)?,
                    summary: r.get(4)?,
                    due_hint: r.get(5)?,
                    done: r.get::<_, i64>(6)? != 0,
                    created_at: r.get(7)?,
                })
            })
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    pub fn toggle_promise(&self, id: &str, done: bool) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_promises SET done = ?2 WHERE id = ?1",
                params![id, done as i64],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn delete_promise(&self, id: &str) -> Result<(), KilatError> {
        self.lock()
            .execute("DELETE FROM wa_promises WHERE id = ?1", params![id])
            .map_err(storage_err)?;
        Ok(())
    }

    // ---------------------------------------------------------------- on-this-day / kilas balik

    /// Returns memorable messages from ~30, ~180, or ~365 days ago (±1 day window).
    pub fn on_this_day_messages(&self, chat_jid: &str) -> Result<Vec<WaMessage>, KilatError> {
        let now = now_ms();
        let day_ms: i64 = 86_400_000;
        let conn = self.lock();
        let mut results = Vec::new();
        for days_ago in [365i64, 180, 30] {
            let center = now - days_ago * day_ms;
            let lo = center - day_ms;
            let hi = center + day_ms;
            let mut stmt = conn
                .prepare(
                    "SELECT id, chat_jid, sender_jid, sender_name, from_me, body, ts, status,
                            media_kind, media_mime, media_name, media_size,
                            quoted_id, quoted_sender, quoted_text, reactions_json, is_edited,
                            deleted_original_body
                     FROM wa_messages
                     WHERE chat_jid = ?1 AND ts BETWEEN ?2 AND ?3 AND length(body) >= 4
                     ORDER BY ts ASC LIMIT 4",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![chat_jid, lo, hi], row_to_message)
                .map_err(storage_err)?;
            for row in rows {
                results.push(row.map_err(storage_err)?);
            }
            if results.len() >= 10 {
                break;
            }
        }
        Ok(results)
    }

    pub fn chat_needs_name(&self, jid: &str) -> bool {
        let conn = self.lock();
        conn.query_row(
            "SELECT name IS NULL OR name = '' FROM wa_chats WHERE jid = ?1",
            params![jid],
            |r| r.get::<_, bool>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(true)
    }

    pub fn increment_unread(&self, jid: &str) -> Result<(), KilatError> {
        self.lock()
            .execute(
                "UPDATE wa_chats SET unread = unread + 1 WHERE jid = ?1",
                params![jid],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn mark_chat_read(&self, jid: &str) -> Result<Vec<(String, String)>, KilatError> {
        let mut conn = self.lock();
        let tx = conn.transaction().map_err(storage_err)?;
        tx.execute("UPDATE wa_chats SET unread = 0 WHERE jid = ?1", params![jid])
            .map_err(storage_err)?;
        let pending = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, sender_jid FROM wa_messages
                     WHERE chat_jid = ?1 AND from_me = 0 AND status = 'received'
                     ORDER BY ts DESC LIMIT 100",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![jid], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<(String, String)>, _>>()
                .map_err(storage_err)?
        };
        tx.execute(
            "UPDATE wa_messages SET status = 'read' WHERE chat_jid = ?1 AND from_me = 0 AND status = 'received'",
            params![jid],
        )
        .map_err(storage_err)?;
        tx.commit().map_err(storage_err)?;
        Ok(pending)
    }

    pub fn delete_chat(&self, jid: &str) -> Result<(), KilatError> {
        let conn = self.lock();
        conn.execute("DELETE FROM wa_messages WHERE chat_jid = ?1", params![jid])
            .map_err(storage_err)?;
        conn.execute("DELETE FROM wa_chats WHERE jid = ?1", params![jid])
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn list_chats(&self) -> Result<Vec<WaChat>, KilatError> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT c.jid,
                        CASE WHEN c.is_group != 0
                             THEN COALESCE(NULLIF(c.name, ''), NULLIF(ct.full_name, ''), NULLIF(ct.push_name, ''))
                             ELSE COALESCE(NULLIF(ct.full_name, ''), NULLIF(c.name, ''), NULLIF(ct.push_name, ''))
                        END,
                        c.is_group, c.unread, c.last_ts, c.archived, c.pinned, c.muted, c.locked,
                        (SELECT m.body FROM wa_messages m WHERE m.chat_jid = c.jid ORDER BY m.ts DESC, m.rowid DESC LIMIT 1),
                        (SELECT m.from_me FROM wa_messages m WHERE m.chat_jid = c.jid ORDER BY m.ts DESC, m.rowid DESC LIMIT 1),
                        (SELECT MAX(m.ts) FROM wa_messages m WHERE m.chat_jid = c.jid)
                 FROM wa_chats c
                 LEFT JOIN wa_contacts ct ON ct.jid = c.jid
                 WHERE c.jid NOT LIKE '%@broadcast' AND c.jid NOT LIKE '%@newsletter'
                 ORDER BY c.pinned DESC, MAX(c.last_ts, COALESCE((SELECT MAX(m.ts) FROM wa_messages m WHERE m.chat_jid = c.jid), 0)) DESC
                 LIMIT 500",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |r| {
                let jid: String = r.get(0)?;
                let name: Option<String> = r.get(1)?;
                let is_group: bool = r.get::<_, i64>(2)? != 0;
                let last_ts: i64 = r.get(4)?;
                let msg_ts: Option<i64> = r.get(11)?;
                Ok(WaChat {
                    title: name.unwrap_or_else(|| fallback_title(&jid, is_group)),
                    jid,
                    is_group,
                    unread_count: r.get(3)?,
                    last_message_at: last_ts.max(msg_ts.unwrap_or(0)),
                    archived: r.get::<_, i64>(5)? != 0,
                    pinned: r.get::<_, i64>(6)? != 0,
                    muted: r.get::<_, i64>(7)? != 0,
                    locked: r.get::<_, i64>(8)? != 0,
                    last_preview: r.get(9)?,
                    last_from_me: r.get::<_, Option<i64>>(10)?.unwrap_or(0) != 0,
                })
            })
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    pub fn chat_title(&self, jid: &str) -> String {
        let conn = self.lock();
        conn.query_row(
            "SELECT COALESCE(NULLIF(c.name, ''), NULLIF(ct.full_name, ''), NULLIF(ct.push_name, ''))
             FROM (SELECT ?1 AS jid) q
             LEFT JOIN wa_chats c ON c.jid = q.jid
             LEFT JOIN wa_contacts ct ON ct.jid = q.jid",
            params![jid],
            |r| r.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .unwrap_or_else(|| fallback_title(jid, jid.ends_with("@g.us")))
    }

    // ---------------------------------------------------------------- messages

    pub fn insert_message(&self, m: &NewWaMessage) -> Result<bool, KilatError> {
        let conn = self.lock();
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO wa_messages
                 (chat_jid, id, sender_jid, sender_name, from_me, body, ts, status,
                  media_kind, media_mime, media_name, media_size, media_proto,
                  quoted_id, quoted_sender, quoted_text)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    m.chat_jid,
                    m.id,
                    m.sender_jid,
                    m.sender_name,
                    m.is_from_me as i64,
                    m.body_text,
                    m.timestamp,
                    m.status,
                    m.media_kind,
                    m.media_mime,
                    m.media_file_name,
                    m.media_size,
                    m.media_proto,
                    m.quoted_id,
                    m.quoted_sender,
                    m.quoted_text,
                ],
            )
            .map_err(storage_err)?;
        if changed > 0 {
            conn.execute(
                "UPDATE wa_chats SET last_ts = MAX(last_ts, ?2) WHERE jid = ?1",
                params![m.chat_jid, m.timestamp],
            )
            .map_err(storage_err)?;
        }
        Ok(changed > 0)
    }

    pub fn update_message_body(
        &self,
        chat_jid: &str,
        id: &str,
        body: &str,
        is_edited: bool,
        clear_media: bool,
    ) -> Result<bool, KilatError> {
        let conn = self.lock();
        let n = if clear_media {
            // Preserve original text for Anti-Delete Vault if requested
            conn.execute(
                "UPDATE wa_messages
                 SET deleted_original_body = COALESCE(deleted_original_body, NULLIF(body, '')),
                     body = ?3, is_edited = ?4, media_kind = NULL, media_proto = NULL
                 WHERE chat_jid = ?1 AND id = ?2",
                params![chat_jid, id, body, is_edited as i64],
            )
        } else {
            // Snapshot previous body before saving an edit (Edit History Vault).
            if is_edited {
                let prev_body: Option<String> = conn
                    .query_row(
                        "SELECT body FROM wa_messages WHERE chat_jid = ?1 AND id = ?2",
                        params![chat_jid, id],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                if let Some(old) = prev_body {
                    let old_trim = old.trim();
                    if !old_trim.is_empty() && old_trim != body.trim() {
                        let _ = conn.execute(
                            "INSERT INTO wa_message_revisions(chat_jid, message_id, old_body, edited_at)
                             VALUES (?1, ?2, ?3, ?4)",
                            params![chat_jid, id, old, now_ms()],
                        );
                    }
                }
            }
            conn.execute(
                "UPDATE wa_messages SET body = ?3, is_edited = ?4
                 WHERE chat_jid = ?1 AND id = ?2",
                params![chat_jid, id, body, is_edited as i64],
            )
        }
        .map_err(storage_err)?;
        Ok(n > 0)
    }

    pub fn update_message_body_with_vault(
        &self,
        chat_jid: &str,
        id: &str,
        body: &str,
        is_edited: bool,
        clear_media: bool,
        keep_deleted_original: bool,
    ) -> Result<bool, KilatError> {
        if clear_media && keep_deleted_original {
            // Anti-Delete Media Vault: keep original text AND preserve media_kind/media_proto
            // so deleted photos/documents remain viewable without extra background downloads.
            let n = self
                .lock()
                .execute(
                    "UPDATE wa_messages
                     SET deleted_original_body = COALESCE(
                             deleted_original_body,
                             NULLIF(body, ''),
                             CASE WHEN media_kind IS NOT NULL THEN '[Media]' ELSE NULL END
                         ),
                         body = ?3,
                         is_edited = ?4
                     WHERE chat_jid = ?1 AND id = ?2",
                    params![chat_jid, id, body, is_edited as i64],
                )
                .map_err(storage_err)?;
            Ok(n > 0)
        } else if clear_media {
            let n = self
                .lock()
                .execute(
                    "UPDATE wa_messages SET body = ?3, is_edited = ?4, media_kind = NULL, media_proto = NULL, deleted_original_body = NULL
                     WHERE chat_jid = ?1 AND id = ?2",
                    params![chat_jid, id, body, is_edited as i64],
                )
                .map_err(storage_err)?;
            Ok(n > 0)
        } else {
            self.update_message_body(chat_jid, id, body, is_edited, false)
        }
    }

    /// Applies (or removes when `emoji` is empty) a reaction from `sender_key` on a message.
    pub fn apply_reaction(
        &self,
        chat_jid: &str,
        msg_id: &str,
        sender_key: &str,
        emoji: &str,
    ) -> Result<bool, KilatError> {
        let conn = self.lock();
        let current: Option<String> = conn
            .query_row(
                "SELECT reactions_json FROM wa_messages WHERE chat_jid = ?1 AND id = ?2",
                params![chat_jid, msg_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage_err)?;
        let Some(raw_json) = current else {
            return Ok(false);
        };
        let mut map: BTreeMap<String, String> =
            serde_json::from_str(&raw_json).unwrap_or_default();
        let trimmed = emoji.trim();
        if trimmed.is_empty() {
            map.remove(sender_key);
        } else {
            map.insert(sender_key.to_string(), trimmed.to_string());
        }
        let updated_json = serde_json::to_string(&map).unwrap_or_else(|_| "{}".into());
        conn.execute(
            "UPDATE wa_messages SET reactions_json = ?3 WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, msg_id, updated_json],
        )
        .map_err(storage_err)?;
        Ok(true)
    }

    pub fn upgrade_status(&self, ids: &[String], status: &str) -> Result<usize, KilatError> {
        let rank = status_rank(status);
        let conn = self.lock();
        let mut changed = 0;
        for id in ids {
            let current: Option<String> = conn
                .query_row(
                    "SELECT status FROM wa_messages WHERE id = ?1 AND from_me = 1 LIMIT 1",
                    params![id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(storage_err)?;
            if let Some(cur) = current {
                if status_rank(&cur) < rank {
                    changed += conn
                        .execute(
                            "UPDATE wa_messages SET status = ?2 WHERE id = ?1 AND from_me = 1",
                            params![id, status],
                        )
                        .map_err(storage_err)?;
                }
            }
        }
        Ok(changed)
    }

    pub fn list_messages(
        &self,
        chat_jid: &str,
        limit: u32,
        before_ts: Option<i64>,
    ) -> Result<Vec<WaMessage>, KilatError> {
        let conn = self.lock();
        let lim = limit.clamp(1, 1000);
        if let Some(cursor) = before_ts {
            let mut stmt = conn
                .prepare(
                    "SELECT id, chat_jid, sender_jid, sender_name, from_me, body, ts, status,
                            media_kind, media_mime, media_name, media_size,
                            quoted_id, quoted_sender, quoted_text, reactions_json, is_edited,
                            deleted_original_body
                     FROM (SELECT *, rowid AS rid FROM wa_messages WHERE chat_jid = ?1 AND ts < ?3
                           ORDER BY ts DESC, rowid DESC LIMIT ?2)
                     ORDER BY ts ASC, rid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![chat_jid, lim, cursor], row_to_message)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, chat_jid, sender_jid, sender_name, from_me, body, ts, status,
                            media_kind, media_mime, media_name, media_size,
                            quoted_id, quoted_sender, quoted_text, reactions_json, is_edited,
                            deleted_original_body
                     FROM (SELECT *, rowid AS rid FROM wa_messages WHERE chat_jid = ?1
                           ORDER BY ts DESC, rowid DESC LIMIT ?2)
                     ORDER BY ts ASC, rid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![chat_jid, lim], row_to_message)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        }
    }

    pub fn get_message(&self, chat_jid: &str, id: &str) -> Result<Option<WaMessage>, KilatError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT id, chat_jid, sender_jid, sender_name, from_me, body, ts, status,
                    media_kind, media_mime, media_name, media_size,
                    quoted_id, quoted_sender, quoted_text, reactions_json, is_edited,
                    deleted_original_body
             FROM wa_messages WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, id],
            row_to_message,
        )
        .optional()
        .map_err(storage_err)
    }

    pub fn media_proto(&self, chat_jid: &str, id: &str) -> Result<Option<Vec<u8>>, KilatError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT media_proto FROM wa_messages WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, id],
            |r| r.get::<_, Option<Vec<u8>>>(0),
        )
        .optional()
        .map(|o| o.flatten())
        .map_err(storage_err)
    }

    pub fn search(&self, raw_query: &str, limit: u32) -> Result<Vec<WaSearchHit>, KilatError> {
        let terms: Vec<String> = raw_query
            .split_whitespace()
            .filter_map(|t| {
                let cleaned: String = t.chars().filter(|c| c.is_alphanumeric()).collect();
                (!cleaned.is_empty()).then(|| format!("\"{cleaned}\"*"))
            })
            .take(8)
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let fts = terms.join(" ");
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.chat_jid,
                        COALESCE(NULLIF(c.name, ''), NULLIF(ct.full_name, ''), NULLIF(ct.push_name, '')),
                        m.sender_name, m.body, m.ts, m.from_me
                 FROM wa_messages_fts f
                 JOIN wa_messages m ON m.rowid = f.rowid
                 LEFT JOIN wa_chats c ON c.jid = m.chat_jid
                 LEFT JOIN wa_contacts ct ON ct.jid = m.chat_jid
                 WHERE wa_messages_fts MATCH ?1
                 ORDER BY m.ts DESC LIMIT ?2",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![fts, limit.clamp(1, 500)], |r| {
                let chat_jid: String = r.get(1)?;
                let title: Option<String> = r.get(2)?;
                let from_me: bool = r.get::<_, i64>(6)? != 0;
                let sender: String = r.get(3)?;
                Ok(WaSearchHit {
                    message_id: r.get(0)?,
                    chat_title: title
                        .unwrap_or_else(|| fallback_title(&chat_jid, chat_jid.ends_with("@g.us"))),
                    chat_jid,
                    sender_name: if from_me { "Anda".into() } else { sender },
                    body_text: r.get(4)?,
                    timestamp: r.get(5)?,
                })
            })
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    pub fn wipe_all(&self) -> Result<(), KilatError> {
        self.lock()
            .execute_batch(
                "DELETE FROM wa_messages; DELETE FROM wa_chats; DELETE FROM wa_contacts; DELETE FROM wa_jid_alias;
                 INSERT INTO wa_messages_fts(wa_messages_fts) VALUES ('rebuild');
                 PRAGMA wal_checkpoint(TRUNCATE);",
            )
            .map_err(storage_err)
    }
}

fn aggregate_reactions(raw_json: &str) -> Vec<WaReaction> {
    if raw_json.is_empty() || raw_json == "{}" {
        return Vec::new();
    }
    let map: BTreeMap<String, String> = serde_json::from_str(raw_json).unwrap_or_default();
    let mut counts: BTreeMap<String, (u32, bool)> = BTreeMap::new();
    for (sender, emoji) in map {
        let entry = counts.entry(emoji).or_insert((0, false));
        entry.0 += 1;
        if sender == "me" {
            entry.1 = true;
        }
    }
    counts
        .into_iter()
        .map(|(emoji, (count, from_me))| WaReaction {
            emoji,
            count,
            from_me,
        })
        .collect()
}

fn row_to_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<WaMessage> {
    let reactions_raw: String = r.get(15)?;
    Ok(WaMessage {
        id: r.get(0)?,
        chat_jid: r.get(1)?,
        sender_jid: r.get(2)?,
        sender_name: r.get(3)?,
        is_from_me: r.get::<_, i64>(4)? != 0,
        body_text: r.get(5)?,
        timestamp: r.get(6)?,
        status: r.get(7)?,
        media_kind: r.get(8)?,
        media_mime: r.get(9)?,
        media_file_name: r.get(10)?,
        media_size: r.get(11)?,
        quoted_id: r.get(12)?,
        quoted_sender: r.get(13)?,
        quoted_text: r.get(14)?,
        reactions: aggregate_reactions(&reactions_raw),
        is_edited: r.get::<_, i64>(16)? != 0,
        deleted_original_body: r.get(17)?,
    })
}

/// Pure 2-way streak calculation + 84-day heatmap builder.
fn calculate_streak_info(
    chat_jid: String,
    days: &[(i64, i64, i64, i64)],
    today_day: i64,
) -> WaStreakInfo {
    let mut heatmap_counts = vec![0u32; 84];
    let mut two_way_days: Vec<i64> = Vec::new();
    let mut total_days: u32 = 0;

    for &(day, out_cnt, in_cnt, total_cnt) in days {
        total_days = total_days.saturating_add(1);
        let diff = today_day - day;
        if (0..84).contains(&diff) {
            let idx = (83 - diff) as usize;
            heatmap_counts[idx] = heatmap_counts[idx].saturating_add(total_cnt.max(0) as u32);
        }
        // Strict 2-way rule: both sides must send at least 1 message on that calendar day.
        if out_cnt > 0 && in_cnt > 0 {
            two_way_days.push(day);
        }
    }

    let mut best_days: u32 = 0;
    let mut run: u32 = 0;
    let mut prev: Option<i64> = None;
    for &d in &two_way_days {
        if prev == Some(d - 1) {
            run += 1;
        } else if prev != Some(d) {
            run = 1;
        }
        if run > best_days {
            best_days = run;
        }
        prev = Some(d);
    }

    let active_today = two_way_days.last() == Some(&today_day);
    let active_yesterday = two_way_days.iter().rev().any(|&d| d == today_day - 1);

    let mut current_days: u32 = 0;
    let anchor = if active_today {
        Some(today_day)
    } else if active_yesterday {
        Some(today_day - 1)
    } else {
        None
    };

    if let Some(mut expected) = anchor {
        for &d in two_way_days.iter().rev() {
            if d == expected {
                current_days += 1;
                expected -= 1;
            } else if d < expected {
                break;
            }
        }
    }

    let at_risk = !active_today && current_days > 0;

    WaStreakInfo {
        chat_jid,
        current_days,
        best_days,
        total_days,
        active_today,
        at_risk,
        heatmap_counts,
    }
}

fn resolve_alias(conn: &Connection, jid: &str) -> String {
    if !jid.ends_with("@lid") {
        return jid.to_string();
    }
    conn.query_row(
        "SELECT pn FROM wa_jid_alias WHERE lid = ?1",
        params![jid],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or_else(|| jid.to_string())
}

impl WaStore {
    /// Marks or updates a contact in the local encrypted Inner Circle ("Lingkaran Dalam").
    pub fn set_inner_circle(
        &self,
        chat_jid: &str,
        safe_word_hint: &str,
        backup_jid: &str,
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        let backup = if backup_jid.trim().is_empty() {
            String::new()
        } else {
            resolve_alias(&conn, backup_jid.trim())
        };
        conn.execute(
            "INSERT INTO wa_trusted_circle (chat_jid, safe_word_hint, backup_jid, added_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(chat_jid) DO UPDATE SET
               safe_word_hint = excluded.safe_word_hint,
               backup_jid     = excluded.backup_jid",
            params![jid, safe_word_hint.trim(), backup, now_ms()],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn remove_inner_circle(&self, chat_jid: &str) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        conn.execute(
            "DELETE FROM wa_trusted_circle WHERE chat_jid = ?1",
            params![jid],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn list_inner_circle(&self) -> Result<Vec<InnerCircleEntry>, KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare(
                "SELECT chat_jid, safe_word_hint, backup_jid, added_at
                 FROM wa_trusted_circle ORDER BY added_at DESC",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(InnerCircleEntry {
                    chat_jid: r.get(0)?,
                    safe_word_hint: r.get(1)?,
                    backup_jid: r.get(2)?,
                    added_at: r.get(3)?,
                })
            })
            .map_err(storage_err)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Flags a phone number / JID on the local Watchlist ("Waspada").
    pub fn flag_watchlist(&self, chat_jid: &str, note: &str) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        conn.execute(
            "INSERT INTO wa_watchlist (chat_jid, note, flagged_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(chat_jid) DO UPDATE SET
               note       = excluded.note,
               flagged_at = excluded.flagged_at",
            params![jid, note.trim(), now_ms()],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn remove_watchlist(&self, chat_jid: &str) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        conn.execute("DELETE FROM wa_watchlist WHERE chat_jid = ?1", params![jid])
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn list_watchlist(&self) -> Result<Vec<WatchlistEntry>, KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let mut stmt = conn
            .prepare("SELECT chat_jid, note, flagged_at FROM wa_watchlist ORDER BY flagged_at DESC")
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(WatchlistEntry {
                    chat_jid: r.get(0)?,
                    note: r.get(1)?,
                    flagged_at: r.get(2)?,
                })
            })
            .map_err(storage_err)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    /// Evaluates a caller/sender JID offline using local contact, history, mutual group,
    /// inner-circle, and watchlist signals stored inside SQLCipher.
    pub fn evaluate_caller_trust(&self, chat_jid: &str) -> CallerTrustReport {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);

        let has_saved_name: bool = conn
            .query_row(
                "SELECT COALESCE(full_name, '') FROM wa_contacts WHERE jid = ?1",
                params![jid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|n| !n.trim().is_empty())
            .unwrap_or(false);

        let (message_count, oldest_ts): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(MIN(ts), 0) FROM wa_messages WHERE chat_jid = ?1",
                params![jid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));

        let oldest_message_age_days = if oldest_ts > 0 {
            ((now_ms() - oldest_ts).max(0)) / 86_400_000
        } else {
            0
        };

        let mutual_group_names: Vec<String> = conn
            .prepare(
                "SELECT DISTINCT COALESCE(NULLIF(c.name, ''), 'Grup WhatsApp')
                 FROM wa_messages m
                 JOIN wa_chats c ON c.jid = m.chat_jid
                 WHERE c.is_group = 1 AND m.sender_jid = ?1
                 LIMIT 5",
            )
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map(params![jid], |r| r.get::<_, String>(0))
                    .ok()
                    .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();

        let inner_circle: Option<InnerCircleEntry> = conn
            .query_row(
                "SELECT chat_jid, safe_word_hint, backup_jid, added_at
                 FROM wa_trusted_circle WHERE chat_jid = ?1",
                params![jid],
                |r| {
                    Ok(InnerCircleEntry {
                        chat_jid: r.get(0)?,
                        safe_word_hint: r.get(1)?,
                        backup_jid: r.get(2)?,
                        added_at: r.get(3)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten();

        let watchlist: Option<WatchlistEntry> = conn
            .query_row(
                "SELECT chat_jid, note, flagged_at FROM wa_watchlist WHERE chat_jid = ?1",
                params![jid],
                |r| {
                    Ok(WatchlistEntry {
                        chat_jid: r.get(0)?,
                        note: r.get(1)?,
                        flagged_at: r.get(2)?,
                    })
                },
            )
            .optional()
            .ok()
            .flatten();

        compute_caller_trust(CallerSignals {
            chat_jid: jid,
            has_saved_name,
            message_count,
            oldest_message_age_days,
            mutual_group_names,
            inner_circle,
            watchlist,
        })
    }

    // ------------------------------------------------------------------------
    // Safe Vault Suite (Edit History, Evidence Vault, Dossier & Auto-Prune)
    // ------------------------------------------------------------------------

    pub fn list_message_revisions(
        &self,
        chat_jid: &str,
        message_id: &str,
    ) -> Result<Vec<MessageRevision>, KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        let mut stmt = conn
            .prepare(
                "SELECT message_id, chat_jid, old_body, edited_at
                 FROM wa_message_revisions
                 WHERE chat_jid = ?1 AND message_id = ?2
                 ORDER BY edited_at DESC",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![jid, message_id], |r| {
                Ok(MessageRevision {
                    message_id: r.get(0)?,
                    chat_jid: r.get(1)?,
                    old_body: r.get(2)?,
                    edited_at: r.get(3)?,
                })
            })
            .map_err(storage_err)?;
        Ok(rows.filter_map(Result::ok).collect())
    }

    pub fn save_evidence_item(
        &self,
        chat_jid: &str,
        message_id: &str,
        tag: &str,
        note: &str,
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        let clean_tag = if tag.trim().is_empty() {
            "Penting"
        } else {
            tag.trim()
        };
        conn.execute(
            "INSERT INTO wa_evidence_vault(chat_jid, message_id, tag, note, saved_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(chat_jid, message_id) DO UPDATE SET
               tag = excluded.tag,
               note = excluded.note",
            params![jid, message_id, clean_tag, note.trim(), now_ms()],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn remove_evidence_item(&self, chat_jid: &str, message_id: &str) -> Result<(), KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        conn.execute(
            "DELETE FROM wa_evidence_vault WHERE chat_jid = ?1 AND message_id = ?2",
            params![jid, message_id],
        )
        .map_err(storage_err)?;
        Ok(())
    }

    pub fn list_vault_items(&self, filter: &str, query: &str) -> Result<Vec<VaultItem>, KilatError> {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let q_lower = query.trim().to_ascii_lowercase();
        let mut items: Vec<VaultItem> = Vec::new();

        // 1. Deleted messages & media (Anti-Delete Vault)
        if filter == "all" || filter == "deleted" {
            let mut stmt = conn
                .prepare(
                    "SELECT m.chat_jid, COALESCE(NULLIF(c.name, ''), m.chat_jid),
                            m.sender_name, m.id, COALESCE(m.deleted_original_body, ''),
                            m.body, m.media_kind, m.media_name, m.ts
                     FROM wa_messages m
                     LEFT JOIN wa_chats c ON c.jid = m.chat_jid
                     WHERE m.deleted_original_body IS NOT NULL
                     ORDER BY m.ts DESC LIMIT 200",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultItem {
                        kind: "deleted".into(),
                        chat_jid: r.get(0)?,
                        chat_title: r.get(1)?,
                        sender_name: r.get(2)?,
                        message_id: r.get(3)?,
                        original_text: r.get(4)?,
                        current_text: r.get(5)?,
                        media_kind: r.get(6)?,
                        media_file_name: r.get(7)?,
                        tag: "Dihapus".into(),
                        note: String::new(),
                        timestamp: r.get(8)?,
                    })
                })
                .map_err(storage_err)?;
            items.extend(rows.filter_map(Result::ok));
        }

        // 2. Edited message revisions (Edit History Vault)
        if filter == "all" || filter == "edited" {
            let mut stmt = conn
                .prepare(
                    "SELECT rev.chat_jid, COALESCE(NULLIF(c.name, ''), rev.chat_jid),
                            COALESCE(m.sender_name, ''), rev.message_id,
                            rev.old_body, COALESCE(m.body, ''),
                            m.media_kind, m.media_name, rev.edited_at
                     FROM wa_message_revisions rev
                     LEFT JOIN wa_messages m ON m.chat_jid = rev.chat_jid AND m.id = rev.message_id
                     LEFT JOIN wa_chats c ON c.jid = rev.chat_jid
                     ORDER BY rev.edited_at DESC LIMIT 200",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultItem {
                        kind: "edited".into(),
                        chat_jid: r.get(0)?,
                        chat_title: r.get(1)?,
                        sender_name: r.get(2)?,
                        message_id: r.get(3)?,
                        original_text: r.get(4)?,
                        current_text: r.get(5)?,
                        media_kind: r.get(6)?,
                        media_file_name: r.get(7)?,
                        tag: "Diedit".into(),
                        note: String::new(),
                        timestamp: r.get(8)?,
                    })
                })
                .map_err(storage_err)?;
            items.extend(rows.filter_map(Result::ok));
        }

        // 3. Manually saved evidence items (Evidence Vault)
        if filter == "all" || filter == "evidence" {
            let mut stmt = conn
                .prepare(
                    "SELECT ev.chat_jid, COALESCE(NULLIF(c.name, ''), ev.chat_jid),
                            COALESCE(m.sender_name, ''), ev.message_id,
                            COALESCE(m.deleted_original_body, m.body, ''),
                            COALESCE(m.body, ''), m.media_kind, m.media_name,
                            ev.tag, ev.note, ev.saved_at
                     FROM wa_evidence_vault ev
                     LEFT JOIN wa_messages m ON m.chat_jid = ev.chat_jid AND m.id = ev.message_id
                     LEFT JOIN wa_chats c ON c.jid = ev.chat_jid
                     ORDER BY ev.saved_at DESC LIMIT 200",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultItem {
                        kind: "evidence".into(),
                        chat_jid: r.get(0)?,
                        chat_title: r.get(1)?,
                        sender_name: r.get(2)?,
                        message_id: r.get(3)?,
                        original_text: r.get(4)?,
                        current_text: r.get(5)?,
                        media_kind: r.get(6)?,
                        media_file_name: r.get(7)?,
                        tag: r.get(8)?,
                        note: r.get(9)?,
                        timestamp: r.get(10)?,
                    })
                })
                .map_err(storage_err)?;
            items.extend(rows.filter_map(Result::ok));
        }

        if !q_lower.is_empty() {
            items.retain(|it| {
                it.original_text.to_ascii_lowercase().contains(&q_lower)
                    || it.current_text.to_ascii_lowercase().contains(&q_lower)
                    || it.chat_title.to_ascii_lowercase().contains(&q_lower)
                    || it.sender_name.to_ascii_lowercase().contains(&q_lower)
                    || it.tag.to_ascii_lowercase().contains(&q_lower)
                    || it.note.to_ascii_lowercase().contains(&q_lower)
            });
        }
        items.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        Ok(items)
    }

    pub fn get_sender_dossier(&self, chat_jid: &str) -> SenderDossier {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let jid = resolve_alias(&conn, chat_jid);
        let country_hint = phone_country_hint(&jid);

        let (total_messages, first_seen_at, last_seen_at): (i64, i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(MIN(ts), 0), COALESCE(MAX(ts), 0)
                 FROM wa_messages WHERE chat_jid = ?1",
                params![jid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or((0, 0, 0));

        let incoming_messages: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM wa_messages WHERE chat_jid = ?1 AND from_me = 0",
                params![jid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let outgoing_messages = (total_messages - incoming_messages).max(0);

        let deleted_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM wa_messages
                 WHERE chat_jid = ?1 AND from_me = 0 AND deleted_original_body IS NOT NULL",
                params![jid],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let edited_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM wa_messages
                 WHERE chat_jid = ?1 AND from_me = 0 AND is_edited = 1",
                params![jid],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let link_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM wa_messages
                 WHERE chat_jid = ?1 AND from_me = 0 AND (body LIKE '%http://%' OR body LIKE '%https://%')",
                params![jid],
                |r| r.get(0),
            )
            .unwrap_or(0);

        let mutual_group_names: Vec<String> = conn
            .prepare(
                "SELECT DISTINCT COALESCE(NULLIF(c.name, ''), 'Grup WhatsApp')
                 FROM wa_messages m
                 JOIN wa_chats c ON c.jid = m.chat_jid
                 WHERE c.is_group = 1 AND m.sender_jid = ?1
                 LIMIT 8",
            )
            .ok()
            .and_then(|mut s| {
                s.query_map(params![jid], |r| r.get::<_, String>(0))
                    .ok()
                    .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();

        let name_history: Vec<NameHistoryEntry> = conn
            .prepare(
                "SELECT name, source, recorded_at
                 FROM wa_name_history WHERE jid = ?1
                 ORDER BY recorded_at DESC LIMIT 15",
            )
            .ok()
            .and_then(|mut s| {
                s.query_map(params![jid], |r| {
                    Ok(NameHistoryEntry {
                        name: r.get(0)?,
                        source: r.get(1)?,
                        recorded_at: r.get(2)?,
                    })
                })
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();

        let mut notes: Vec<String> = Vec::new();
        if name_history.len() >= 3 {
            notes.push("Akun ini tercatat beberapa kali mengganti nama tampilan.".into());
        }
        if deleted_count >= 3 {
            notes.push(format!(
                "Pengirim pernah menghapus {deleted_count} pesan di obrolan ini."
            ));
        }
        if link_count >= 5 {
            notes.push(format!("Pengirim sering mengirim tautan ({link_count} pesan)."));
        }
        if total_messages == 0 && mutual_group_names.is_empty() {
            notes.push("Tidak ada riwayat chat maupun grup bersama yang tercatat lokal.".into());
        }

        SenderDossier {
            chat_jid: jid,
            country_hint,
            first_seen_at,
            last_seen_at,
            total_messages,
            incoming_messages,
            outgoing_messages,
            deleted_count,
            edited_count,
            link_count,
            mutual_group_names,
            name_history,
            notes,
        }
    }

    /// Auto-prune old edit revisions and name logs to keep SQLCipher compact.
    pub fn prune_vault_older_than(&self, days: i64) -> Result<u32, KilatError> {
        if days <= 0 {
            return Ok(0);
        }
        let cutoff = now_ms() - days * 86_400_000;
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let n1 = conn
            .execute(
                "DELETE FROM wa_message_revisions WHERE edited_at < ?1",
                params![cutoff],
            )
            .map_err(storage_err)?;
        let n2 = conn
            .execute(
                "DELETE FROM wa_name_history WHERE recorded_at < ?1",
                params![cutoff],
            )
            .map_err(storage_err)?;
        let _ = conn.execute_batch("PRAGMA incremental_vacuum(200);");
        Ok((n1 + n2) as u32)
    }
}

/// Ultra-fast offline Indonesian/English commitment & deadline detector (< 0.1 ms, zero AI model).
pub fn detect_promise_hint(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.len() < 8 || lower.len() > 600 {
        return None;
    }
    const PATTERNS: &[(&str, &str)] = &[
        ("besok", "Besok"),
        ("lusa", "Lusa"),
        ("nanti malam", "Nanti malam"),
        ("deadline", "Deadline"),
        ("jangan lupa", "Pengingat"),
        ("transfer", "Transfer"),
        ("janji", "Janji"),
        ("tomorrow", "Tomorrow"),
        ("tonight", "Tonight"),
        ("remind me", "Reminder"),
        ("bayar", "Pembayaran"),
        ("kirim file", "Kirim file"),
        ("ketemuan", "Ketemuan"),
    ];
    for &(needle, hint) in PATTERNS {
        if lower.contains(needle) {
            return Some(hint);
        }
    }
    None
}

pub fn fallback_title(jid: &str, is_group: bool) -> String {
    if is_group {
        return "Grup WhatsApp".into();
    }
    let user = jid.split('@').next().unwrap_or(jid);
    let user = user.split(':').next().unwrap_or(user);
    if jid.ends_with("@s.whatsapp.net") && user.chars().all(|c| c.is_ascii_digit()) {
        format!("+{user}")
    } else if jid.ends_with("@lid") {
        "Kontak WhatsApp".into()
    } else {
        user.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (WaStore, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("kilat-wa-test-{}", uuid::Uuid::new_v4()));
        let store = WaStore::open(&dir.join("wa.db"), &[7u8; 32]).unwrap();
        (store, dir)
    }

    fn msg(chat: &str, id: &str, body: &str, ts: i64, from_me: bool) -> NewWaMessage {
        NewWaMessage {
            id: id.into(),
            chat_jid: chat.into(),
            sender_jid: chat.into(),
            sender_name: "Budi".into(),
            is_from_me: from_me,
            body_text: body.into(),
            timestamp: ts,
            status: if from_me { "sent".into() } else { "received".into() },
            ..Default::default()
        }
    }

    #[test]
    fn insert_dedup_list_pagination_reactions_and_search() {
        let (s, dir) = temp_store();
        let chat = "628123@s.whatsapp.net";
        s.upsert_chat(chat, None, false, Some(0), 0, None, None).unwrap();
        assert!(s.insert_message(&msg(chat, "A", "halo apa kabar", 1000, false)).unwrap());
        assert!(!s.insert_message(&msg(chat, "A", "halo apa kabar", 1000, false)).unwrap());
        assert!(s.insert_message(&msg(chat, "B", "baik terima kasih", 2000, true)).unwrap());
        assert!(s.insert_message(&msg(chat, "C", "sampai jumpa", 3000, false)).unwrap());

        // Pagination cursor
        let latest2 = s.list_messages(chat, 2, None).unwrap();
        assert_eq!(latest2.len(), 2);
        assert_eq!(latest2[0].id, "B");
        let older = s.list_messages(chat, 10, Some(latest2[0].timestamp)).unwrap();
        assert_eq!(older.len(), 1);
        assert_eq!(older[0].id, "A");

        // Reactions merge & remove
        assert!(s.apply_reaction(chat, "B", "me", "👍").unwrap());
        assert!(s.apply_reaction(chat, "B", "peer", "👍").unwrap());
        assert!(s.apply_reaction(chat, "B", "other", "❤️").unwrap());
        let b = s.get_message(chat, "B").unwrap().unwrap();
        assert_eq!(b.reactions.len(), 2);
        assert_eq!(b.reactions.iter().find(|r| r.emoji == "👍").unwrap().count, 2);
        assert!(b.reactions.iter().find(|r| r.emoji == "👍").unwrap().from_me);
        s.apply_reaction(chat, "B", "me", "").unwrap();
        let b2 = s.get_message(chat, "B").unwrap().unwrap();
        assert_eq!(b2.reactions.iter().find(|r| r.emoji == "👍").unwrap().count, 1);
        assert!(!b2.reactions.iter().find(|r| r.emoji == "👍").unwrap().from_me);

        // Chat flags + WAL checkpoint
        s.set_chat_pinned(chat, true).unwrap();
        s.set_chat_muted(chat, true).unwrap();
        s.checkpoint_wal();
        let chats = s.list_chats().unwrap();
        assert!(chats[0].pinned);
        assert!(chats[0].muted);

        assert_eq!(s.search("terima", 10).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lid_alias_folds_chat() {
        let (s, dir) = temp_store();
        let lid = "999@lid";
        let pn = "628555@s.whatsapp.net";
        s.upsert_chat(lid, None, false, Some(2), 10, None, None).unwrap();
        s.insert_message(&msg(lid, "X", "pesan", 10, false)).unwrap();
        s.put_alias(lid, pn).unwrap();
        assert_eq!(s.canonical_jid(lid), pn);
        let chats = s.list_chats().unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].jid, pn);
        assert_eq!(s.list_messages(pn, 10, None).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn database_is_encrypted_at_rest() {
        let (s, dir) = temp_store();
        s.put_push_name("1@s.whatsapp.net", "Rahasia").unwrap();
        drop(s);
        let raw = std::fs::read(dir.join("wa.db")).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"));
        assert!(WaStore::open(&dir.join("wa.db"), &[8u8; 32]).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn two_way_streak_heatmap_memory_card_and_promise_radar() {
        let (s, dir) = temp_store();
        let chat = "628999@s.whatsapp.net";
        s.upsert_chat(chat, Some("Raka"), false, Some(0), 0, None, None).unwrap();

        let now = now_ms();
        let day_ms: i64 = 86_400_000;
        // Day -2: both ways
        s.insert_message(&msg(chat, "d2_in", "hai", now - 2 * day_ms, false)).unwrap();
        s.insert_message(&msg(chat, "d2_out", "halo", now - 2 * day_ms + 1000, true)).unwrap();
        // Day -1: both ways
        s.insert_message(&msg(chat, "d1_in", "besok ketemuan ya", now - day_ms, false)).unwrap();
        s.insert_message(&msg(chat, "d1_out", "oke siap", now - day_ms + 1000, true)).unwrap();
        // Today: only incoming -> streak should be 2 and at_risk = true!
        s.insert_message(&msg(chat, "d0_in", "udah siap?", now, false)).unwrap();

        let st = s.get_streak(chat, 0).unwrap();
        assert_eq!(st.current_days, 2);
        assert_eq!(st.best_days, 2);
        assert!(!st.active_today);
        assert!(st.at_risk);
        assert_eq!(st.heatmap_counts.len(), 84);
        assert_eq!(st.heatmap_counts[83], 1);

        // Now reply today -> active_today = true, current_days = 3!
        s.insert_message(&msg(chat, "d0_out", "otw!", now + 100, true)).unwrap();
        let st2 = s.get_streak(chat, 0).unwrap();
        assert_eq!(st2.current_days, 3);
        assert!(st2.active_today);
        assert!(!st2.at_risk);

        // Memory card
        s.save_memory_note(chat, "Suka kopi susu", true).unwrap();
        let card = s.get_memory_card(chat);
        assert_eq!(card.private_note, "Suka kopi susu");
        assert!(card.pin_note);

        // Promise auto-radar
        assert_eq!(detect_promise_hint("besok ketemuan ya"), Some("Besok"));
        assert_eq!(detect_promise_hint("haha iya"), None);
        let p = s.add_promise("p1", chat, Some("d1_in"), "besok ketemuan ya", "Besok").unwrap();
        assert!(p.is_some());
        assert_eq!(s.list_promises().unwrap().len(), 1);
        s.toggle_promise("p1", true).unwrap();
        assert!(s.list_promises().unwrap()[0].done);

        let _ = std::fs::remove_dir_all(dir);
    }
}
