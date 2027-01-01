---
name: rust-e2ee-security
description: >-
  Security and cryptography guardrails for Kilat's Rust core (`kilat-core` and
  `kilat-server`): OpenMLS (RFC 9420), AES-256-GCM media encryption, SQLCipher,
  macOS Keychain, zeroize, TLS 1.3, and zero-plaintext logging. Use whenever
  writing or reviewing crypto, auth, storage, WebSocket relay, or media upload
  code in Kilat.
---

# rust-e2ee-security

Enforces strict security standards for Kilat. Never compromise these rules for
convenience or debugging shortcuts.

## Non-Negotiable Rules

1. **No custom cryptography.** Use audited crates only: `openmls` +
   `openmls_rust_crypto` (MLS RFC 9420), `aes-gcm` (AES-256-GCM), `sha2`,
   `rand::rngs::OsRng`, `argon2`, `rustls`, `zeroize`.
2. **Zero plaintext on the server.** `kilat-server` may only store/route
   `users`, `devices`, `identity_pub`, `token_hash` (SHA-256), opaque MLS
   `KeyPackage`s, opaque `ciphertext` envelopes, and encrypted media blobs.
   Never store message text, group titles, file keys, or raw bearer tokens.
3. **No sensitive logging.** Never log decrypted message bodies, private keys,
   nonces, file keys, SQLCipher master keys, or bearer tokens — not even at
   `TRACE`/`DEBUG`.
4. **Memory hygiene.** Wrap secret key material in `Zeroizing<Vec<u8>>` or
   `#[derive(Zeroize, ZeroizeOnDrop)]`.
5. **Local DB encryption.** Always open client SQLite via SQLCipher with the
   32-byte random key fetched from macOS Keychain (`security-framework`).
   Verify opening the DB fails without the key.
6. **Fresh nonces always.** Generate a new 12-byte random nonce from `OsRng`
   for every `AES-256-GCM` media encryption; never reuse a `(key, nonce)` pair.
7. **Idempotency & replay safety.** Deduplicate envelopes by `msg_id` before
   updating UI or FTS5. Validate sender device ownership on every server route.
8. **Transport security.** Require TLS 1.3 (`rustls`) outside `127.0.0.1` local
   testing. Refuse plaintext `http://` / `ws://` for non-localhost endpoints.

## Review Checklist Before Finishing Any Security-Sensitive Change

- [ ] No raw keys, tokens, or plaintext bodies in logs, panics, or error strings
- [ ] `envelopes` rows deleted after recipient `ACK` (plus 30-day TTL)
- [ ] Upload size enforced (`<= 50 MB`) and SHA-256 verified on download
- [ ] Unknown file types never auto-opened; images decoded via sandboxed ImageIO
- [ ] Unit test covers wrong-key failure and tampered-ciphertext rejection
