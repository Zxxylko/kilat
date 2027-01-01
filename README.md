# Kilat

Lightweight, native macOS End-to-End Encrypted (E2EE) messenger powered by **SwiftUI (`Swift 6.4`)**, a **Rust Core (`kilat-core`)** bridged via **UniFFI**, **OpenMLS (RFC 9420)**, **SQLCipher + FTS5**, **macOS Keychain**, and a single-binary **Zero-Knowledge Relay Server (`kilat-server`)**.

## Highlights

- **12 MB Native macOS App (`dist/Kilat.app`):** Pure Apple HIG `NavigationSplitView` with vibrancy sidebar, `SF Pro`, `SF Symbols`, automatic Light/Dark mode, and zero Electron/CEF overhead.
- **4.2 MB Zero-Knowledge Server (`kilat-server`):** Single Rust binary (`axum` + WebSocket + `rustls` TLS 1.3 + SQLite WAL). Stores zero plaintext messages, group titles, filenames, or raw bearer tokens, and deletes envelopes immediately on recipient `ACK`.
- **Audited Cryptography:** OpenMLS (`MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`) for 1-on-1 DMs & groups, `AES-256-GCM` per-file attachment encryption with fresh `OsRng` nonces, `SQLCipher` AES-256 local storage unlocked via **macOS Keychain**, 60-digit Safety Number + CoreImage QR verification, and `Argon2id + AES-256-GCM` encrypted backups.
- **Keyboard-First macOS Shortcuts:**
  - `Cmd + K` — Command Palette & instant offline SQLite FTS5 search
  - `Cmd + N` / `Cmd + Shift + N` — New 1-on-1 E2EE chat / New OpenMLS Group
  - `Cmd + F` — Filter active conversation
  - `Cmd + I` — Toggle Contact, 60-digit Safety Number QR & Disappearing Timer Inspector
  - `Cmd + Shift + L` — Lock app immediately (Touch ID / macOS Password)

## Repository Layout

- [`PRD.md`](./PRD.md) — Product Requirements Document (v2.0)
- [`replica/architecture.md`](./replica/architecture.md) — System topology, threat mitigations & wire contracts
- [`replica/schema.sql`](./replica/schema.sql) — Server (SQLite WAL) & Client (SQLCipher + FTS5) schemas
- [`replica/design-system.md`](./replica/design-system.md) — macOS Apple HIG design tokens & WCAG contrast table
- [`replica/features.csv`](./replica/features.csv) — Feature matrix
- `crates/kilat-proto` — Shared REST DTOs, WebSocket frames & inner encrypted MLS payloads
- `crates/kilat-server` — Zero-knowledge `axum` + WebSocket + TLS 1.3 relay server
- `crates/kilat-core` — Headless Rust engine (OpenMLS, AES-256-GCM, SQLCipher, Keychain, UniFFI)
- `crates/kilat-cli` — Terminal E2EE client & integration QA suite
- `apps/macos` — Native SwiftUI macOS application (`Kilat.app`, Swift 6 strict concurrency)
- `scripts/build-macos-app.sh` — Builds Rust release binaries, generates UniFFI Swift bindings & packages `dist/Kilat.app`
- `scripts/verify-release-gate.sh` — End-to-end `Kilat.app` ↔ `kilat-server` ↔ `kilat-cli` QA & RAM/startup benchmark

## Build & Run

```bash
# 1. Build Rust binaries, generate UniFFI Swift bindings, and package dist/Kilat.app
./scripts/build-macos-app.sh

# 2. Start the local self-hosted relay server
./target/release/kilat-server --bind 127.0.0.1:8443 --data-dir ./tmp-data/server

# 3. Launch Kilat.app
open ./dist/Kilat.app

# 4. Run full Rust test suite + Release Gate E2EE & performance verification
cargo test --workspace
./scripts/verify-release-gate.sh
```
