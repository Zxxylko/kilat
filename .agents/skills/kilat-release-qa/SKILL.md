---
name: kilat-release-qa
description: >-
  Testing, performance benchmarking, and preflight checklist for Kilat
  (`kilat-core`, `kilat-server`, and `Kilat.app`): verifies E2EE invariants,
  RAM/startup/binary budgets, SQLCipher protection, offline reconnect behavior,
  and self-host readiness. Use before completing a milestone or shipping a build.
---

# kilat-release-qa

Verifies both **security correctness** and **lightweight performance targets**
before any milestone is considered done.

## Functional & Security Checks

1. `cargo test --workspace` passes with zero failing tests.
2. Two `kilat-cli` instances exchange 1-on-1 E2EE text through `kilat-server`
   (including offline queue: send while recipient offline, verify delivery on reconnect).
3. Inspect server SQLite DB (`envelopes` table) to confirm zero plaintext
   messages and deletion after recipient `ACK`.
4. Attempt to open client SQLCipher DB using standard `sqlite3` without the
   Keychain key — must fail.
5. Verify duplicate `msg_id` delivery does not create duplicate messages or
   corrupt FTS5 search results.
6. Verify tampered media ciphertext fails `AES-256-GCM` authentication.

## Performance Budgets (Apple Silicon macOS)

| Metric | Target | Fail Threshold |
| --- | --- | --- |
| `Kilat.app` idle RAM (60s) | 30–60 MB | > 90 MB |
| Cold startup to interactive | < 500 ms | > 1000 ms |
| Idle CPU (60s) | < 0.5% | > 2.0% |
| `Kilat.app` bundle size | 15–30 MB | > 50 MB |
| `kilat-server` release binary | < 15 MB | > 25 MB |
| FTS5 search (10k messages) | < 100 ms | > 300 ms |

## Self-Host Preflight

- [ ] TLS 1.3 enabled via reverse proxy (e.g. Caddy) or `rustls` certs
- [ ] `kilat-server` running with SQLite WAL mode and periodic TTL cleanup
- [ ] No debug logs printing payloads, tokens, or keys
- [ ] Release build compiled cleanly (`cargo build --release`)
