# Architecture: Kilat (Rust Core + SwiftUI E2EE Messenger)

> **Status:** Locked v1 — Personal / Self-Hosted First
> **Platform:** macOS Native (Apple Silicon `arm64`, SwiftUI) + Rust Core (`kilat-core`) + Single-Binary Relay Server (`kilat-server`)

## 1. Locked Tech Stack

Every layer is chosen for **lowest RAM/binary footprint**, **native macOS feel**, **audited E2EE**, and **zero unnecessary infrastructure** (no Electron, no Docker required for local/personal dev).

| Layer | Choice | Why |
| --- | --- | --- |
| **macOS UI Shell** | SwiftUI (`Swift 6.4`, macOS AppKit bridges) | 100% Apple HIG native look, vibrancy sidebar, SF Symbols, Keychain/Touch ID, ~30–60 MB RAM idle |
| **FFI Bridge** | **UniFFI** (`uniffi` crate) | Generates type-safe Swift bindings directly from Rust Core without hand-written C glue |
| **Core Library** | **Rust** (`kilat-core`, `rustc 1.100+`) | Headless engine for crypto, networking, sync, local DB — reusable later for iOS/CLI |
| **E2EE Protocol** | **`openmls` (MLS / RFC 9420)** + `openmls_rust_crypto` | Unified modern E2EE for both 1-on-1 DMs and groups (Forward Secrecy + Post-Compromise Security) |
| **Media Crypto** | `aes-gcm` (AES-256-GCM) + `sha2` + `rand` | Client-side encryption per attachment before upload; key sent inside MLS envelope |
| **Local Storage** | SQLite + **SQLCipher** (`rusqlite` bundled-sqlcipher) + **FTS5** | Encrypted database at rest + instant offline full-text search |
| **Secret Storage** | macOS Keychain (`security-framework` / Swift Keychain) | Stores SQLCipher master key and identity key handle securely in OS enclave/keychain |
| **Memory Safety** | `zeroize` | Scrubs decrypted key material from RAM on drop |
| **Relay Server** | **Rust `axum` + `tokio` + WebSocket** (`kilat-server`) | Single lightweight binary (~10 MB), TLS 1.3 via `rustls` |
| **Server DB (v1)** | **SQLite (WAL mode)** via `sqlx` | Zero external DB daemon for personal/self-hosted use; portable to PostgreSQL later |
| **Blob Storage (v1)** | Local encrypted filesystem dir (S3/R2-ready trait) | Stores only AES-256-GCM ciphertext blobs; server cannot read media |
| **Wire Format** | `serde_json` (control HTTP) + binary length-prefixed / `postcard` (WS frames) | Fast, minimal, easy to inspect during v1 |

## 2. System Topology

```mermaid
flowchart LR
    subgraph macOS["macOS App (Kilat.app)"]
        UI["SwiftUI Shell\n(Split View, Cmd+K, Notifications)"]
        FFI["UniFFI Generated\nSwift Bindings"]
        CORE["kilat-core (Rust)\nopenmls · sync · WS client · media crypto"]
        DB["SQLCipher + FTS5\n(Encrypted Local DB)"]
        KC["macOS Keychain\n(Master Key + Auth Token)"]
        UI <--> FFI <--> CORE
        CORE <--> DB
        CORE <--> KC
    end

    subgraph Server["kilat-server (Single Rust Binary, Zero-Knowledge Relay)"]
        AX["axum HTTP + WebSocket\n(TLS 1.3 / rustls)"]
        SDB["SQLite WAL\n(Users, Devices, KeyPackages, Ciphertext Queue)"]
        BLOBS["Encrypted Media Store\n(Ciphertext Blobs Only)"]
        AX <--> SDB
        AX <--> BLOBS
    end

    CORE <-->|"HTTPS + WSS (TLS 1.3)"| AX
```

## 3. Repository Layout

```text
kilat/
├── Cargo.toml                  # Rust workspace (kilat-core, kilat-server, kilat-cli)
├── crates/
│   ├── kilat-proto/            # Shared wire types (REST DTOs, WS frame enums)
│   ├── kilat-core/             # Headless client library (openmls, SQLCipher, WS, media, UniFFI)
│   │   └── src/
│   │       ├── lib.rs          # UniFFI exported interface & event callback
│   │       ├── crypto.rs       # OpenMLS engine, Safety Number, AES-256-GCM media
│   │       ├── storage.rs      # SQLCipher + FTS5 + MLS KeyStore persistence
│   │       ├── network.rs      # HTTP + WSS reconnect loop & offline outbox
│   │       └── service.rs      # High-level use cases called by SwiftUI
│   ├── kilat-server/           # axum zero-knowledge relay + offline queue + blob store
│   └── kilat-cli/              # Terminal client for testing E2EE flows before UI
├── apps/
│   └── macos/                  # SwiftUI app (Kilat.app) linked to kilat-core via XCFramework
│       ├── Package.swift
│       └── Sources/KilatApp/   # SplitView, Sidebar, ConversationView, Settings, Cmd+K
└── replica/
    ├── architecture.md
    ├── schema.sql
    └── features.csv
```

## 4. Database Schema

See [schema.sql](./schema.sql) for the full DDL:
- **Server tables (4):** `users`, `devices`, `key_packages`, `envelopes` (+ `media_blobs`).
  - Zero plaintext message bodies, zero plaintext group names, zero encryption keys.
  - Envelopes are deleted immediately after recipient `ACK` (plus TTL cleanup job after 30 days).
- **Client local tables (5 + FTS5):** `local_account`, `conversations`, `messages`, `attachments`, `mls_kv_store`, `messages_fts`.
  - Entire database is encrypted with **SQLCipher** using a 256-bit random key stored in **macOS Keychain**.

## 5. API & WebSocket Contract

### Flow F01 — Registration & Device Key Upload
| Method & Path | Purpose | Auth | Input | Output |
| --- | --- | --- | --- | --- |
| `POST /v1/auth/register` | Create personal account + first device | Public (invite code optional) | `{ handle, display_name, device_name, identity_pub }` | `{ user_id, device_id, token }` |
| `POST /v1/auth/login` | Issue session token via signed challenge | Public | `{ device_id, timestamp, signature }` | `{ token }` |
| `POST /v1/keys/packages` | Upload batch of OpenMLS KeyPackages | Bearer | `{ packages: [base64...] }` | `{ uploaded: N }` |
| `GET /v1/keys/claim/:handle` | Fetch one unused KeyPackage per device of contact | Bearer | path `handle` | `{ user_id, devices: [{ device_id, key_package }] }` |

### Flow F02 — Messaging (Realtime WebSocket + Offline Queue)
| Channel | Purpose | Auth | Payload |
| --- | --- | --- | --- |
| `GET /v1/ws` | Upgrade to WebSocket relay | Bearer header | Server/client typed frames |
| `WS -> send` | Send opaque MLS ciphertext envelope | Session | `{ msg_id, to_device_id, group_id_hash, kind, ciphertext }` |
| `WS <- sent_ack` | Server persisted ciphertext into queue | Session | `{ msg_id, server_ts }` |
| `WS <- deliver` | Deliver envelope to recipient device | Session | `{ envelope_id, msg_id, from_device_id, kind, ciphertext, server_ts }` |
| `WS -> ack` | Recipient persisted & decrypted envelope; server deletes it | Session | `{ envelope_id }` |

Envelope `kind`: `welcome` (MLS Welcome), `commit` (epoch/member change), `app` (encrypted chat message/reaction/receipt).

### Flow F03 — Encrypted Media Attachments
| Method & Path | Purpose | Auth | Input | Output |
| --- | --- | --- | --- | --- |
| `POST /v1/media` | Upload AES-256-GCM ciphertext blob | Bearer | raw binary (max 50 MB) | `{ blob_id, sha256, size }` |
| `GET /v1/media/:blob_id` | Download encrypted blob | Bearer | path `blob_id` | raw binary stream |

### Flow F04 — Identity & Safety Number
- Computed 100% locally in `kilat-core` from both devices' MLS credential public keys (SHA-256 -> 60-digit numeric fingerprint / QR code). Zero server calls required.

### Flow F05 — Multi-Device & Key Hygiene
- Background check keeps at least **10 unused KeyPackages** uploaded per device.
- When a contact's identity key changes unexpectedly, UI shows a blocking warning banner until re-verified.

## 6. Parts That Bite (Edge Cases & Mitigations)

1. **MLS Epoch Races:** Two members committing at the same time in a group can fork state. Mitigation: server orders `commit` envelopes per `group_id_hash` with a monotonic sequence number; client rejects stale commits and applies the server-ordered winner.
2. **Duplicate Delivery / Idempotency:** WebSocket reconnects may re-deliver an un-ACKed envelope. Mitigation: client deduplicates on `msg_id` (unique constraint in `messages` table) before mutating UI or FTS5.
3. **Key Loss on Reinstall:** Without plaintext server storage, deleting local DB + Keychain loses message history. Mitigation: provide encrypted backup export (passphrase-derived Argon2id + AES-256-GCM) in Milestone 2.
4. **Offline Outbox:** Composer always writes to SQLCipher (`status = 'queued'`) first; background sender flushes when WebSocket reconnects with exponential backoff.
5. **macOS Memory & Sleep:** Wake-from-sleep drops TCP sockets silently. Mitigation: WebSocket ping/pong heartbeat every 20s + SwiftUI `NSWorkspace.didWakeNotification` triggers immediate reconnect.
6. **UniFFI Threading:** Never call blocking SQLCipher or crypto operations on SwiftUI's `@MainActor`. Run inside Rust's Tokio runtime and emit UI updates via callback/stream.
7. **Media Preview Safety:** Never hand arbitrary decrypted bytes straight to WebKit; render images via macOS `NSImage`/ImageIO sandboxed decoder and show explicit download/open confirmation for unknown file types.

## 7. Build Order (Vertical Slice First)

1. **M0 — Workspace & E2EE Proof (CLI):** `kilat-proto`, `kilat-server` (auth + KeyPackage + WS relay + SQLite), `kilat-core` (OpenMLS + SQLCipher), and `kilat-cli` sending/receiving real E2EE messages between two local terminals.
2. **M1 — macOS App Shell (SwiftUI + UniFFI):** Generate XCFramework + Swift bindings, build S01–S03 (Onboarding, Clean Split View Sidebar, Conversation View, Composer, Dark/Light mode).
3. **M2 — Hardening & Polish:** Encrypted media (F03), Safety Number verification (S04), Touch ID App Lock (S07), `Cmd+K` Command Palette (S08), FTS5 search, offline queue UI.
4. **M3 — Groups & Self-Host Deployment:** Group creation UI (S05), MLS epoch ordering, encrypted backup export, TLS/reverse-proxy guide (Caddy/Cloudflared) for personal VPS.

## 8. Next Step

Run `/replica-design` to lock the macOS design tokens (Light/Dark palette, typography, spacing, message bubble & sidebar specs), or jump straight into scaffolding **M0** (`Cargo.toml`, `kilat-proto`, `kilat-server`, `kilat-core`, `kilat-cli`).
