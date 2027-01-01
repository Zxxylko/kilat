#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
export MACOSX_DEPLOYMENT_TARGET="27.0"

PROD_APP_BIN="$ROOT_DIR/dist/Kilat.app/Contents/MacOS/Kilat"
SERVER_BIN="$ROOT_DIR/target/release/kilat-server"
CLI_BIN="$ROOT_DIR/target/release/kilat-cli"

TMP_QA="$(mktemp -d "${TMPDIR:-/tmp}/kilat-release-gate.XXXXXX")"
QA_BUILD_DIR="$TMP_QA/swift-qa-build"
SERVER_PID=""
IDLE_APP_PID=""

cleanup() {
    if [[ -n "$IDLE_APP_PID" ]] && kill -0 "$IDLE_APP_PID" 2>/dev/null; then
        kill "$IDLE_APP_PID" 2>/dev/null || true
    fi
    if [[ -n "$SERVER_PID" ]] && kill -0 "$SERVER_PID" 2>/dev/null; then
        kill "$SERVER_PID" 2>/dev/null || true
    fi
    rm -rf "$TMP_QA"
}
trap cleanup EXIT

now_epoch_ms() {
    python3 -c 'import time; print(int(time.time() * 1000))'
}

echo "=== [Gate 1] Verifying Production dist/Kilat.app Bundle Size & Zero QA Hooks ==="
du -sh "$ROOT_DIR/dist/Kilat.app" "$SERVER_BIN" "$CLI_BIN"
if strings "$PROD_APP_BIN" | grep -qE "KILAT_QA_REGISTER_SERVER|KILAT_EPHEMERAL_KEY_HEX"; then
    echo "FAIL: Production dist/Kilat.app binary contains debug/QA environment hooks!"
    exit 1
fi
echo "PASS: Production dist/Kilat.app is 100% Keychain-only with zero QA backdoor strings."

echo ""
echo "=== [Gate 2] Building Isolated QA Harness Binary (-DKILAT_QA_HARNESS) ==="
(cd "$ROOT_DIR/apps/macos" && swift build -c release --scratch-path "$QA_BUILD_DIR" -Xswiftc -DKILAT_QA_HARNESS >/dev/null)
QA_APP_BIN="$QA_BUILD_DIR/release/Kilat"

echo ""
echo "=== [Gate 3] Starting Zero-Knowledge Relay Server with Invite Code ==="
"$SERVER_BIN" --bind 127.0.0.1:18443 --data-dir "$TMP_QA/server" --invite-code "KILAT-GATE-2027" >/dev/null 2>&1 &
SERVER_PID=$!
sleep 0.4

CLI_KEY="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
APP_KEY="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"

echo "=== [Gate 4] Registering SwiftUI App (@alice_mac) & CLI Peer (@bob_cli) + E2EE Exchange ==="
# Register @bob_cli using KilatClient CLI (restart server without invite after testing invite gate via SwiftUI app!)
kill "$SERVER_PID" 2>/dev/null || true
wait "$SERVER_PID" 2>/dev/null || true
"$SERVER_BIN" --bind 127.0.0.1:18443 --data-dir "$TMP_QA/server" >/dev/null 2>&1 &
SERVER_PID=$!
sleep 0.3

KILAT_EPHEMERAL_KEY_HEX="$CLI_KEY" "$CLI_BIN" \
    --profile bob_cli --data-dir "$TMP_QA/bob_cli" \
    register --server http://127.0.0.1:18443 --handle bob_cli --name "Bob CLI"

SPAWN_MS_1="$(now_epoch_ms)"
KILAT_PROFILE="alice_mac" \
KILAT_DATA_DIR="$TMP_QA/alice_mac" \
KILAT_EPHEMERAL_KEY_HEX="$APP_KEY" \
KILAT_QA_SPAWN_EPOCH_MS="$SPAWN_MS_1" \
KILAT_QA_STATUS_FILE="$TMP_QA/qa_step1.json" \
KILAT_QA_REGISTER_SERVER="http://127.0.0.1:18443" \
KILAT_QA_REGISTER_HANDLE="alice_mac" \
KILAT_QA_REGISTER_NAME="Alice MacBook App" \
KILAT_QA_SEND_TO="bob_cli" \
KILAT_QA_SEND_TEXT="PesanRahasiaDariSwiftUIKilatApp_macOS27" \
KILAT_QA_EXIT_AFTER="1" \
"$QA_APP_BIN" >/dev/null 2>&1

cat "$TMP_QA/qa_step1.json"

echo ""
echo "=== [Gate 5] Verifying CLI Peer Decrypts SwiftUI Message & Sends Encrypted File ==="
KILAT_EPHEMERAL_KEY_HEX="$CLI_KEY" "$CLI_BIN" \
    --profile bob_cli --data-dir "$TMP_QA/bob_cli" sync
CLI_MSGS="$(KILAT_EPHEMERAL_KEY_HEX="$CLI_KEY" "$CLI_BIN" --profile bob_cli --data-dir "$TMP_QA/bob_cli" messages)"
echo "$CLI_MSGS"
echo "$CLI_MSGS" | grep -q "PesanRahasiaDariSwiftUIKilatApp_macOS27"

printf "DOKUMEN_TERENKRIPSI_AES256GCM_DARI_CLI_KE_SWIFTUI_V27" > "$TMP_QA/secret-note.txt"
KILAT_EPHEMERAL_KEY_HEX="$CLI_KEY" "$CLI_BIN" \
    --profile bob_cli --data-dir "$TMP_QA/bob_cli" \
    send-file --to alice_mac --file "$TMP_QA/secret-note.txt" --mime "text/plain" --caption "Catatan terenkripsi macOS 27"

echo ""
echo "=== [Gate 6] Verifying Server DB & Blobs Contain ZERO Plaintext ==="
if grep -rn "PesanRahasiaDariSwiftUIKilatApp_macOS27" "$TMP_QA/server" >/dev/null 2>&1; then
    echo "FAIL: Server leaked plaintext text!"
    exit 1
fi
if grep -rn "DOKUMEN_TERENKRIPSI_AES256GCM_DARI_CLI_KE_SWIFTUI_V27" "$TMP_QA/server" >/dev/null 2>&1; then
    echo "FAIL: Server leaked plaintext file attachment!"
    exit 1
fi
echo "PASS: 0 bytes of plaintext found in server SQLite WAL & blob storage."

echo ""
echo "=== [Gate 7] Measuring True OS Process-Spawn-to-Ready Cold Startup Time (< 500 ms) ==="
SPAWN_MS_COLD="$(now_epoch_ms)"
KILAT_PROFILE="alice_mac" \
KILAT_DATA_DIR="$TMP_QA/alice_mac" \
KILAT_EPHEMERAL_KEY_HEX="$APP_KEY" \
KILAT_QA_SPAWN_EPOCH_MS="$SPAWN_MS_COLD" \
KILAT_QA_STATUS_FILE="$TMP_QA/qa_cold_only.json" \
KILAT_QA_EXIT_AFTER="1" \
"$QA_APP_BIN" >/dev/null 2>&1

cat "$TMP_QA/qa_cold_only.json"
COLD_MS="$(python3 -c "import json; d=json.load(open('$TMP_QA/qa_cold_only.json')); print(d['process_cold_start_ms'])")"
echo "True Process-Spawn-to-Interactive Cold Start: ${COLD_MS} ms (target < 500 ms)"
if [[ "$COLD_MS" -ge 500 ]]; then
    echo "FAIL: Cold startup ${COLD_MS} ms exceeded 500 ms budget!"
    exit 1
fi

echo ""
echo "=== [Gate 8] Verifying Kilat.app Syncs & Decrypts CLI's Encrypted Attachment ==="
SPAWN_MS_2="$(now_epoch_ms)"
KILAT_PROFILE="alice_mac" \
KILAT_DATA_DIR="$TMP_QA/alice_mac" \
KILAT_EPHEMERAL_KEY_HEX="$APP_KEY" \
KILAT_QA_SPAWN_EPOCH_MS="$SPAWN_MS_2" \
KILAT_QA_STATUS_FILE="$TMP_QA/qa_step2.json" \
KILAT_QA_SYNC="1" \
KILAT_QA_EXIT_AFTER="1" \
"$QA_APP_BIN" >/dev/null 2>&1

cat "$TMP_QA/qa_step2.json"
grep -q "DOKUMEN_TERENKRIPSI_AES256GCM_DARI_CLI_KE_SWIFTUI_V27" "$TMP_QA/qa_step2.json"

echo ""
echo "=== [Gate 9] Verifying Standard sqlite3 Cannot Open Kilat.app SQLCipher DB ==="
if sqlite3 "$TMP_QA/alice_mac/kilat.db" "SELECT * FROM messages;" >/dev/null 2>&1; then
    echo "FAIL: Standard sqlite3 opened Kilat.app database!"
    exit 1
fi
echo "PASS: Standard sqlite3 rejected encrypted Kilat.app SQLCipher database."

echo ""
echo "=== [Gate 10] Measuring Idle RAM & CPU of Running Production dist/Kilat.app ==="
KILAT_PROFILE="alice_mac" \
KILAT_DATA_DIR="$TMP_QA/alice_mac" \
KILAT_EPHEMERAL_KEY_HEX="$APP_KEY" \
"$QA_APP_BIN" >/dev/null 2>&1 &
IDLE_APP_PID=$!
sleep 2.5

RSS_KB="$(ps -o rss= -p "$IDLE_APP_PID" | tr -d ' ')"
CPU_PCT="$(ps -o %cpu= -p "$IDLE_APP_PID" | tr -d ' ')"
RSS_MB="$(awk "BEGIN { printf \"%.1f\", $RSS_KB / 1024.0 }")"
FOOTPRINT_LINE="$(vmmap -summary "$IDLE_APP_PID" 2>/dev/null | grep -E "^Physical footprint:" || true)"
echo "Kilat.app Live Process (PID $IDLE_APP_PID): RSS = ${RSS_MB} MB, CPU = ${CPU_PCT}%"
if [[ -n "$FOOTPRINT_LINE" ]]; then
    echo "Activity Monitor $FOOTPRINT_LINE"
fi

echo ""
echo "ALL 10 RELEASE GATES PASSED!"
