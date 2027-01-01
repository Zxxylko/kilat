//! SQLCipher AES-256 encrypted client database + FTS5 full-text search + OpenMLS KV store.
//!
//! Matches `replica/schema.sql` Part B and enforces:
//! - Opening without the 32-byte Keychain master key always fails.
//! - FTS5 external-content triggers keep offline search fast (< 100 ms for 10k messages)
//!   and immune to duplicate `msg_id` deliveries.
//! - `offline_outbox` persists encrypted MLS frames while disconnected.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use kilat_proto::{ConversationKind, DeliveryStatus, EnvelopeKind};
use rusqlite::{params, Connection, OptionalExtension};
use zeroize::Zeroizing;

use crate::crypto::StoredDeviceIdentityKey;
use crate::error::KilatError;

const NS_OPENMLS: &str = "openmls_v1";
const NS_IDENTITY: &str = "device_identity_v1";
const KEY_ED25519: &[u8] = b"ed25519_keypair";

#[derive(Debug, Clone, uniffi::Record)]
pub struct AccountSummary {
    pub user_id: String,
    pub device_id: String,
    pub handle: String,
    pub display_name: String,
    pub server_url: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ContactRecord {
    pub user_id: String,
    pub handle: String,
    pub display_name: String,
    pub identity_pub_hex: String,
    pub verified: bool,
    pub key_changed: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ConversationSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub peer_user_id: Option<String>,
    pub peer_handle: Option<String>,
    pub disappear_secs: Option<i64>,
    pub unread_count: i64,
    pub last_message_at: Option<i64>,
    pub last_preview: Option<String>,
    pub key_changed_warning: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AttachmentSummary {
    pub id: String,
    pub message_id: String,
    pub blob_id: String,
    pub file_name: String,
    pub mime_type: String,
    pub byte_size: i64,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MessageRecord {
    pub id: String,
    pub conversation_id: String,
    pub sender_user_id: String,
    pub is_outgoing: bool,
    pub body_text: String,
    pub reply_to_id: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub attachment: Option<AttachmentSummary>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SearchHit {
    pub message_id: String,
    pub conversation_id: String,
    pub sender_user_id: String,
    pub body_text: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct OutboxFrameRow {
    pub id: i64,
    pub msg_id: String,
    pub message_record_id: Option<String>,
    pub to_device_id: String,
    pub group_id_hash: String,
    pub kind: EnvelopeKind,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct StoredAttachmentSecrets {
    pub summary: AttachmentSummary,
    pub file_key: Zeroizing<[u8; 32]>,
    pub nonce: [u8; 12],
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after unix epoch")
        .as_millis() as i64
}

pub struct EncryptedStorage {
    conn: Mutex<Connection>,
}

impl EncryptedStorage {
    /// Opens (or creates) an AES-256 SQLCipher database unlocked with `master_key`.
    pub fn open(path: &Path, master_key: &[u8; 32]) -> Result<Self, KilatError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| KilatError::StorageError {
                detail: format!("failed to create local db directory: {e}"),
            })?;
        }
        let conn = Connection::open(path).map_err(|e| KilatError::StorageError {
            detail: format!("failed to open SQLCipher file: {e}"),
        })?;

        // Format raw 256-bit hex key inside Zeroizing<String> so key hex is scrubbed on drop.
        let key_hex = Zeroizing::new(hex::encode(master_key));
        let pragma_sql = Zeroizing::new(format!(
            "PRAGMA key = \"x'{}'\"; PRAGMA cipher_memory_security = ON;",
            *key_hex
        ));
        conn.execute_batch(&pragma_sql)
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to apply SQLCipher master key: {e}"),
            })?;

        // Verify decryption immediately; wrong key or unencrypted mismatch fails right here.
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master;", [], |r| r.get(0))
            .map_err(|_| KilatError::StorageError {
                detail: "SQLCipher key verification failed (invalid master key or corrupt database)"
                    .into(),
            })?;

        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;
            PRAGMA cache_size = -2048;
            PRAGMA secure_delete = ON;

            CREATE TABLE IF NOT EXISTS local_account (
                id              INTEGER PRIMARY KEY CHECK (id = 1),
                user_id         TEXT NOT NULL,
                device_id       TEXT NOT NULL,
                handle          TEXT NOT NULL,
                display_name    TEXT NOT NULL,
                server_url      TEXT NOT NULL,
                created_at      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS contacts (
                user_id         TEXT PRIMARY KEY,
                handle          TEXT NOT NULL UNIQUE,
                display_name    TEXT NOT NULL,
                identity_pub    BLOB NOT NULL,
                verified        INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1)),
                key_changed     INTEGER NOT NULL DEFAULT 0 CHECK (key_changed IN (0, 1)),
                updated_at      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS contact_devices (
                device_id       TEXT PRIMARY KEY,
                user_id         TEXT NOT NULL REFERENCES contacts(user_id) ON DELETE CASCADE,
                device_name     TEXT NOT NULL,
                identity_pub    BLOB NOT NULL,
                updated_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_contact_devices_user ON contact_devices(user_id);

            CREATE TABLE IF NOT EXISTS conversations (
                id              TEXT PRIMARY KEY,
                group_id_hash   TEXT NOT NULL UNIQUE,
                kind            TEXT NOT NULL CHECK (kind IN ('dm', 'group')),
                title           TEXT NOT NULL,
                peer_user_id    TEXT REFERENCES contacts(user_id) ON DELETE SET NULL,
                disappear_secs  INTEGER,
                unread_count    INTEGER NOT NULL DEFAULT 0,
                last_commit_seq INTEGER NOT NULL DEFAULT 0,
                last_message_at INTEGER,
                last_preview    TEXT,
                created_at      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_conv_sort ON conversations(last_message_at DESC);

            CREATE TABLE IF NOT EXISTS conversation_devices (
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                device_id       TEXT NOT NULL,
                PRIMARY KEY (conversation_id, device_id)
            );

            CREATE TABLE IF NOT EXISTS messages (
                id              TEXT PRIMARY KEY,
                conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
                sender_user_id  TEXT NOT NULL,
                is_outgoing     INTEGER NOT NULL CHECK (is_outgoing IN (0, 1)),
                body_text       TEXT NOT NULL,
                reply_to_id     TEXT REFERENCES messages(id) ON DELETE SET NULL,
                status          TEXT NOT NULL CHECK (status IN ('queued', 'sent', 'delivered', 'read', 'failed')),
                created_at      INTEGER NOT NULL,
                expires_at      INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_msg_conv_time ON messages(conversation_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_msg_status ON messages(status) WHERE status = 'queued';

            CREATE TABLE IF NOT EXISTS attachments (
                id              TEXT PRIMARY KEY,
                message_id      TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
                blob_id         TEXT NOT NULL,
                file_name       TEXT NOT NULL,
                mime_type       TEXT NOT NULL,
                byte_size       INTEGER NOT NULL,
                sha256_hex      TEXT NOT NULL,
                file_key        BLOB NOT NULL,
                nonce           BLOB NOT NULL,
                local_path      TEXT,
                created_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_attach_msg ON attachments(message_id);

            CREATE TABLE IF NOT EXISTS mls_kv_store (
                namespace       TEXT NOT NULL,
                key_bytes       BLOB NOT NULL,
                value_bytes     BLOB NOT NULL,
                PRIMARY KEY (namespace, key_bytes)
            );

            CREATE TABLE IF NOT EXISTS offline_outbox (
                id                INTEGER PRIMARY KEY AUTOINCREMENT,
                msg_id            TEXT NOT NULL UNIQUE,
                message_record_id TEXT,
                to_device_id      TEXT NOT NULL,
                group_id_hash     TEXT NOT NULL,
                kind              TEXT NOT NULL CHECK (kind IN ('welcome', 'commit', 'app')),
                ciphertext        BLOB NOT NULL,
                created_at        INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS processed_envelopes (
                dedup_key         TEXT PRIMARY KEY,
                processed_at      INTEGER NOT NULL
            );

            CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                body_text,
                content='messages',
                content_rowid='rowid'
            );

            CREATE TRIGGER IF NOT EXISTS messages_ai AFTER INSERT ON messages BEGIN
                INSERT INTO messages_fts(rowid, body_text) VALUES (new.rowid, new.body_text);
            END;
            CREATE TRIGGER IF NOT EXISTS messages_ad AFTER DELETE ON messages BEGIN
                INSERT INTO messages_fts(messages_fts, rowid, body_text) VALUES ('delete', old.rowid, old.body_text);
            END;
            CREATE TRIGGER IF NOT EXISTS messages_au AFTER UPDATE OF body_text ON messages BEGIN
                INSERT INTO messages_fts(messages_fts, rowid, body_text) VALUES ('delete', old.rowid, old.body_text);
                INSERT INTO messages_fts(rowid, body_text) VALUES (new.rowid, new.body_text);
            END;
            ",
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to migrate SQLCipher schema: {e}"),
        })?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ========================================================================
    // Local Account & Encrypted Key Material
    // ========================================================================

    pub fn save_local_account(&self, acct: &AccountSummary) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "INSERT INTO local_account (id, user_id, device_id, handle, display_name, server_url, created_at)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                 user_id = excluded.user_id,
                 device_id = excluded.device_id,
                 handle = excluded.handle,
                 display_name = excluded.display_name,
                 server_url = excluded.server_url",
            params![
                acct.user_id,
                acct.device_id,
                acct.handle,
                acct.display_name,
                acct.server_url,
                acct.created_at
            ],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to save local account: {e}"),
        })?;
        Ok(())
    }

    pub fn get_local_account(&self) -> Result<Option<AccountSummary>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT user_id, device_id, handle, display_name, server_url, created_at
             FROM local_account WHERE id = 1",
            [],
            |r| {
                Ok(AccountSummary {
                    user_id: r.get(0)?,
                    device_id: r.get(1)?,
                    handle: r.get(2)?,
                    display_name: r.get(3)?,
                    server_url: r.get(4)?,
                    created_at: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to query local account: {e}"),
        })
    }

    pub fn save_device_identity_key(
        &self,
        key: &StoredDeviceIdentityKey,
    ) -> Result<(), KilatError> {
        let serialized = Zeroizing::new(serde_json::to_vec(key).map_err(|e| {
            KilatError::StorageError {
                detail: format!("failed to encode device identity key: {e}"),
            }
        })?);
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "INSERT INTO mls_kv_store (namespace, key_bytes, value_bytes)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(namespace, key_bytes) DO UPDATE SET value_bytes = excluded.value_bytes",
            params![NS_IDENTITY, KEY_ED25519, serialized.as_slice()],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to persist device identity key: {e}"),
        })?;
        Ok(())
    }

    pub fn load_device_identity_key(&self) -> Result<Option<StoredDeviceIdentityKey>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let raw: Option<Vec<u8>> = conn
            .query_row(
                "SELECT value_bytes FROM mls_kv_store WHERE namespace = ?1 AND key_bytes = ?2",
                params![NS_IDENTITY, KEY_ED25519],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to load device identity key: {e}"),
            })?;
        let Some(bytes) = raw else {
            return Ok(None);
        };
        let zeroized = Zeroizing::new(bytes);
        let parsed = serde_json::from_slice(&zeroized).map_err(|e| KilatError::StorageError {
            detail: format!("corrupt stored device identity key: {e}"),
        })?;
        Ok(Some(parsed))
    }

    pub fn load_openmls_kv(&self) -> Result<HashMap<Vec<u8>, Vec<u8>>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare("SELECT key_bytes, value_bytes FROM mls_kv_store WHERE namespace = ?1")
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to prepare OpenMLS KV query: {e}"),
            })?;
        let rows = stmt
            .query_map(params![NS_OPENMLS], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read OpenMLS KV store: {e}"),
            })?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row.map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode OpenMLS KV row: {e}"),
            })?;
            map.insert(k, v);
        }
        Ok(map)
    }

    pub fn save_openmls_kv(
        &self,
        entries: &[(Vec<u8>, Zeroizing<Vec<u8>>)],
    ) -> Result<(), KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("failed to begin OpenMLS KV transaction: {e}"),
        })?;
        tx.execute(
            "DELETE FROM mls_kv_store WHERE namespace = ?1",
            params![NS_OPENMLS],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to clear previous OpenMLS KV snapshot: {e}"),
        })?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO mls_kv_store (namespace, key_bytes, value_bytes) VALUES (?1, ?2, ?3)",
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed to prepare OpenMLS KV insert: {e}"),
                })?;
            for (k, v) in entries {
                stmt.execute(params![NS_OPENMLS, k, v.as_slice()])
                    .map_err(|e| KilatError::StorageError {
                        detail: format!("failed to insert OpenMLS KV entry: {e}"),
                    })?;
            }
        }
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("failed to commit OpenMLS KV snapshot: {e}"),
        })
    }

    pub fn is_envelope_processed(&self, dedup_key: &str) -> Result<bool, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let found: Option<i64> = conn
            .query_row(
                "SELECT processed_at FROM processed_envelopes WHERE dedup_key = ?1",
                params![dedup_key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to check processed_envelopes: {e}"),
            })?;
        Ok(found.is_some())
    }

    pub fn mark_envelope_processed(&self, dedup_key: &str) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "INSERT OR IGNORE INTO processed_envelopes (dedup_key, processed_at) VALUES (?1, ?2)",
            params![dedup_key, now_ms()],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to record processed envelope: {e}"),
        })?;
        Ok(())
    }

    // ========================================================================
    // Contacts & Identity Key Pinning / Key-Change Detection (Flow F04 / F05)
    // ========================================================================

    /// Upserts a contact + per-device Ed25519 identity key (`B-01`, `B-08`).
    /// - Never silently overwrites an already-pinned device key or contact key if a conflict occurs.
    /// - Supports multi-device contacts cleanly without false single-key collisions.
    ///
    /// Returns `true` if a key conflict/change was detected (`contacts.key_changed = 1`).
    pub fn upsert_contact_and_check_key(
        &self,
        user_id: &str,
        handle: &str,
        display_name: &str,
        identity_pub: &[u8; 32],
        device_id_opt: Option<(&str, &str)>,
    ) -> Result<bool, KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("contact tx error: {e}"),
        })?;
        let ts = now_ms();

        // Guard against handle collision across distinct user_ids (`B-01`).
        let handle_owner: Option<String> = tx
            .query_row(
                "SELECT user_id FROM contacts WHERE handle = ?1",
                params![handle],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("contact handle lookup error: {e}"),
            })?;
        if let Some(owner_id) = handle_owner {
            if owner_id != user_id {
                tx.execute(
                    "UPDATE contacts SET key_changed = 1, verified = 0, updated_at = ?1 WHERE user_id = ?2",
                    params![ts, owner_id],
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("contact handle conflict flag failed: {e}"),
                })?;
                tx.commit().map_err(|e| KilatError::StorageError {
                    detail: format!("contact conflict commit failed: {e}"),
                })?;
                return Ok(true);
            }
        }

        let existing: Option<(Vec<u8>, i64, i64)> = tx
            .query_row(
                "SELECT identity_pub, verified, key_changed FROM contacts WHERE user_id = ?1",
                params![user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("contact lookup error: {e}"),
            })?;

        let mut key_changed_flag = false;
        match (existing, device_id_opt) {
            (None, dev_opt) => {
                tx.execute(
                    "INSERT INTO contacts (user_id, handle, display_name, identity_pub, verified, key_changed, updated_at)
                     VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
                    params![user_id, handle, display_name, identity_pub.as_slice(), ts],
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("contact insert failed: {e}"),
                })?;
                if let Some((dev_id, dev_name)) = dev_opt {
                    tx.execute(
                        "INSERT INTO contact_devices (device_id, user_id, device_name, identity_pub, updated_at)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![dev_id, user_id, dev_name, identity_pub.as_slice(), ts],
                    )
                    .map_err(|e| KilatError::StorageError {
                        detail: format!("contact device insert failed: {e}"),
                    })?;
                }
            }
            (Some((_primary_pub, verified, prev_changed)), Some((dev_id, dev_name))) => {
                let existing_dev: Option<(String, Vec<u8>)> = tx
                    .query_row(
                        "SELECT user_id, identity_pub FROM contact_devices WHERE device_id = ?1",
                        params![dev_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(|e| KilatError::StorageError {
                        detail: format!("contact device lookup error: {e}"),
                    })?;

                match existing_dev {
                    Some((dev_owner, pinned_dev_pub)) => {
                        if dev_owner != user_id || pinned_dev_pub.as_slice() != identity_pub.as_slice() {
                            // Key changed on an already-pinned device: DO NOT overwrite pinned key!
                            key_changed_flag = true;
                            tx.execute(
                                "UPDATE contacts SET verified = 0, key_changed = 1, updated_at = ?1 WHERE user_id = ?2",
                                params![ts, user_id],
                            )
                            .map_err(|e| KilatError::StorageError {
                                detail: format!("contact device key change flag failed: {e}"),
                            })?;
                        } else {
                            key_changed_flag = prev_changed != 0;
                            tx.execute(
                                "UPDATE contacts SET handle = ?1, display_name = ?2, verified = ?3, updated_at = ?4 WHERE user_id = ?5",
                                params![handle, display_name, verified, ts, user_id],
                            )
                            .map_err(|e| KilatError::StorageError {
                                detail: format!("contact metadata update failed: {e}"),
                            })?;
                        }
                    }
                    None => {
                        // Additional device for the same user_id (`B-08`).
                        // Pin the new device; if contact was previously verified, reset `verified = 0`
                        // so the user re-verifies the multi-device Safety Number.
                        tx.execute(
                            "INSERT INTO contact_devices (device_id, user_id, device_name, identity_pub, updated_at)
                             VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![dev_id, user_id, dev_name, identity_pub.as_slice(), ts],
                        )
                        .map_err(|e| KilatError::StorageError {
                            detail: format!("contact additional device insert failed: {e}"),
                        })?;
                        key_changed_flag = prev_changed != 0;
                        tx.execute(
                            "UPDATE contacts SET handle = ?1, display_name = ?2, verified = 0, updated_at = ?3 WHERE user_id = ?4",
                            params![handle, display_name, ts, user_id],
                        )
                        .map_err(|e| KilatError::StorageError {
                            detail: format!("contact additional device metadata update failed: {e}"),
                        })?;
                    }
                }
            }
            (Some((pinned_pub, verified, prev_changed)), None) => {
                if pinned_pub.as_slice() != identity_pub.as_slice() {
                    key_changed_flag = true;
                    tx.execute(
                        "UPDATE contacts SET verified = 0, key_changed = 1, updated_at = ?1 WHERE user_id = ?2",
                        params![ts, user_id],
                    )
                    .map_err(|e| KilatError::StorageError {
                        detail: format!("contact key change update failed: {e}"),
                    })?;
                } else {
                    key_changed_flag = prev_changed != 0;
                    tx.execute(
                        "UPDATE contacts SET handle = ?1, display_name = ?2, verified = ?3, updated_at = ?4 WHERE user_id = ?5",
                        params![handle, display_name, verified, ts, user_id],
                    )
                    .map_err(|e| KilatError::StorageError {
                        detail: format!("contact metadata update failed: {e}"),
                    })?;
                }
            }
        }

        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("contact commit failed: {e}"),
        })?;
        Ok(key_changed_flag)
    }

    pub fn list_contact_device_pubkeys(&self, user_id: &str) -> Result<Vec<[u8; 32]>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare("SELECT identity_pub FROM contact_devices WHERE user_id = ?1 ORDER BY device_id ASC")
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to query contact device keys: {e}"),
            })?;
        let rows = stmt
            .query_map(params![user_id], |r| r.get::<_, Vec<u8>>(0))
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read contact device keys: {e}"),
            })?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row.map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode contact device key: {e}"),
            })?;
            if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
                out.push(arr);
            }
        }
        Ok(out)
    }

    /// Re-pins verified server-directory device keys and marks contact `verified = 1, key_changed = 0`.
    pub fn accept_and_verify_contact_devices(
        &self,
        handle: &str,
        devices: &[(String, String, [u8; 32])],
    ) -> Result<bool, KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("verify contact tx failed: {e}"),
        })?;
        let ts = now_ms();
        let user_id: Option<String> = tx
            .query_row(
                "SELECT user_id FROM contacts WHERE handle = ?1",
                params![handle],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("verify contact lookup failed: {e}"),
            })?;
        let Some(uid) = user_id else {
            return Ok(false);
        };

        if !devices.is_empty() {
            tx.execute(
                "DELETE FROM contact_devices WHERE user_id = ?1",
                params![&uid],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed clearing stale contact devices: {e}"),
            })?;
            for (dev_id, dev_name, pub_arr) in devices {
                tx.execute(
                    "INSERT INTO contact_devices (device_id, user_id, device_name, identity_pub, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![dev_id, &uid, dev_name, pub_arr.as_slice(), ts],
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed inserting verified contact device: {e}"),
                })?;
            }
            tx.execute(
                "UPDATE contacts SET identity_pub = ?1, verified = 1, key_changed = 0, updated_at = ?2 WHERE user_id = ?3",
                params![devices[0].2.as_slice(), ts, &uid],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed updating verified contact: {e}"),
            })?;
        } else {
            tx.execute(
                "UPDATE contacts SET verified = 1, key_changed = 0, updated_at = ?1 WHERE user_id = ?2",
                params![ts, &uid],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed marking contact verified: {e}"),
            })?;
        }
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("verify contact commit failed: {e}"),
        })?;
        Ok(true)
    }

    pub fn get_contact_by_handle(&self, handle: &str) -> Result<Option<ContactRecord>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT user_id, handle, display_name, identity_pub, verified, key_changed, updated_at
             FROM contacts WHERE handle = ?1",
            params![handle],
            |r| {
                let pub_bytes: Vec<u8> = r.get(3)?;
                let verified: i64 = r.get(4)?;
                let key_changed: i64 = r.get(5)?;
                Ok(ContactRecord {
                    user_id: r.get(0)?,
                    handle: r.get(1)?,
                    display_name: r.get(2)?,
                    identity_pub_hex: hex::encode(pub_bytes),
                    verified: verified != 0,
                    key_changed: key_changed != 0,
                    updated_at: r.get(6)?,
                })
            },
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to query contact: {e}"),
        })
    }

    pub fn list_contacts(&self) -> Result<Vec<ContactRecord>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare(
                "SELECT user_id, handle, display_name, identity_pub, verified, key_changed, updated_at
                 FROM contacts ORDER BY display_name COLLATE NOCASE ASC",
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to list contacts: {e}"),
            })?;
        let rows = stmt
            .query_map([], |r| {
                let pub_bytes: Vec<u8> = r.get(3)?;
                let verified: i64 = r.get(4)?;
                let key_changed: i64 = r.get(5)?;
                Ok(ContactRecord {
                    user_id: r.get(0)?,
                    handle: r.get(1)?,
                    display_name: r.get(2)?,
                    identity_pub_hex: hex::encode(pub_bytes),
                    verified: verified != 0,
                    key_changed: key_changed != 0,
                    updated_at: r.get(6)?,
                })
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read contacts: {e}"),
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode contact row: {e}"),
            })
    }

    pub fn set_conversation_disappear_secs(
        &self,
        conversation_id: &str,
        disappear_secs: Option<i64>,
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "UPDATE conversations SET disappear_secs = ?1, updated_at = ?2 WHERE id = ?3",
            params![disappear_secs, now_ms(), conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to update disappearing timer: {e}"),
        })?;
        Ok(())
    }

    pub fn mark_contact_verified(&self, handle: &str) -> Result<bool, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let updated = conn
            .execute(
                "UPDATE contacts SET verified = 1, key_changed = 0, updated_at = ?1 WHERE handle = ?2",
                params![now_ms(), handle],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to mark contact verified: {e}"),
            })?;
        Ok(updated > 0)
    }

    // ========================================================================
    // Conversations, Monotonic Commit Ordering & Messages
    // ========================================================================

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_conversation(
        &self,
        group_id_hex: &str,
        group_id_hash: &str,
        kind: ConversationKind,
        title: &str,
        peer_user_id: Option<&str>,
        disappear_secs: Option<i64>,
        peer_device_ids: &[String],
    ) -> Result<(), KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("conversation tx error: {e}"),
        })?;
        let ts = now_ms();

        tx.execute(
            "INSERT INTO conversations (
                id, group_id_hash, kind, title, peer_user_id, disappear_secs,
                unread_count, last_commit_seq, last_message_at, last_preview, created_at, updated_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, NULL, NULL, ?7, ?7)
             ON CONFLICT(id) DO UPDATE SET
                 title = excluded.title,
                 disappear_secs = COALESCE(excluded.disappear_secs, conversations.disappear_secs),
                 updated_at = excluded.updated_at",
            params![
                group_id_hex,
                group_id_hash,
                kind.as_str(),
                title,
                peer_user_id,
                disappear_secs,
                ts
            ],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("conversation upsert failed: {e}"),
        })?;

        for dev_id in peer_device_ids {
            tx.execute(
                "INSERT OR IGNORE INTO conversation_devices (conversation_id, device_id)
                 VALUES (?1, ?2)",
                params![group_id_hex, dev_id],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("conversation device insert failed: {e}"),
            })?;
        }

        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("conversation commit failed: {e}"),
        })
    }

    /// Atomically replaces `conversation_devices` with the authenticated OpenMLS ratchet tree member set (`B-02`).
    pub fn replace_conversation_devices(
        &self,
        conversation_id: &str,
        device_ids: &[String],
    ) -> Result<(), KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("replace conversation devices tx failed: {e}"),
        })?;
        tx.execute(
            "DELETE FROM conversation_devices WHERE conversation_id = ?1",
            params![conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed clearing conversation devices: {e}"),
        })?;
        for dev_id in device_ids {
            tx.execute(
                "INSERT OR IGNORE INTO conversation_devices (conversation_id, device_id) VALUES (?1, ?2)",
                params![conversation_id, dev_id],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed inserting conversation device: {e}"),
            })?;
        }
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("failed committing conversation devices: {e}"),
        })
    }

    pub fn get_conversation_meta(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, Option<i64>)>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT kind, disappear_secs FROM conversations WHERE id = ?1",
            params![conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed querying conversation meta: {e}"),
        })
    }

    pub fn add_conversation_device(
        &self,
        conversation_id: &str,
        device_id: &str,
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "INSERT OR IGNORE INTO conversation_devices (conversation_id, device_id) VALUES (?1, ?2)",
            params![conversation_id, device_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to add conversation device: {e}"),
        })?;
        Ok(())
    }

    pub fn get_conversation_devices(&self, conversation_id: &str) -> Result<Vec<String>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare("SELECT device_id FROM conversation_devices WHERE conversation_id = ?1")
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to query conversation devices: {e}"),
            })?;
        let rows = stmt
            .query_map(params![conversation_id], |r| r.get(0))
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read conversation devices: {e}"),
            })?;
        rows.collect::<Result<Vec<String>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode conversation device row: {e}"),
            })
    }

    pub fn find_dm_conversation_by_handle(
        &self,
        handle: &str,
    ) -> Result<Option<(String, String)>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT c.id, c.group_id_hash
             FROM conversations c
             JOIN contacts ct ON ct.user_id = c.peer_user_id
             WHERE c.kind = 'dm' AND ct.handle = ?1
             ORDER BY c.updated_at DESC LIMIT 1",
            params![handle],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to lookup DM conversation: {e}"),
        })
    }

    pub fn find_conversation_by_hash(
        &self,
        group_id_hash: &str,
    ) -> Result<Option<(String, i64)>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT id, last_commit_seq FROM conversations WHERE group_id_hash = ?1",
            params![group_id_hash],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to lookup conversation by hash: {e}"),
        })
    }

    pub fn advance_commit_seq(
        &self,
        conversation_id: &str,
        commit_seq: i64,
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "UPDATE conversations SET last_commit_seq = ?1, updated_at = ?2 WHERE id = ?3 AND last_commit_seq < ?1",
            params![commit_seq, now_ms(), conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to advance commit sequence: {e}"),
        })?;
        Ok(())
    }

    /// Inserts a message idempotently (`INSERT OR IGNORE` on `msg_id`).
    /// Returns `true` if the message was newly inserted, `false` if duplicate `msg_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_message_idempotent(
        &self,
        msg_id: &str,
        conversation_id: &str,
        sender_user_id: &str,
        is_outgoing: bool,
        body_text: &str,
        reply_to_id: Option<&str>,
        status: DeliveryStatus,
        created_at: i64,
        disappear_secs: Option<u64>,
        attachment_opt: Option<&StoredAttachmentSecrets>,
    ) -> Result<bool, KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("message tx error: {e}"),
        })?;

        // Overflow-safe `expires_at` calculation (`B-09`): cap disappear timer to 1 year (31_536_000s).
        let expires_at = disappear_secs
            .filter(|s| *s > 0)
            .map(|s| s.min(31_536_000).saturating_mul(1_000) as i64)
            .and_then(|delta_ms| created_at.checked_add(delta_ms));
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO messages (
                    id, conversation_id, sender_user_id, is_outgoing, body_text,
                    reply_to_id, status, created_at, expires_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    msg_id,
                    conversation_id,
                    sender_user_id,
                    i32::from(is_outgoing),
                    body_text,
                    reply_to_id,
                    status.as_str(),
                    created_at,
                    expires_at
                ],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("message insert failed: {e}"),
            })?;

        if inserted == 0 {
            return Ok(false);
        }

        if let Some(att) = attachment_opt {
            tx.execute(
                "INSERT INTO attachments (
                    id, message_id, blob_id, file_name, mime_type, byte_size,
                    sha256_hex, file_key, nonce, local_path, created_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10)",
                params![
                    att.summary.id,
                    msg_id,
                    att.summary.blob_id,
                    att.summary.file_name,
                    att.summary.mime_type,
                    att.summary.byte_size,
                    att.summary.sha256_hex,
                    att.file_key.as_slice(),
                    att.nonce.as_slice(),
                    created_at
                ],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("attachment insert failed: {e}"),
            })?;
        }

        let preview: String = body_text.chars().take(100).collect();
        let unread_delta: i64 = if is_outgoing { 0 } else { 1 };
        // Only overwrite `last_preview` when `created_at` is at least as recent as `last_message_at` (`B-09`).
        tx.execute(
            "UPDATE conversations
             SET unread_count = unread_count + ?1,
                 last_preview = CASE WHEN ?2 >= COALESCE(last_message_at, 0) THEN ?3 ELSE last_preview END,
                 last_message_at = MAX(COALESCE(last_message_at, 0), ?2),
                 updated_at = MAX(updated_at, ?2)
             WHERE id = ?4",
            params![unread_delta, created_at, preview, conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("conversation preview update failed: {e}"),
        })?;

        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("message commit failed: {e}"),
        })?;
        Ok(true)
    }

    /// Updates delivery status of an outgoing message strictly scoped to `conversation_id` (`K-05`).
    pub fn update_outgoing_message_status_in_conversation(
        &self,
        conversation_id: &str,
        msg_id: &str,
        new_status: DeliveryStatus,
    ) -> Result<bool, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let rank = |s: &str| match s {
            "queued" => 1,
            "sent" => 2,
            "delivered" => 3,
            "read" => 4,
            "failed" => 0,
            _ => 0,
        };
        let current: Option<String> = conn
            .query_row(
                "SELECT status FROM messages WHERE id = ?1 AND conversation_id = ?2 AND is_outgoing = 1",
                params![msg_id, conversation_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("status lookup failed: {e}"),
            })?;
        if let Some(cur) = current {
            if new_status == DeliveryStatus::Failed || rank(new_status.as_str()) > rank(&cur) {
                conn.execute(
                    "UPDATE messages SET status = ?1 WHERE id = ?2 AND conversation_id = ?3 AND is_outgoing = 1",
                    params![new_status.as_str(), msg_id, conversation_id],
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("status update failed: {e}"),
                })?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes a server-rejected frame from `offline_outbox` and marks its associated message `failed` (`K-07`).
    pub fn fail_outbox_frame(&self, msg_id: &str) -> Result<(), KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("fail outbox tx error: {e}"),
        })?;
        let assoc: Option<Option<String>> = tx
            .query_row(
                "SELECT message_record_id FROM offline_outbox WHERE msg_id = ?1",
                params![msg_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("fail outbox lookup error: {e}"),
            })?;
        tx.execute("DELETE FROM offline_outbox WHERE msg_id = ?1", params![msg_id])
            .map_err(|e| KilatError::StorageError {
                detail: format!("fail outbox delete error: {e}"),
            })?;
        if let Some(Some(record_id)) = assoc {
            tx.execute(
                "UPDATE messages SET status = 'failed' WHERE id = ?1 AND status = 'queued'",
                params![record_id],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("fail outbox status update error: {e}"),
            })?;
        }
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("fail outbox commit error: {e}"),
        })
    }

    // ========================================================================
    // Offline Outbox Queue
    // ========================================================================

    pub fn enqueue_outbox_frame(
        &self,
        msg_id: &str,
        message_record_id: Option<&str>,
        to_device_id: &str,
        group_id_hash: &str,
        kind: EnvelopeKind,
        ciphertext: &[u8],
    ) -> Result<(), KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.execute(
            "INSERT OR IGNORE INTO offline_outbox (
                msg_id, message_record_id, to_device_id, group_id_hash, kind, ciphertext, created_at
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                msg_id,
                message_record_id,
                to_device_id,
                group_id_hash,
                kind.as_str(),
                ciphertext,
                now_ms()
            ],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to queue offline frame: {e}"),
        })?;
        Ok(())
    }

    pub fn list_outbox_frames(&self) -> Result<Vec<OutboxFrameRow>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare(
                "SELECT id, msg_id, message_record_id, to_device_id, group_id_hash, kind, ciphertext
                 FROM offline_outbox ORDER BY id ASC",
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to query offline outbox: {e}"),
            })?;
        let rows = stmt
            .query_map([], |r| {
                let kind_s: String = r.get(5)?;
                Ok(OutboxFrameRow {
                    id: r.get(0)?,
                    msg_id: r.get(1)?,
                    message_record_id: r.get(2)?,
                    to_device_id: r.get(3)?,
                    group_id_hash: r.get(4)?,
                    kind: kind_s.parse().unwrap_or(EnvelopeKind::App),
                    ciphertext: r.get(6)?,
                })
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read offline outbox: {e}"),
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode outbox row: {e}"),
            })
    }

    /// Marks an outbox frame acknowledged by the relay server and transitions any remaining
    /// associated outgoing message from `queued` -> `sent` once all its device frames are flushed.
    pub fn mark_outbox_frame_sent(&self, msg_id: &str) -> Result<(), KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("outbox ack tx failed: {e}"),
        })?;
        let assoc_msg: Option<Option<String>> = tx
            .query_row(
                "SELECT message_record_id FROM offline_outbox WHERE msg_id = ?1",
                params![msg_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("outbox lookup failed: {e}"),
            })?;

        tx.execute("DELETE FROM offline_outbox WHERE msg_id = ?1", params![msg_id])
            .map_err(|e| KilatError::StorageError {
                detail: format!("outbox delete failed: {e}"),
            })?;

        if let Some(Some(record_id)) = assoc_msg {
            let remaining: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM offline_outbox WHERE message_record_id = ?1",
                    params![&record_id],
                    |r| r.get(0),
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("outbox remaining count failed: {e}"),
                })?;
            if remaining == 0 {
                tx.execute(
                    "UPDATE messages SET status = 'sent' WHERE id = ?1 AND status = 'queued'",
                    params![&record_id],
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("message status sent update failed: {e}"),
                })?;
            }
        }
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("outbox commit failed: {e}"),
        })
    }

    // ========================================================================
    // Queries, Attachments, Disappearing Messages & FTS5 Offline Search
    // ========================================================================

    pub fn list_conversations(&self) -> Result<Vec<ConversationSummary>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let mut stmt = conn
            .prepare(
                "SELECT c.id, c.kind, c.title, c.peer_user_id, ct.handle, c.disappear_secs,
                        c.unread_count, c.last_message_at, c.last_preview, COALESCE(ct.key_changed, 0)
                 FROM conversations c
                 LEFT JOIN contacts ct ON ct.user_id = c.peer_user_id
                 ORDER BY COALESCE(c.last_message_at, c.created_at) DESC",
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to query conversations: {e}"),
            })?;
        let rows = stmt
            .query_map([], |r| {
                let key_changed: i64 = r.get(9)?;
                Ok(ConversationSummary {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    peer_user_id: r.get(3)?,
                    peer_handle: r.get(4)?,
                    disappear_secs: r.get(5)?,
                    unread_count: r.get(6)?,
                    last_message_at: r.get(7)?,
                    last_preview: r.get(8)?,
                    key_changed_warning: key_changed != 0,
                })
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read conversations: {e}"),
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode conversation: {e}"),
            })
    }

    /// Returns the `limit` **most recent** non-expired messages in chronological (`ASC`) display order (`B-07`).
    pub fn list_messages(
        &self,
        conversation_id: &str,
        limit: usize,
    ) -> Result<Vec<MessageRecord>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let now = now_ms();
        let mut stmt = conn
            .prepare(
                "SELECT id, conversation_id, sender_user_id, is_outgoing, body_text,
                        reply_to_id, status, created_at, expires_at,
                        att_id, blob_id, file_name, mime_type, byte_size, sha256_hex
                 FROM (
                     SELECT m.rowid AS m_rowid, m.id, m.conversation_id, m.sender_user_id,
                            m.is_outgoing, m.body_text, m.reply_to_id, m.status, m.created_at, m.expires_at,
                            a.id AS att_id, a.blob_id, a.file_name, a.mime_type, a.byte_size, a.sha256_hex
                     FROM messages m
                     LEFT JOIN attachments a ON a.message_id = m.id
                     WHERE m.conversation_id = ?1
                       AND (m.expires_at IS NULL OR m.expires_at > ?2)
                     ORDER BY m.created_at DESC, m.rowid DESC
                     LIMIT ?3
                 ) sub
                 ORDER BY sub.created_at ASC, sub.m_rowid ASC",
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to query messages: {e}"),
            })?;
        let rows = stmt
            .query_map(params![conversation_id, now, limit as i64], |r| {
                let msg_id: String = r.get(0)?;
                let is_out: i64 = r.get(3)?;
                let att_id: Option<String> = r.get(9)?;
                let attachment = if let Some(aid) = att_id {
                    Some(AttachmentSummary {
                        id: aid,
                        message_id: msg_id.clone(),
                        blob_id: r.get(10)?,
                        file_name: r.get(11)?,
                        mime_type: r.get(12)?,
                        byte_size: r.get(13)?,
                        sha256_hex: r.get(14)?,
                    })
                } else {
                    None
                };
                Ok(MessageRecord {
                    id: msg_id,
                    conversation_id: r.get(1)?,
                    sender_user_id: r.get(2)?,
                    is_outgoing: is_out != 0,
                    body_text: r.get(4)?,
                    reply_to_id: r.get(5)?,
                    status: r.get(6)?,
                    created_at: r.get(7)?,
                    expires_at: r.get(8)?,
                    attachment,
                })
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read messages: {e}"),
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to decode message row: {e}"),
            })
    }

    pub fn get_message_by_id(&self, message_id: &str) -> Result<Option<MessageRecord>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        conn.query_row(
            "SELECT m.id, m.conversation_id, m.sender_user_id, m.is_outgoing, m.body_text,
                    m.reply_to_id, m.status, m.created_at, m.expires_at,
                    a.id, a.blob_id, a.file_name, a.mime_type, a.byte_size, a.sha256_hex
             FROM messages m
             LEFT JOIN attachments a ON a.message_id = m.id
             WHERE m.id = ?1",
            params![message_id],
            |r| {
                let msg_id: String = r.get(0)?;
                let is_out: i64 = r.get(3)?;
                let att_id: Option<String> = r.get(9)?;
                let attachment = if let Some(aid) = att_id {
                    Some(AttachmentSummary {
                        id: aid,
                        message_id: msg_id.clone(),
                        blob_id: r.get(10)?,
                        file_name: r.get(11)?,
                        mime_type: r.get(12)?,
                        byte_size: r.get(13)?,
                        sha256_hex: r.get(14)?,
                    })
                } else {
                    None
                };
                Ok(MessageRecord {
                    id: msg_id,
                    conversation_id: r.get(1)?,
                    sender_user_id: r.get(2)?,
                    is_outgoing: is_out != 0,
                    body_text: r.get(4)?,
                    reply_to_id: r.get(5)?,
                    status: r.get(6)?,
                    created_at: r.get(7)?,
                    expires_at: r.get(8)?,
                    attachment,
                })
            },
        )
        .optional()
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to query message by id: {e}"),
        })
    }

    pub fn get_attachment_secrets(
        &self,
        message_id: &str,
    ) -> Result<Option<StoredAttachmentSecrets>, KilatError> {
        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        type StoredAttTuple = (AttachmentSummary, Vec<u8>, Vec<u8>);
        let row: Option<StoredAttTuple> = conn
            .query_row(
                "SELECT id, message_id, blob_id, file_name, mime_type, byte_size, sha256_hex, file_key, nonce
                 FROM attachments WHERE message_id = ?1",
                params![message_id],
                |r| {
                    Ok((
                        AttachmentSummary {
                            id: r.get(0)?,
                            message_id: r.get(1)?,
                            blob_id: r.get(2)?,
                            file_name: r.get(3)?,
                            mime_type: r.get(4)?,
                            byte_size: r.get(5)?,
                            sha256_hex: r.get(6)?,
                        },
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to read attachment secrets: {e}"),
            })?;

        let Some((summary, key_vec, nonce_vec)) = row else {
            return Ok(None);
        };
        let key_zeroized = Zeroizing::new(key_vec);
        let key_arr: [u8; 32] =
            key_zeroized
                .as_slice()
                .try_into()
                .map_err(|_| KilatError::StorageError {
                    detail: "stored attachment key is not 32 bytes".into(),
                })?;
        let nonce_arr: [u8; 12] =
            nonce_vec
                .as_slice()
                .try_into()
                .map_err(|_| KilatError::StorageError {
                    detail: "stored attachment nonce is not 12 bytes".into(),
                })?;

        Ok(Some(StoredAttachmentSecrets {
            summary,
            file_key: Zeroizing::new(key_arr),
            nonce: nonce_arr,
        }))
    }

    pub fn mark_conversation_read(&self, conversation_id: &str) -> Result<Vec<(String, String)>, KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("mark read tx failed: {e}"),
        })?;
        tx.execute(
            "UPDATE conversations SET unread_count = 0 WHERE id = ?1",
            params![conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to zero unread_count: {e}"),
        })?;

        let unread_incoming: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, sender_user_id FROM messages
                     WHERE conversation_id = ?1 AND is_outgoing = 0 AND status != 'read'",
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed to select unread messages: {e}"),
                })?;
            let rows = stmt
                .query_map(params![conversation_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed to map unread messages: {e}"),
                })?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed to collect unread messages: {e}"),
                })?
        };

        tx.execute(
            "UPDATE messages SET status = 'read' WHERE conversation_id = ?1 AND is_outgoing = 0",
            params![conversation_id],
        )
        .map_err(|e| KilatError::StorageError {
            detail: format!("failed to mark incoming messages read: {e}"),
        })?;
        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("mark read commit failed: {e}"),
        })?;
        Ok(unread_incoming)
    }

    /// Searches encrypted local messages via SQLite FTS5 (`< 100 ms` for 10,000+ messages).
    pub fn search_messages(&self, raw_query: &str, limit: usize) -> Result<Vec<SearchHit>, KilatError> {
        let cleaned = raw_query.trim();
        if cleaned.is_empty() {
            return Ok(Vec::new());
        }
        // Quote each token safely for FTS5 prefix search so special punctuation cannot inject FTS syntax errors.
        let fts_expr = cleaned
            .split_whitespace()
            .map(|tok| format!("\"{}\"*", tok.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" ");

        let conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let now = now_ms();
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.conversation_id, m.sender_user_id, m.body_text, m.created_at
                 FROM messages_fts f
                 JOIN messages m ON m.rowid = f.rowid
                 WHERE messages_fts MATCH ?1
                   AND (m.expires_at IS NULL OR m.expires_at > ?2)
                 ORDER BY rank, m.created_at DESC
                 LIMIT ?3",
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("FTS5 prepare failed: {e}"),
            })?;
        let rows = stmt
            .query_map(params![fts_expr, now, limit as i64], |r| {
                Ok(SearchHit {
                    message_id: r.get(0)?,
                    conversation_id: r.get(1)?,
                    sender_user_id: r.get(2)?,
                    body_text: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| KilatError::StorageError {
                detail: format!("FTS5 query failed: {e}"),
            })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| KilatError::StorageError {
                detail: format!("FTS5 decode failed: {e}"),
            })
    }

    /// Deletes expired disappearing messages, removes them from FTS5, and recomputes
    /// `conversations.last_preview` / `last_message_at` so expired plaintext never lingers in the sidebar (`B-13`).
    pub fn purge_expired_disappearing_messages(&self) -> Result<usize, KilatError> {
        let mut conn = self.conn.lock().expect("sqlcipher mutex poisoned");
        let tx = conn.transaction().map_err(|e| KilatError::StorageError {
            detail: format!("purge disappearing tx failed: {e}"),
        })?;
        let now = now_ms();

        let affected_convs: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "SELECT DISTINCT conversation_id FROM messages
                     WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                )
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed querying expired message conversations: {e}"),
                })?;
            let rows = stmt
                .query_map(params![now], |r| r.get(0))
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed reading expired message conversations: {e}"),
                })?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed decoding expired conversation id: {e}"),
                })?
        };

        let purged = tx
            .execute(
                "DELETE FROM messages WHERE expires_at IS NOT NULL AND expires_at <= ?1",
                params![now],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed to purge disappearing messages: {e}"),
            })?;

        for cid in &affected_convs {
            let latest: Option<(String, i64)> = tx
                .query_row(
                    "SELECT body_text, created_at FROM messages
                     WHERE conversation_id = ?1 AND (expires_at IS NULL OR expires_at > ?2)
                     ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    params![cid, now],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(|e| KilatError::StorageError {
                    detail: format!("failed recomputing conversation preview: {e}"),
                })?;
            let (new_preview, new_ts): (Option<String>, Option<i64>) = match latest {
                Some((body, ts)) => (Some(body.chars().take(100).collect()), Some(ts)),
                None => (None, None),
            };
            tx.execute(
                "UPDATE conversations SET last_preview = ?1, last_message_at = ?2 WHERE id = ?3",
                params![new_preview, new_ts, cid],
            )
            .map_err(|e| KilatError::StorageError {
                detail: format!("failed updating conversation preview after expiry: {e}"),
            })?;
        }

        // Also prune `processed_envelopes` older than 31 days to keep DB compact.
        let _ = tx.execute(
            "DELETE FROM processed_envelopes WHERE processed_at <= ?1",
            params![now - 31 * 86_400_000],
        );

        tx.commit().map_err(|e| KilatError::StorageError {
            detail: format!("purge disappearing commit failed: {e}"),
        })?;
        Ok(purged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn sqlcipher_rejects_wrong_key_and_has_no_sqlite3_plaintext_header() {
        let tmp_dir = std::env::temp_dir().join(format!("kilat-sqlcipher-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let db_path = tmp_dir.join("client.db");

        let right_key = [0x42u8; 32];
        let wrong_key = [0x99u8; 32];

        {
            let store = EncryptedStorage::open(&db_path, &right_key).unwrap();
            store
                .upsert_conversation(
                    "aabbcc",
                    "hash123",
                    ConversationKind::Dm,
                    "Secret Peer",
                    None,
                    None,
                    &[],
                )
                .unwrap();
            store
                .insert_message_idempotent(
                    "msg-1",
                    "aabbcc",
                    "user-1",
                    true,
                    "UltraSuperSecretKilatPayload9912",
                    None,
                    DeliveryStatus::Sent,
                    now_ms(),
                    None,
                    None,
                )
                .unwrap();
        }

        // 1. Inspect raw disk bytes: must NOT start with "SQLite format 3" and must NOT contain plaintext!
        let raw_disk = std::fs::read(&db_path).unwrap();
        assert!(!raw_disk.starts_with(b"SQLite format 3"));
        let needle = b"UltraSuperSecretKilatPayload9912";
        assert!(!raw_disk.windows(needle.len()).any(|w| w == needle));

        // 2. Opening with wrong key must fail!
        assert!(EncryptedStorage::open(&db_path, &wrong_key).is_err());

        // 3. Reopening with right key succeeds and finds message via FTS5.
        let reopened = EncryptedStorage::open(&db_path, &right_key).unwrap();
        let hits = reopened.search_messages("UltraSuperSecretKilatPayload9912", 10).unwrap();
        assert_eq!(hits.len(), 1);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn fts5_10k_messages_under_100ms_and_dedup_idempotency() {
        let tmp_dir = std::env::temp_dir().join(format!("kilat-fts-bench-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let db_path = tmp_dir.join("bench.db");
        let key = [0x11u8; 32];

        let store = EncryptedStorage::open(&db_path, &key).unwrap();
        store
            .upsert_conversation(
                "conv-1",
                "hash-1",
                ConversationKind::Dm,
                "Bench",
                None,
                None,
                &[],
            )
            .unwrap();

        // Bulk-insert 10,000 messages inside a single transaction for speed.
        {
            let mut conn = store.conn.lock().unwrap();
            let tx = conn.transaction().unwrap();
            {
                let mut stmt = tx
                    .prepare(
                        "INSERT INTO messages (id, conversation_id, sender_user_id, is_outgoing, body_text, status, created_at)
                         VALUES (?1, 'conv-1', 'u1', 1, ?2, 'sent', ?3)",
                    )
                    .unwrap();
                for i in 0..10_000 {
                    let text = if i == 7_777 {
                        "Protokol NusantaraKilatQuantumNeedle aman dan cepat".to_string()
                    } else {
                        format!("percakapan harian terenkripsi nomor {i} di macbook native")
                    };
                    stmt.execute(params![format!("m-{i}"), text, 1_700_000_000_000i64 + i])
                        .unwrap();
                }
            }
            tx.commit().unwrap();
        }

        // Duplicate delivery of m-7777 must be ignored and NOT duplicate FTS5 hits!
        let inserted_dup = store
            .insert_message_idempotent(
                "m-7777",
                "conv-1",
                "u1",
                true,
                "Protokol NusantaraKilatQuantumNeedle aman dan cepat",
                None,
                DeliveryStatus::Delivered,
                1_700_000_007_777,
                None,
                None,
            )
            .unwrap();
        assert!(!inserted_dup);

        let t0 = Instant::now();
        let hits = store.search_messages("NusantaraKilatQuantumNeedle", 20).unwrap();
        let elapsed = t0.elapsed();

        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].message_id, "m-7777");
        assert!(
            elapsed.as_millis() < 100,
            "FTS5 search over 10k encrypted messages took {} ms (budget < 100 ms)",
            elapsed.as_millis()
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
