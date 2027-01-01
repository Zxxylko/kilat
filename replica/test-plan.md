# Kilat Test Plan (`replica-test` + `kilat-release-qa`)

Covers Flows `F01`–`F05` and Screens `S01`–`S08` across happy paths, edge cases, and adversarial negative cases.

## Flow F01 — Registration, Invite Code & Device Identity (`S01`)
- **F01-H1 (Happy):** Register `@alice` with Ed25519 keypair + 12 OpenMLS KeyPackages; master key stored in macOS Keychain; server stores only `identity_pub` and SHA-256 `token_hash`.
- **F01-E1 (Edge):** Handle normalization (`@Zaidan_01` -> `zaidan_01`), IPv6 loopback `http://[::1]:8443` allowed while `http://localhost.evil.tld` rejected.
- **F01-N1 (Negative):** Reject non-loopback `http://` with `InsecureTransport`; reject missing/wrong `--invite-code` with `HTTP 403`; reject replayed signed `/v1/auth/login` challenge within 5-minute window (`HTTP 401`).

## Flow F02 — 1-on-1 & Group OpenMLS E2EE Messaging, Realtime Push & Offline Outbox (`S02`, `S03`, `S05`)
- **F02-H1 (Happy):** Realtime WebSocket delivery (`wait_for_realtime_events`, `< 20 ms`), status transitions `queued` -> `sent` -> `delivered` -> `read`, immediate envelope deletion on server `ACK`.
- **F02-H2 (Happy):** 3-member OpenMLS group (`Alice`, `Bob`, `Charlie`), zero plaintext group title on server, bidirectional encrypted messaging.
- **F02-E1 (Edge):** Send while server is offline (`status = 'queued'` in SQLCipher `offline_outbox`), auto-flush on reconnect; process restart persistence via `mls_kv_store`; 500+ message timeline pagination returns newest window in chronological order.
- **F02-N1 (Negative / Adversarial):** Mallory sends spoofed OpenMLS `Welcome` claiming Alice's `user_id`/`handle` signed with Mallory's key + corrupt poison ciphertext -> rejected via server directory cross-check, ACKed so inbox never stalls, Alice's pinned key untouched.
- **F02-N2 (Negative):** Scoped `Receipt` cannot mutate messages outside its conversation or incoming messages; duplicate `create_group` handles & self-handle rejected.

## Flow F03 — Client-Side AES-256-GCM Encrypted Media (`S03`, `S06`)
- **F03-H1 (Happy):** Encrypt attachment with fresh `OsRng` 256-bit key & 96-bit nonce, upload opaque blob (`<= 50 MB`), transport key inside OpenMLS message, verify SHA-256 + GCM tag on download, render image via sandboxed `ImageIO`.
- **F03-N1 (Negative):** Tampered ciphertext or wrong key rejected; malicious incoming filename (`../../.zshrc`, NUL/control chars) sanitized to safe basename; per-user 250 MiB server quota enforced.

## Flow F04 & F05 — Safety Number, Multi-Device Key Pinning, App Lock & Backups (`S04`, `S07`, `S08`)
- **F04-H1 (Happy):** Order-independent 60-digit Safety Number + CoreImage QR matches identically on both peers; `Cmd+K` FTS5 search over 10,000 encrypted messages finishes in `< 100 ms`; Argon2id + AES-256-GCM `.klbk` backup export & import roundtrip.
- **F04-E1 (Edge):** Disappearing message (`expires_at`) purged from `messages`, `messages_fts`, `conversations.last_preview`, and RAM `imageThumbnails` cache (`PRAGMA secure_delete = ON`).
- **F04-N1 (Negative):** Standard `/usr/bin/sqlite3` fails on `kilat.db`; `AppLockManager` fails closed when `LAContext` is unavailable, unmounts all floating sheets, disables menu items, and redacts notifications while locked; production `dist/Kilat.app` contains zero `KILAT_QA_*` / `KILAT_EPHEMERAL_KEY_HEX` strings.
