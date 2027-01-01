-- ============================================================================
-- KILAT — Database Schemas (v1: Personal / Self-Hosted First)
-- Part A: Relay Server (SQLite WAL mode, portable to PostgreSQL)
-- Part B: Client Local DB (SQLite + SQLCipher + FTS5)
-- ============================================================================

-- ============================================================================
-- PART A: SERVER SCHEMA (Zero-Knowledge Relay — NO plaintext messages/keys)
-- ============================================================================

PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS users (
    id              TEXT PRIMARY KEY,              -- UUIDv4
    handle          TEXT NOT NULL UNIQUE,          -- lowercase username, e.g. 'zaidan'
    display_name    TEXT NOT NULL,                 -- minimal public profile
    created_at      INTEGER NOT NULL,              -- Unix epoch ms (UTC)
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
    id              TEXT PRIMARY KEY,              -- UUIDv4
    user_id         TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_name     TEXT NOT NULL,                 -- e.g. 'MacBook Pro'
    identity_pub    BLOB NOT NULL,                 -- Ed25519 public key (32 bytes)
    token_hash      BLOB NOT NULL UNIQUE,          -- SHA-256 of session bearer token
    last_seen_at    INTEGER NOT NULL,
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_devices_user ON devices(user_id);

CREATE TABLE IF NOT EXISTS key_packages (
    id              TEXT PRIMARY KEY,              -- UUIDv4
    device_id       TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    package_bytes   BLOB NOT NULL,                 -- TLS-serialized OpenMLS KeyPackage
    claimed_at      INTEGER,                       -- NULL = available
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_kp_available ON key_packages(device_id, claimed_at);

CREATE TABLE IF NOT EXISTS envelopes (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    msg_id          TEXT NOT NULL,                 -- Client-generated UUIDv4 (dedup key)
    from_device_id  TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    to_device_id    TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    group_id_hash   TEXT NOT NULL,                 -- SHA-256 hex of MLS group_id (opaque)
    kind            TEXT NOT NULL CHECK (kind IN ('welcome', 'commit', 'app')),
    ciphertext      BLOB NOT NULL,                 -- Opaque MLS ciphertext
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL               -- TTL cleanup (default +30 days)
);
CREATE INDEX IF NOT EXISTS idx_envelopes_recipient ON envelopes(to_device_id, id);
CREATE INDEX IF NOT EXISTS idx_envelopes_expiry ON envelopes(expires_at);
CREATE UNIQUE INDEX IF NOT EXISTS idx_envelopes_dedup ON envelopes(to_device_id, msg_id);

CREATE TABLE IF NOT EXISTS media_blobs (
    id              TEXT PRIMARY KEY,              -- UUIDv4
    uploader_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    sha256_hex      TEXT NOT NULL,                 -- Hash of ciphertext blob
    byte_size       INTEGER NOT NULL CHECK (byte_size > 0 AND byte_size <= 52428800),
    storage_path    TEXT NOT NULL,                 -- Relative path on server blob dir
    created_at      INTEGER NOT NULL,
    expires_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_media_expiry ON media_blobs(expires_at);


-- ============================================================================
-- PART B: CLIENT LOCAL SCHEMA (SQLCipher AES-256 encrypted at rest + FTS5)
-- Key is 32 random bytes stored exclusively in macOS Keychain.
-- ============================================================================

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
    identity_pub    BLOB NOT NULL,                 -- Last pinned Ed25519 pubkey
    verified        INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1)),
    key_changed     INTEGER NOT NULL DEFAULT 0 CHECK (key_changed IN (0, 1)),
    updated_at      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS conversations (
    id              TEXT PRIMARY KEY,              -- Hex-encoded MLS group_id
    kind            TEXT NOT NULL CHECK (kind IN ('dm', 'group')),
    title           TEXT NOT NULL,                 -- Stored encrypted via SQLCipher
    peer_user_id    TEXT REFERENCES contacts(user_id) ON DELETE SET NULL,
    disappear_secs  INTEGER,                       -- NULL = off
    unread_count    INTEGER NOT NULL DEFAULT 0,
    last_message_at INTEGER,
    last_preview    TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_conv_sort ON conversations(last_message_at DESC);

CREATE TABLE IF NOT EXISTS messages (
    id              TEXT PRIMARY KEY,              -- UUIDv4 (dedup with envelope msg_id)
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    sender_user_id  TEXT NOT NULL,
    is_outgoing     INTEGER NOT NULL CHECK (is_outgoing IN (0, 1)),
    body_text       TEXT NOT NULL,                 -- Plaintext ONLY inside SQLCipher DB
    reply_to_id     TEXT REFERENCES messages(id) ON DELETE SET NULL,
    status          TEXT NOT NULL CHECK (status IN ('queued', 'sent', 'delivered', 'read', 'failed')),
    created_at      INTEGER NOT NULL,              -- UTC epoch ms
    expires_at      INTEGER                        -- For disappearing messages
);
CREATE INDEX IF NOT EXISTS idx_msg_conv_time ON messages(conversation_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_msg_status ON messages(status) WHERE status = 'queued';

CREATE TABLE IF NOT EXISTS attachments (
    id              TEXT PRIMARY KEY,              -- UUIDv4
    message_id      TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    blob_id         TEXT NOT NULL,
    file_name       TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    byte_size       INTEGER NOT NULL,
    sha256_hex      TEXT NOT NULL,
    file_key        BLOB NOT NULL,                 -- 32-byte AES-256-GCM key (protected by SQLCipher)
    nonce           BLOB NOT NULL,                 -- 12-byte GCM nonce
    local_path      TEXT,                          -- Cached decrypted temp path (optional)
    created_at      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_attach_msg ON attachments(message_id);

-- Generic encrypted KV store backing OpenMLS StorageProvider
CREATE TABLE IF NOT EXISTS mls_kv_store (
    namespace       TEXT NOT NULL,
    key_bytes       BLOB NOT NULL,
    value_bytes     BLOB NOT NULL,
    PRIMARY KEY (namespace, key_bytes)
);

-- Instant offline full-text search (lives inside the encrypted SQLCipher file)
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    body_text,
    content='messages',
    content_rowid='rowid'
);
