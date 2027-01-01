//! Server-side zero-knowledge SQLite (WAL) persistence.
//!
//! Stores ONLY public identity keys, SHA-256 token hashes, opaque MLS KeyPackages,
//! opaque ciphertext envelopes, and encrypted media metadata.

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use kilat_proto::{
    b64_encode, ClaimKeyPackagesResponse, ClaimedDeviceKeyPackage, EnvelopeKind,
    PublicDeviceInfo, PublicProfileResponse, ENVELOPE_TTL_MS,
};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

/// Maximum opaque MLS envelope size accepted by the relay (256 KiB).
/// Large files go through `/v1/media` as AES-256-GCM blobs.
pub const MAX_ENVELOPE_BYTES: usize = 262_144;

/// Maximum active encrypted media storage per user account (250 MiB).
pub const MAX_USER_MEDIA_QUOTA_BYTES: i64 = 262_144_000;

/// Maximum KeyPackage claims allowed per `(claimer, target)` within a 60-second window.
pub const MAX_CLAIMS_PER_PAIR_PER_MINUTE: i64 = 4;

#[derive(Debug, Error)]
pub enum ServerDbError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("handle already registered")]
    HandleTaken,
    #[error("user not found")]
    UserNotFound,
    #[error("device not found")]
    DeviceNotFound,
    #[error("invalid or expired credentials")]
    Unauthorized,
    #[error("no unused key packages available for contact")]
    NoKeyPackagesAvailable,
    #[error("rate limit exceeded: {0}")]
    RateLimited(String),
    #[error("media storage quota exceeded: {0}")]
    QuotaExceeded(String),
    #[error("validation error: {0}")]
    Validation(String),
}

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user_id: String,
    pub device_id: String,
    pub handle: String,
}

#[derive(Debug, Clone)]
pub struct StoredEnvelope {
    pub id: i64,
    pub msg_id: String,
    pub from_device_id: String,
    pub to_device_id: String,
    pub group_id_hash: String,
    pub kind: EnvelopeKind,
    pub ciphertext: Vec<u8>,
    pub commit_seq: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct StoredMediaMeta {
    pub id: String,
    pub sha256_hex: String,
    pub byte_size: usize,
    pub storage_path: String,
}

pub struct ServerDb {
    conn: Mutex<Connection>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after unix epoch")
        .as_millis() as i64
}

pub fn sha256_bytes(input: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hasher.finalize().into()
}

impl ServerDb {
    pub fn open(path: &Path) -> Result<Self, ServerDbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| ServerDbError::Validation(format!("cannot create db dir: {e}")))?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS users (
                id              TEXT PRIMARY KEY,
                handle          TEXT NOT NULL UNIQUE,
                display_name    TEXT NOT NULL,
                created_at      INTEGER NOT NULL,
                updated_at      INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS devices (
                id              TEXT PRIMARY KEY,
                user_id         TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                device_name     TEXT NOT NULL,
                identity_pub    BLOB NOT NULL,
                token_hash      BLOB NOT NULL UNIQUE,
                last_login_ts   INTEGER NOT NULL DEFAULT 0,
                last_seen_at    INTEGER NOT NULL,
                created_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_devices_user ON devices(user_id);

            CREATE TABLE IF NOT EXISTS key_packages (
                id              TEXT PRIMARY KEY,
                device_id       TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                package_bytes   BLOB NOT NULL,
                claimed_at      INTEGER,
                created_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_kp_available ON key_packages(device_id, claimed_at);

            CREATE TABLE IF NOT EXISTS key_claim_log (
                claimer_user_id TEXT NOT NULL,
                target_user_id  TEXT NOT NULL,
                claimed_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_claim_log_window
                ON key_claim_log(claimer_user_id, target_user_id, claimed_at);

            CREATE TABLE IF NOT EXISTS group_commit_seq (
                group_id_hash   TEXT PRIMARY KEY,
                last_seq        INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS envelopes (
                id              INTEGER PRIMARY KEY AUTOINCREMENT,
                msg_id          TEXT NOT NULL,
                from_device_id  TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                to_device_id    TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
                group_id_hash   TEXT NOT NULL,
                kind            TEXT NOT NULL CHECK (kind IN ('welcome', 'commit', 'app')),
                ciphertext      BLOB NOT NULL,
                commit_seq      INTEGER,
                created_at      INTEGER NOT NULL,
                expires_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_envelopes_recipient ON envelopes(to_device_id, id);
            CREATE INDEX IF NOT EXISTS idx_envelopes_expiry ON envelopes(expires_at);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_envelopes_dedup ON envelopes(to_device_id, msg_id);

            CREATE TABLE IF NOT EXISTS media_blobs (
                id              TEXT PRIMARY KEY,
                uploader_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                sha256_hex      TEXT NOT NULL,
                byte_size       INTEGER NOT NULL CHECK (byte_size > 0 AND byte_size <= 52428800),
                storage_path    TEXT NOT NULL,
                created_at      INTEGER NOT NULL,
                expires_at      INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_media_expiry ON media_blobs(expires_at);
            ",
        )?;
        // Seamless migration for existing dev databases created before `last_login_ts`.
        let _ = conn.execute(
            "ALTER TABLE devices ADD COLUMN last_login_ts INTEGER NOT NULL DEFAULT 0",
            [],
        );
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn register_user_and_device(
        &self,
        handle: &str,
        display_name: &str,
        device_name: &str,
        identity_pub: &[u8; 32],
        token_hash: &[u8; 32],
    ) -> Result<(String, String), ServerDbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction()?;

        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE handle = ?1",
                params![handle],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_some() {
            return Err(ServerDbError::HandleTaken);
        }

        let ts = now_ms();
        let user_id = Uuid::new_v4().to_string();
        let device_id = Uuid::new_v4().to_string();

        tx.execute(
            "INSERT INTO users (id, handle, display_name, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![user_id, handle, display_name, ts],
        )?;
        tx.execute(
            "INSERT INTO devices (id, user_id, device_name, identity_pub, token_hash, last_seen_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                device_id,
                user_id,
                device_name,
                identity_pub.as_slice(),
                token_hash.as_slice(),
                ts
            ],
        )?;
        tx.commit()?;
        Ok((user_id, device_id))
    }

    pub fn lookup_device_identity(
        &self,
        device_id: &str,
    ) -> Result<(String, [u8; 32]), ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let row: Option<(String, Vec<u8>)> = conn
            .query_row(
                "SELECT user_id, identity_pub FROM devices WHERE id = ?1",
                params![device_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (user_id, pub_bytes) = row.ok_or(ServerDbError::DeviceNotFound)?;
        let pub_arr: [u8; 32] = pub_bytes
            .try_into()
            .map_err(|_| ServerDbError::Validation("corrupt stored identity_pub".into()))?;
        Ok((user_id, pub_arr))
    }

    /// Atomically rotates the device session token while enforcing monotonic challenge timestamps
    /// so captured Ed25519 login signatures cannot be replayed within the 5-minute window.
    pub fn rotate_device_token_checked(
        &self,
        device_id: &str,
        challenge_timestamp: i64,
        new_token_hash: &[u8; 32],
    ) -> Result<(), ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let updated = conn.execute(
            "UPDATE devices
             SET token_hash = ?1, last_seen_at = ?2, last_login_ts = ?3
             WHERE id = ?4 AND last_login_ts < ?3",
            params![
                new_token_hash.as_slice(),
                now_ms(),
                challenge_timestamp,
                device_id
            ],
        )?;
        if updated == 0 {
            let exists: Option<String> = conn
                .query_row("SELECT id FROM devices WHERE id = ?1", params![device_id], |r| {
                    r.get(0)
                })
                .optional()?;
            if exists.is_some() {
                return Err(ServerDbError::Unauthorized);
            }
            return Err(ServerDbError::DeviceNotFound);
        }
        Ok(())
    }

    pub fn authenticate_token_hash(
        &self,
        token_hash: &[u8; 32],
    ) -> Result<AuthContext, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT d.user_id, d.id, u.handle
                 FROM devices d
                 JOIN users u ON u.id = d.user_id
                 WHERE d.token_hash = ?1",
                params![token_hash.as_slice()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (user_id, device_id, handle) = row.ok_or(ServerDbError::Unauthorized)?;
        let _ = conn.execute(
            "UPDATE devices SET last_seen_at = ?1 WHERE id = ?2",
            params![now_ms(), &device_id],
        );
        Ok(AuthContext {
            user_id,
            device_id,
            handle,
        })
    }

    pub fn device_exists(&self, device_id: &str) -> Result<bool, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let found: Option<String> = conn
            .query_row(
                "SELECT id FROM devices WHERE id = ?1",
                params![device_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }

    pub fn insert_key_packages(
        &self,
        device_id: &str,
        packages: &[Vec<u8>],
    ) -> Result<(usize, usize), ServerDbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction()?;
        let ts = now_ms();
        for pkg in packages {
            if pkg.is_empty() || pkg.len() > 65_536 {
                return Err(ServerDbError::Validation(
                    "invalid KeyPackage size".into(),
                ));
            }
            tx.execute(
                "INSERT INTO key_packages (id, device_id, package_bytes, claimed_at, created_at)
                 VALUES (?1, ?2, ?3, NULL, ?4)",
                params![Uuid::new_v4().to_string(), device_id, pkg, ts],
            )?;
        }
        let available: i64 = tx.query_row(
            "SELECT COUNT(*) FROM key_packages WHERE device_id = ?1 AND claimed_at IS NULL",
            params![device_id],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((packages.len(), available as usize))
    }

    pub fn count_available_key_packages(&self, device_id: &str) -> Result<usize, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM key_packages WHERE device_id = ?1 AND claimed_at IS NULL",
            params![device_id],
            |r| r.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn claim_key_packages_for_handle(
        &self,
        claimer_user_id: &str,
        target_handle: &str,
    ) -> Result<ClaimKeyPackagesResponse, ServerDbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let user: Option<(String, String, String)> = tx
            .query_row(
                "SELECT id, handle, display_name FROM users WHERE handle = ?1",
                params![target_handle],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (user_id, handle, display_name) = user.ok_or(ServerDbError::UserNotFound)?;

        let ts = now_ms();
        let window_start = ts - 60_000;
        let recent_claims: i64 = tx.query_row(
            "SELECT COUNT(*) FROM key_claim_log
             WHERE claimer_user_id = ?1 AND target_user_id = ?2 AND claimed_at > ?3",
            params![claimer_user_id, &user_id, window_start],
            |r| r.get(0),
        )?;
        if recent_claims >= MAX_CLAIMS_PER_PAIR_PER_MINUTE {
            return Err(ServerDbError::RateLimited(
                "too many KeyPackage claims for this contact; try again in 60 seconds".into(),
            ));
        }

        let devices: Vec<(String, String, Vec<u8>)> = {
            let mut stmt = tx.prepare(
                "SELECT id, device_name, identity_pub FROM devices WHERE user_id = ?1 ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map(params![&user_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };

        let mut claimed = Vec::new();
        for (dev_id, dev_name, id_pub) in devices {
            let kp: Option<(String, Vec<u8>)> = tx
                .query_row(
                    "SELECT id, package_bytes FROM key_packages
                     WHERE device_id = ?1 AND claimed_at IS NULL
                     ORDER BY created_at ASC LIMIT 1",
                    params![&dev_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((kp_id, kp_bytes)) = kp {
                tx.execute(
                    "UPDATE key_packages SET claimed_at = ?1 WHERE id = ?2",
                    params![ts, kp_id],
                )?;
                claimed.push(ClaimedDeviceKeyPackage {
                    device_id: dev_id,
                    device_name: dev_name,
                    identity_pub: b64_encode(&id_pub),
                    key_package: b64_encode(&kp_bytes),
                });
            }
        }

        if claimed.is_empty() {
            return Err(ServerDbError::NoKeyPackagesAvailable);
        }

        tx.execute(
            "INSERT INTO key_claim_log (claimer_user_id, target_user_id, claimed_at)
             VALUES (?1, ?2, ?3)",
            params![claimer_user_id, &user_id, ts],
        )?;

        tx.commit()?;
        Ok(ClaimKeyPackagesResponse {
            user_id,
            handle,
            display_name,
            devices: claimed,
        })
    }

    pub fn get_public_profile(&self, handle: &str) -> Result<PublicProfileResponse, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let user: Option<(String, String, String)> = conn
            .query_row(
                "SELECT id, handle, display_name FROM users WHERE handle = ?1",
                params![handle],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (user_id, handle, display_name) = user.ok_or(ServerDbError::UserNotFound)?;

        let mut stmt = conn.prepare(
            "SELECT id, device_name, identity_pub FROM devices WHERE user_id = ?1 ORDER BY created_at ASC",
        )?;
        let devices = stmt
            .query_map(params![&user_id], |r| {
                let id_pub: Vec<u8> = r.get(2)?;
                Ok(PublicDeviceInfo {
                    device_id: r.get(0)?,
                    device_name: r.get(1)?,
                    identity_pub: b64_encode(&id_pub),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(PublicProfileResponse {
            user_id,
            handle,
            display_name,
            devices,
        })
    }

    /// Enqueues an opaque MLS envelope idempotently (`UNIQUE(to_device_id, msg_id)`).
    /// Returns `(StoredEnvelope, was_newly_inserted)`.
    pub fn enqueue_envelope(
        &self,
        msg_id: &str,
        from_device_id: &str,
        to_device_id: &str,
        group_id_hash: &str,
        kind: EnvelopeKind,
        ciphertext: &[u8],
    ) -> Result<(StoredEnvelope, bool), ServerDbError> {
        if msg_id.is_empty() || msg_id.len() > 64 {
            return Err(ServerDbError::Validation("invalid msg_id".into()));
        }
        if group_id_hash.is_empty() || group_id_hash.len() > 128 {
            return Err(ServerDbError::Validation("invalid group_id_hash".into()));
        }
        if ciphertext.is_empty() || ciphertext.len() > MAX_ENVELOPE_BYTES {
            return Err(ServerDbError::Validation(
                "invalid ciphertext byte length".into(),
            ));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        // Verify recipient device exists.
        let recipient_exists: Option<String> = tx
            .query_row(
                "SELECT id FROM devices WHERE id = ?1",
                params![to_device_id],
                |r| r.get(0),
            )
            .optional()?;
        if recipient_exists.is_none() {
            return Err(ServerDbError::DeviceNotFound);
        }

        // Check duplicate delivery (idempotent retry from sender).
        let existing: Option<StoredEnvelope> = tx
            .query_row(
                "SELECT id, msg_id, from_device_id, to_device_id, group_id_hash, kind, ciphertext, commit_seq, created_at
                 FROM envelopes WHERE to_device_id = ?1 AND msg_id = ?2",
                params![to_device_id, msg_id],
                |r| {
                    let kind_str: String = r.get(5)?;
                    Ok(StoredEnvelope {
                        id: r.get(0)?,
                        msg_id: r.get(1)?,
                        from_device_id: r.get(2)?,
                        to_device_id: r.get(3)?,
                        group_id_hash: r.get(4)?,
                        kind: kind_str.parse().unwrap_or(EnvelopeKind::App),
                        ciphertext: r.get(6)?,
                        commit_seq: r.get(7)?,
                        created_at: r.get(8)?,
                    })
                },
            )
            .optional()?;

        if let Some(env) = existing {
            return Ok((env, false));
        }

        // Assign monotonic per-group sequence number for `commit` envelopes to prevent epoch races.
        let commit_seq = if kind == EnvelopeKind::Commit {
            tx.execute(
                "INSERT INTO group_commit_seq (group_id_hash, last_seq) VALUES (?1, 1)
                 ON CONFLICT(group_id_hash) DO UPDATE SET last_seq = last_seq + 1",
                params![group_id_hash],
            )?;
            let seq: i64 = tx.query_row(
                "SELECT last_seq FROM group_commit_seq WHERE group_id_hash = ?1",
                params![group_id_hash],
                |r| r.get(0),
            )?;
            Some(seq)
        } else {
            None
        };

        let ts = now_ms();
        let expires_at = ts + ENVELOPE_TTL_MS;
        tx.execute(
            "INSERT INTO envelopes (msg_id, from_device_id, to_device_id, group_id_hash, kind, ciphertext, commit_seq, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                msg_id,
                from_device_id,
                to_device_id,
                group_id_hash,
                kind.as_str(),
                ciphertext,
                commit_seq,
                ts,
                expires_at
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;

        Ok((
            StoredEnvelope {
                id,
                msg_id: msg_id.to_string(),
                from_device_id: from_device_id.to_string(),
                to_device_id: to_device_id.to_string(),
                group_id_hash: group_id_hash.to_string(),
                kind,
                ciphertext: ciphertext.to_vec(),
                commit_seq,
                created_at: ts,
            },
            true,
        ))
    }

    pub fn list_pending_envelopes(
        &self,
        to_device_id: &str,
    ) -> Result<Vec<StoredEnvelope>, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let ts = now_ms();
        let mut stmt = conn.prepare(
            "SELECT id, msg_id, from_device_id, to_device_id, group_id_hash, kind, ciphertext, commit_seq, created_at
             FROM envelopes
             WHERE to_device_id = ?1 AND expires_at > ?2
             ORDER BY id ASC",
        )?;
        let list = stmt
            .query_map(params![to_device_id, ts], |r| {
                let kind_str: String = r.get(5)?;
                Ok(StoredEnvelope {
                    id: r.get(0)?,
                    msg_id: r.get(1)?,
                    from_device_id: r.get(2)?,
                    to_device_id: r.get(3)?,
                    group_id_hash: r.get(4)?,
                    kind: kind_str.parse().unwrap_or(EnvelopeKind::App),
                    ciphertext: r.get(6)?,
                    commit_seq: r.get(7)?,
                    created_at: r.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(list)
    }

    /// Deletes an envelope ONLY after the owning recipient device explicitly ACKs it.
    pub fn ack_and_delete_envelope(
        &self,
        envelope_id: i64,
        recipient_device_id: &str,
    ) -> Result<bool, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let deleted = conn.execute(
            "DELETE FROM envelopes WHERE id = ?1 AND to_device_id = ?2",
            params![envelope_id, recipient_device_id],
        )?;
        Ok(deleted > 0)
    }

    pub fn record_media_blob(
        &self,
        blob_id: &str,
        uploader_user_id: &str,
        sha256_hex: &str,
        byte_size: usize,
        storage_path: &str,
    ) -> Result<(), ServerDbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let ts = now_ms();

        let active_bytes: i64 = tx.query_row(
            "SELECT COALESCE(SUM(byte_size), 0) FROM media_blobs
             WHERE uploader_id = ?1 AND expires_at > ?2",
            params![uploader_user_id, ts],
            |r| r.get(0),
        )?;
        if active_bytes.saturating_add(byte_size as i64) > MAX_USER_MEDIA_QUOTA_BYTES {
            return Err(ServerDbError::QuotaExceeded(
                "per-user encrypted media storage quota (250 MiB) exceeded".into(),
            ));
        }

        let expires_at = ts + ENVELOPE_TTL_MS;
        tx.execute(
            "INSERT INTO media_blobs (id, uploader_id, sha256_hex, byte_size, storage_path, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                blob_id,
                uploader_user_id,
                sha256_hex,
                byte_size as i64,
                storage_path,
                ts,
                expires_at
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_media_blob(&self, blob_id: &str) -> Result<Option<StoredMediaMeta>, ServerDbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let ts = now_ms();
        conn.query_row(
            "SELECT id, sha256_hex, byte_size, storage_path
             FROM media_blobs WHERE id = ?1 AND expires_at > ?2",
            params![blob_id, ts],
            |r| {
                let sz: i64 = r.get(2)?;
                Ok(StoredMediaMeta {
                    id: r.get(0)?,
                    sha256_hex: r.get(1)?,
                    byte_size: sz as usize,
                    storage_path: r.get(3)?,
                })
            },
        )
        .optional()
        .map_err(ServerDbError::from)
    }

    /// Purges expired envelopes and returns expired blob storage paths for disk deletion.
    pub fn purge_expired(&self) -> Result<(usize, Vec<String>), ServerDbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction()?;
        let ts = now_ms();
        let purged_envelopes = tx.execute(
            "DELETE FROM envelopes WHERE expires_at <= ?1",
            params![ts],
        )?;
        let expired_paths: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT storage_path FROM media_blobs WHERE expires_at <= ?1")?;
            let rows = stmt.query_map(params![ts], |r| r.get(0))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        tx.execute(
            "DELETE FROM media_blobs WHERE expires_at <= ?1",
            params![ts],
        )?;
        // Garbage-collect claimed KeyPackages (> 1 hour old) and expired rate-limit entries (> 2 min).
        tx.execute(
            "DELETE FROM key_packages WHERE claimed_at IS NOT NULL AND claimed_at <= ?1",
            params![ts - 3_600_000],
        )?;
        tx.execute(
            "DELETE FROM key_claim_log WHERE claimed_at <= ?1",
            params![ts - 120_000],
        )?;
        tx.commit()?;
        Ok((purged_envelopes, expired_paths))
    }
}
