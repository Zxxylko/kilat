//! End-to-End Release Gate & QA Integration Tests for Kilat (Milestone M0).
//!
//! Covers every functional & security invariant from `PRD.md` §8 and `.agents/skills/kilat-release-qa`:
//! 1. 1-on-1 OpenMLS (RFC 9420) E2EE messaging + delivery/read receipts + restart persistence.
//! 2. Server SQLite WAL inspection proving ZERO plaintext messages/titles/tokens + immediate deletion on ACK.
//! 3. Client SQLCipher verification proving standard `/usr/bin/sqlite3` fails without Keychain master key.
//! 4. Offline outbox queueing while server is unreachable, flushing automatically on reconnect.
//! 5. AES-256-GCM encrypted media upload/download + zero-plaintext blob storage check.
//! 6. 3-member OpenMLS group E2EE chat (`Flow S05`).
//! 7. Two separate `kilat-cli` OS processes exchanging E2EE messages & FTS5 search results.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use kilat_core::keychain::MemorySecretStore;
use kilat_core::KilatClient;
use kilat_server::routes::build_router;
use kilat_server::spawn_loopback_server;
use kilat_server::state::AppState;
use rusqlite::Connection;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

fn assert_dir_contains_no_bytes(dir: &Path, forbidden_needle: &[u8]) {
    let entries = std::fs::read_dir(dir).expect("read_dir");
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            assert_dir_contains_no_bytes(&path, forbidden_needle);
        } else if let Ok(bytes) = std::fs::read(&path) {
            let leaked = bytes
                .windows(forbidden_needle.len())
                .any(|w| w == forbidden_needle);
            assert!(
                !leaked,
                "SECURITY VIOLATION: server file {} leaked plaintext {:?}",
                path.display(),
                String::from_utf8_lossy(forbidden_needle)
            );
        }
    }
}

#[test]
fn e2ee_1on1_zero_server_plaintext_sqlcipher_guard_and_restart_persistence() {
    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let alice_dir = tmp.path().join("alice");
    let bob_dir = tmp.path().join("bob");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut server = rt
        .block_on(spawn_loopback_server(&server_dir))
        .expect("spawn test relay server");
    let server_url = server.base_url.clone();

    let alice_secrets = Arc::new(MemorySecretStore::new());
    let bob_secrets = Arc::new(MemorySecretStore::new());

    let alice =
        KilatClient::open_with_secret_store("alice", alice_dir.clone(), alice_secrets.clone())
            .unwrap();
    let bob =
        KilatClient::open_with_secret_store("bob", bob_dir.clone(), bob_secrets.clone()).unwrap();

    let alice_acct = alice
        .register_account(
            server_url.clone(),
            "alice".into(),
            "Alice Putri".into(),
            "Alice MacBook Air".into(),
        )
        .unwrap();
    let _bob_acct = bob
        .register_account(
            server_url.clone(),
            "bob".into(),
            "Bob Santoso".into(),
            "Bob MacBook Pro".into(),
        )
        .unwrap();

    // 1. Alice sends a secret E2EE message while Bob has not connected to WebSocket yet.
    let secret_text = "KodePeluncuranKilatSangatRahasia_99481";
    let sent_msg = alice
        .send_text_message("bob".into(), secret_text.into(), None)
        .unwrap();
    assert_eq!(sent_msg.status, "sent");

    // 2. Inspect server SQLite DB BEFORE Bob syncs:
    //    - Welcome + App envelopes are queued in `envelopes`.
    //    - ZERO plaintext exists in `envelopes.ciphertext` or anywhere in `server_dir` (including WAL)!
    let server_db_path = server_dir.join("server.db");
    {
        let sconn = Connection::open(&server_db_path).unwrap();
        let pending_count: i64 = sconn
            .query_row("SELECT COUNT(*) FROM envelopes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pending_count, 2, "expected Welcome + App envelopes queued for offline Bob");

        // Verify KeyPackages batch >= 10 was uploaded at registration (12 uploaded, 1 claimed = 11 left).
        let bob_kp_left: i64 = sconn
            .query_row(
                "SELECT COUNT(*) FROM key_packages WHERE claimed_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bob_kp_left >= 10);
    }
    assert_dir_contains_no_bytes(&server_dir, secret_text.as_bytes());
    assert_dir_contains_no_bytes(&server_dir, b"KodePeluncuranKilat");

    // 3. Verify standard `/usr/bin/sqlite3` CANNOT read Alice's SQLCipher database!
    let alice_db_path = alice_dir.join("kilat.db");
    let sqlite_cli_out = Command::new("sqlite3")
        .arg(&alice_db_path)
        .arg("SELECT body_text FROM messages;")
        .output()
        .expect("run /usr/bin/sqlite3");
    assert!(
        !sqlite_cli_out.status.success(),
        "SECURITY VIOLATION: standard sqlite3 opened encrypted SQLCipher client DB!"
    );

    // 4. Bob connects & syncs: decrypts Welcome + App message, sends ACK + encrypted Delivered receipt.
    let bob_sync = bob.sync_once().unwrap();
    assert_eq!(bob_sync.received_messages, 1);

    // 5. Inspect server SQLite DB AFTER Bob's ACK: Bob's envelopes MUST be deleted!
    {
        let sconn = Connection::open(&server_db_path).unwrap();
        let bob_remaining: i64 = sconn
            .query_row(
                "SELECT COUNT(*) FROM envelopes e JOIN devices d ON d.id = e.to_device_id WHERE d.user_id != ?1",
                [&alice_acct.user_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bob_remaining, 0, "server must delete Bob's envelopes immediately after ACK");
    }

    let bob_convs = bob.list_conversations().unwrap();
    assert_eq!(bob_convs.len(), 1);
    let bob_conv_id = bob_convs[0].id.clone();
    let bob_msgs = bob.list_messages(bob_conv_id.clone(), 50).unwrap();
    assert_eq!(bob_msgs.len(), 1);
    assert_eq!(bob_msgs[0].body_text, secret_text);

    // 6. Alice syncs Bob's encrypted Delivered receipt -> status becomes `delivered`,
    //    then Bob marks read -> Alice syncs Read receipt -> status becomes `read`!
    alice.sync_once().unwrap();
    let alice_conv_id = alice.list_conversations().unwrap()[0].id.clone();
    assert_eq!(
        alice.list_messages(alice_conv_id.clone(), 10).unwrap()[0].status,
        "delivered"
    );

    bob.mark_conversation_read(bob_conv_id.clone()).unwrap();
    bob.sync_once().unwrap();
    alice.sync_once().unwrap();
    assert_eq!(
        alice.list_messages(alice_conv_id.clone(), 10).unwrap()[0].status,
        "read"
    );

    // 7. Verify 60-digit Safety Number matches identically on both ends (zero server calls).
    let sn_alice = alice.verify_safety_number("bob".into()).unwrap();
    let sn_bob = bob.verify_safety_number("alice".into()).unwrap();
    assert_eq!(sn_alice.safety_number, sn_bob.safety_number);
    assert_eq!(
        sn_alice
            .safety_number
            .chars()
            .filter(|c| c.is_ascii_digit())
            .count(),
        60
    );

    // 8. Drop both clients and reopen from SQLCipher to prove full OpenMLS ratchet state persistence!
    drop(alice);
    drop(bob);

    let alice_reopened =
        KilatClient::open_with_secret_store("alice", alice_dir, alice_secrets).unwrap();
    let bob_reopened = KilatClient::open_with_secret_store("bob", bob_dir, bob_secrets).unwrap();

    bob_reopened
        .send_text_message("alice".into(), "Balasan setelah restart aplikasi!".into(), None)
        .unwrap();
    let rep = alice_reopened.sync_once().unwrap();
    assert_eq!(rep.received_messages, 1);
    let hits = alice_reopened
        .search_messages("Balasan setelah restart".into(), 10)
        .unwrap();
    assert_eq!(hits.len(), 1);

    server.shutdown();
}

#[test]
fn offline_outbox_queues_when_disconnected_and_flushes_on_reconnect() {
    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let alice_dir = tmp.path().join("alice");
    let bob_dir = tmp.path().join("bob");

    let rt = tokio::runtime::Runtime::new().unwrap();

    // Bind a fixed loopback port so we can stop and restart the relay on the exact same address.
    let (addr, shutdown_tx1) = rt.block_on(async {
        let state = AppState::new(&server_dir).unwrap();
        let app = build_router(state);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        (addr, tx)
    });
    let server_url = format!("http://{addr}");

    let alice = KilatClient::open_with_secret_store(
        "alice",
        alice_dir,
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let bob =
        KilatClient::open_with_secret_store("bob", bob_dir, Arc::new(MemorySecretStore::new()))
            .unwrap();

    alice
        .register_account(server_url.clone(), "alice".into(), "Alice".into(), "Mac".into())
        .unwrap();
    bob.register_account(server_url.clone(), "bob".into(), "Bob".into(), "Mac".into())
        .unwrap();

    // Establish initial MLS session while online.
    alice
        .send_text_message("bob".into(), "Halo pertama online".into(), None)
        .unwrap();
    bob.sync_once().unwrap();

    // Take server OFFLINE!
    let _ = shutdown_tx1.send(());
    std::thread::sleep(std::time::Duration::from_millis(50));

    // Alice sends while completely offline -> must succeed locally with status == "queued"!
    let queued_msg = alice
        .send_text_message(
            "bob".into(),
            "Pesan ditulis di pesawat tanpa internet".into(),
            None,
        )
        .unwrap();
    assert_eq!(queued_msg.status, "queued");

    // Bring relay server back ONLINE on the same address & SQLite WAL directory.
    let shutdown_tx2 = rt.block_on(async {
        let state = AppState::new(&server_dir).unwrap();
        let app = build_router(state);
        let listener = TcpListener::bind(addr).await.unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        tx
    });

    // Alice reconnects -> offline outbox flushes automatically -> status transitions `queued` -> `sent`!
    let flush_rep = alice.sync_once().unwrap();
    assert!(flush_rep.sent_frames >= 1);
    let alice_conv = alice.list_conversations().unwrap()[0].id.clone();
    let updated = alice
        .list_messages(alice_conv, 20)
        .unwrap()
        .into_iter()
        .find(|m| m.id == queued_msg.id)
        .unwrap();
    assert_eq!(updated.status, "sent");

    // Bob syncs and decrypts the message written while Alice was offline!
    let bob_rep = bob.sync_once().unwrap();
    assert_eq!(bob_rep.received_messages, 1);
    let hits = bob.search_messages("pesawat tanpa internet".into(), 5).unwrap();
    assert_eq!(hits.len(), 1);

    let _ = shutdown_tx2.send(());
}

#[test]
fn e2ee_media_attachment_and_3_member_openmls_group() {
    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut server = rt.block_on(spawn_loopback_server(&server_dir)).unwrap();
    let url = server.base_url.clone();

    let alice = KilatClient::open_with_secret_store(
        "alice",
        tmp.path().join("alice"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let bob = KilatClient::open_with_secret_store(
        "bob",
        tmp.path().join("bob"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let charlie = KilatClient::open_with_secret_store(
        "charlie",
        tmp.path().join("charlie"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();

    alice
        .register_account(url.clone(), "alice".into(), "Alice".into(), "Mac-A".into())
        .unwrap();
    bob.register_account(url.clone(), "bob".into(), "Bob".into(), "Mac-B".into())
        .unwrap();
    charlie
        .register_account(url, "charlie".into(), "Charlie".into(), "Mac-C".into())
        .unwrap();

    // Part 1: Encrypted Media Attachment (AES-256-GCM + MLS key transport)
    let raw_attachment = b"KILAT_CONFIDENTIAL_DESIGN_SPEC_BINARY_PAYLOAD_2026".repeat(64);
    let sent_media = alice
        .send_media_message(
            "bob".into(),
            "arsitektur-rahasia.pdf".into(),
            "application/pdf".into(),
            raw_attachment.clone(),
            "Dokumen arsitektur terenkripsi".into(),
        )
        .unwrap();
    assert!(sent_media.attachment.is_some());

    // Confirm server neither knows the filename nor contains plaintext attachment bytes!
    assert_dir_contains_no_bytes(&server_dir, b"KILAT_CONFIDENTIAL_DESIGN_SPEC");
    assert_dir_contains_no_bytes(&server_dir, b"arsitektur-rahasia.pdf");

    bob.sync_once().unwrap();
    let bob_dm_conv = bob.list_conversations().unwrap()[0].id.clone();
    let bob_dm_msgs = bob.list_messages(bob_dm_conv, 10).unwrap();
    assert_eq!(bob_dm_msgs.len(), 1);
    assert_eq!(
        bob_dm_msgs[0].attachment.as_ref().unwrap().file_name,
        "arsitektur-rahasia.pdf"
    );

    let recovered = bob
        .download_and_decrypt_media(bob_dm_msgs[0].id.clone())
        .unwrap();
    assert_eq!(recovered, raw_attachment);

    // Part 2: 3-Member OpenMLS Group E2EE (`Flow S05`)
    let group_title = "GrupRisetKriptografiKilat";
    let group_id = alice
        .create_group(
            group_title.into(),
            vec!["bob".into(), "charlie".into()],
        )
        .unwrap();
    alice
        .send_to_conversation(
            group_id.clone(),
            "Halo Bob & Charlie di grup OpenMLS!".into(),
        )
        .unwrap();

    // Confirm server never sees the plaintext group title!
    assert_dir_contains_no_bytes(&server_dir, group_title.as_bytes());

    assert_eq!(bob.sync_once().unwrap().received_messages, 1);
    assert_eq!(charlie.sync_once().unwrap().received_messages, 1);

    // Charlie replies to the group; both Alice and Bob decrypt Charlie's reply!
    charlie
        .send_to_conversation(group_id.clone(), "Siap Alice, Charlie hadir!".into())
        .unwrap();
    assert_eq!(alice.sync_once().unwrap().received_messages, 1);
    assert_eq!(bob.sync_once().unwrap().received_messages, 1);

    let alice_group_msgs = alice.list_messages(group_id, 20).unwrap();
    assert_eq!(alice_group_msgs.len(), 2);
    assert_eq!(alice_group_msgs[1].body_text, "Siap Alice, Charlie hadir!");

    server.shutdown();
}

#[test]
fn cli_two_process_e2ee_smoke_test() {
    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let alice_dir = tmp.path().join("cli_alice");
    let bob_dir = tmp.path().join("cli_bob");

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut server = rt.block_on(spawn_loopback_server(&server_dir)).unwrap();
    let url = server.base_url.clone();

    let bin = env!("CARGO_BIN_EXE_kilat-cli");
    let alice_key = "1111111111111111111111111111111111111111111111111111111111111111";
    let bob_key = "2222222222222222222222222222222222222222222222222222222222222222";

    let run_cli = |profile: &str, dir: &Path, key: &str, args: &[&str]| -> String {
        let out = Command::new(bin)
            .arg("--profile")
            .arg(profile)
            .arg("--data-dir")
            .arg(dir)
            .env("KILAT_EPHEMERAL_KEY_HEX", key)
            .args(args)
            .output()
            .expect("invoke kilat-cli");
        assert!(
            out.status.success(),
            "kilat-cli {:?} failed:\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    };

    run_cli(
        "alice",
        &alice_dir,
        alice_key,
        &["register", "--server", &url, "--handle", "alice", "--name", "Alice"],
    );
    run_cli(
        "bob",
        &bob_dir,
        bob_key,
        &["register", "--server", &url, "--handle", "bob", "--name", "Bob"],
    );

    run_cli(
        "alice",
        &alice_dir,
        alice_key,
        &[
            "send",
            "--to",
            "bob",
            "--text",
            "Halo dari proses terminal pertama!",
        ],
    );

    let sync_out = run_cli("bob", &bob_dir, bob_key, &["sync"]);
    assert!(sync_out.contains("received_messages=1"));

    let msgs_out = run_cli("bob", &bob_dir, bob_key, &["messages", "--mark-read"]);
    assert!(msgs_out.contains("Halo dari proses terminal pertama!"));

    let search_out = run_cli(
        "bob",
        &bob_dir,
        bob_key,
        &["search", "--query", "terminal pertama"],
    );
    assert!(search_out.contains("Found 1 match(es)"));

    server.shutdown();
}

#[test]
fn adversarial_spoofed_welcome_poison_queue_and_login_replay_defenses() {
    use kilat_core::crypto::{MlsCryptoEngine, MlsMemberIdentity};
    use kilat_core::network::RelayHttpClient;
    use kilat_proto::{b64_decode, EnvelopeKind, LoginRequest};

    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let rt = tokio::runtime::Runtime::new().unwrap();

    // 1. Server with optional invite code (`K-11`)
    let (addr, shutdown_tx) = rt.block_on(async {
        let state = AppState::new_with_invite(
            &server_dir,
            Some(zeroize::Zeroizing::new("RAHASIA-2027".to_string())),
        )
        .unwrap();
        let app = build_router(state.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        (addr, tx)
    });
    let url = format!("http://{addr}");

    let alice = KilatClient::open_with_secret_store(
        "alice",
        tmp.path().join("alice"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let bob = KilatClient::open_with_secret_store(
        "bob",
        tmp.path().join("bob"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let mallory_secrets = Arc::new(MemorySecretStore::new());
    let mallory = KilatClient::open_with_secret_store(
        "mallory",
        tmp.path().join("mallory"),
        mallory_secrets.clone(),
    )
    .unwrap();

    // Registration WITHOUT invite code or wrong invite code MUST fail (`403 Forbidden`).
    assert!(alice
        .register_account(url.clone(), "alice".into(), "Alice".into(), "Mac-A".into())
        .is_err());
    assert!(alice
        .register_account_with_invite(
            url.clone(),
            "alice".into(),
            "Alice".into(),
            "Mac-A".into(),
            Some("SALAH".into())
        )
        .is_err());

    let alice_acct = alice
        .register_account_with_invite(
            url.clone(),
            "alice".into(),
            "Alice Asli".into(),
            "Mac-A".into(),
            Some("RAHASIA-2027".into()),
        )
        .unwrap();
    let bob_acct = bob
        .register_account_with_invite(
            url.clone(),
            "bob".into(),
            "Bob".into(),
            "Mac-B".into(),
            Some("RAHASIA-2027".into()),
        )
        .unwrap();
    let mallory_acct = mallory
        .register_account_with_invite(
            url.clone(),
            "mallory".into(),
            "Mallory".into(),
            "Mac-M".into(),
            Some("RAHASIA-2027".into()),
        )
        .unwrap();

    // 2. Login challenge replay protection (`K-11`):
    //    Capture a valid signed LoginRequest and replay it twice -> 1st succeeds, 2nd MUST fail!
    {
        let mallory_store = kilat_core::storage::EncryptedStorage::open(
            &tmp.path().join("mallory/kilat.db"),
            &kilat_core::keychain::SecretStore::get_or_create_db_key(&*mallory_secrets, "mallory")
                .unwrap(),
        )
        .unwrap();
        let id_key = mallory_store.load_device_identity_key().unwrap().unwrap();
        let ts = kilat_core::storage::now_ms();
        let sig = MlsCryptoEngine::sign_login_challenge(&id_key, &mallory_acct.device_id, ts);
        let req = LoginRequest {
            device_id: mallory_acct.device_id.clone(),
            timestamp: ts,
            signature: sig,
        };
        let http = RelayHttpClient::new(&url).unwrap();
        let first = rt.block_on(http.login(&req));
        assert!(first.is_ok(), "first login with fresh timestamp must succeed");
        let replay = rt.block_on(http.login(&req));
        assert!(
            replay.is_err(),
            "SECURITY VIOLATION: server accepted a replayed Ed25519 login challenge!"
        );
    }

    // 3. Alice establishes a legitimate DM with Bob first so Bob pins Alice's real Ed25519 key.
    alice
        .send_text_message("bob".into(), "Halo Bob, ini Alice asli!".into(), None)
        .unwrap();
    assert_eq!(bob.sync_once().unwrap().received_messages, 1);
    let pinned_alice_before = bob.get_contact("alice".into()).unwrap().unwrap();

    // 4. Adversarial `B-01` + `K-07` attack:
    //    Mallory claims Bob's KeyPackage and crafts a malicious OpenMLS Welcome pretending to be
    //    `handle: "alice", user_id: alice_acct.user_id` signed by Mallory's own Ed25519 key,
    //    PLUS injects a corrupt poison ciphertext envelope into Bob's server queue!
    {
        let http = RelayHttpClient::new(&url).unwrap();
        // Refresh token since step 2 rotated Mallory's device token.
        mallory.refresh_session().unwrap();
        let fresh_tok =
            kilat_core::keychain::SecretStore::get_session_token(&*mallory_secrets, "mallory")
                .unwrap()
                .unwrap();

        let claimed_bob = rt
            .block_on(http.claim_key_packages(&fresh_tok, "bob"))
            .unwrap();
        let bob_dev = &claimed_bob.devices[0];
        let bob_kp = b64_decode(&bob_dev.key_package).unwrap();
        let bob_pub: [u8; 32] = b64_decode(&bob_dev.identity_pub)
            .unwrap()
            .try_into()
            .unwrap();

        let rogue_engine = MlsCryptoEngine::new();
        let rogue_key = MlsCryptoEngine::generate_device_identity_key();
        // Mallory spoofs Alice's user_id & handle while matching `from_device_id = mallory_acct.device_id`!
        let spoofed_cred = MlsMemberIdentity {
            user_id: alice_acct.user_id.clone(),
            handle: "alice".into(),
            display_name: "Alice Palsu".into(),
            device_id: mallory_acct.device_id.clone(),
        };
        let forged_invite = rogue_engine
            .create_group_with_peers(&rogue_key, &spoofed_cred, &[(&bob_kp, &bob_pub)])
            .unwrap();

        // Enqueue BOTH the forged Welcome AND a corrupt poison App envelope directly in server DB.
        let sdb = kilat_server::db::ServerDb::open(&server_dir.join("server.db")).unwrap();
        sdb.enqueue_envelope(
            "forged-welcome-1",
            &mallory_acct.device_id,
            &bob_acct.device_id,
            &forged_invite.group_id_hash,
            EnvelopeKind::Welcome,
            &forged_invite.welcome_bytes,
        )
        .unwrap();
        sdb.enqueue_envelope(
            "poison-garbage-2",
            &mallory_acct.device_id,
            &bob_acct.device_id,
            &forged_invite.group_id_hash,
            EnvelopeKind::App,
            b"corrupt-non-mls-bytes-that-must-not-brick-bob",
        )
        .unwrap();
    }

    // Real Alice sends another message behind Mallory's spoofed Welcome & poison frame!
    alice
        .send_text_message(
            "bob".into(),
            "Pesan valid Alice sesudah serangan poison!".into(),
            None,
        )
        .unwrap();

    // Bob syncs: MUST drop + ACK Mallory's forged Welcome & poison frame, preserve Alice's pinned key,
    // keep only 1 DM conversation, and decrypt Alice's valid message!
    let bob_rep = bob.sync_once().unwrap();
    assert_eq!(bob_rep.received_messages, 1);

    let bob_convs = bob.list_conversations().unwrap();
    assert_eq!(
        bob_convs.len(),
        1,
        "spoofed Welcome must NOT create a duplicate fake Alice conversation"
    );
    let pinned_alice_after = bob.get_contact("alice".into()).unwrap().unwrap();
    assert_eq!(
        pinned_alice_before.identity_pub_hex, pinned_alice_after.identity_pub_hex,
        "spoofed Welcome must NEVER overwrite Alice's pinned identity_pub"
    );
    assert!(!pinned_alice_after.key_changed);

    let _ = shutdown_tx.send(());
}

#[test]
fn backup_export_import_pagination_disappearing_preview_and_realtime_push() {
    let tmp = TempDir::new().unwrap();
    let server_dir = tmp.path().join("server");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut server = rt.block_on(spawn_loopback_server(&server_dir)).unwrap();
    let url = server.base_url.clone();

    let alice = KilatClient::open_with_secret_store(
        "alice",
        tmp.path().join("alice"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    let bob = KilatClient::open_with_secret_store(
        "bob",
        tmp.path().join("bob"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();

    alice
        .register_account(url.clone(), "alice".into(), "Alice".into(), "Mac-A".into())
        .unwrap();
    bob.register_account(url, "bob".into(), "Bob".into(), "Mac-B".into())
        .unwrap();

    // 1. Realtime WebSocket push (`K-09`): Bob parks on `wait_for_realtime_events`, Alice sends 120ms later.
    let bob_listener = bob.clone();
    let listen_handle = std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let rep = bob_listener.wait_for_realtime_events(5_000).unwrap();
        (rep, t0.elapsed())
    });
    std::thread::sleep(std::time::Duration::from_millis(120));
    alice
        .send_text_message("bob".into(), "Pesan realtime instan tanpa polling!".into(), None)
        .unwrap();

    let (push_rep, push_elapsed) = listen_handle.join().unwrap();
    assert_eq!(push_rep.received_messages, 1);
    assert!(
        push_elapsed.as_millis() < 1_500,
        "realtime push should return immediately on arrival, took {} ms",
        push_elapsed.as_millis()
    );

    // 2. Disappearing message (`1s`) must vanish from BOTH `messages` AND `conversations.last_preview` (`B-13`)!
    alice
        .send_text_message(
            "bob".into(),
            "RahasiaSatuDetikHarusHilangDariSidebar".into(),
            Some(1),
        )
        .unwrap();
    bob.sync_once().unwrap();
    assert_eq!(
        bob.list_conversations().unwrap()[0]
            .last_preview
            .as_deref(),
        Some("RahasiaSatuDetikHarusHilangDariSidebar")
    );
    std::thread::sleep(std::time::Duration::from_millis(1_150));

    let convs_after_expiry = bob.list_conversations().unwrap();
    assert_eq!(
        convs_after_expiry[0].last_preview.as_deref(),
        Some("Pesan realtime instan tanpa polling!"),
        "expired disappearing message must be scrubbed from sidebar last_preview"
    );
    assert!(bob
        .search_messages("RahasiaSatuDetikHarusHilangDariSidebar".into(), 10)
        .unwrap()
        .is_empty());

    // 3. Argon2id + AES-256-GCM Encrypted Backup Export & Import Roundtrip (`K-12`)
    let backup_blob = bob
        .export_encrypted_backup("PassphraseSangatKuat2027!".into())
        .unwrap();
    assert!(backup_blob.starts_with(b"KLBK1"));

    let restored_client = KilatClient::open_with_secret_store(
        "bob_restored",
        tmp.path().join("bob_restored"),
        Arc::new(MemorySecretStore::new()),
    )
    .unwrap();
    // Wrong passphrase must fail GCM authentication!
    assert!(restored_client
        .import_encrypted_backup(backup_blob.clone(), "PassphraseSalah123!".into())
        .is_err());

    let restored_count = restored_client
        .import_encrypted_backup(backup_blob, "PassphraseSangatKuat2027!".into())
        .unwrap();
    assert_eq!(restored_count, 1);
    assert_eq!(
        restored_client
            .search_messages("realtime instan".into(), 10)
            .unwrap()
            .len(),
        1
    );

    server.shutdown();
}
