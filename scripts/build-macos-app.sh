#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

# Align all C, Rust, and Swift object files on macOS 27.0 (Apple Silicon).
export MACOSX_DEPLOYMENT_TARGET="27.0"
if [ -d "/opt/homebrew/opt/openssl@3" ]; then
    export OPENSSL_DIR="/opt/homebrew/opt/openssl@3"
fi

echo "==> [1/5] Generating native Apple HIG AppIcon.icns..."
mkdir -p apps/macos/Resources
if [ ! -f apps/macos/Resources/AppIcon.icns ]; then
    swift scripts/generate-app-icon.swift apps/macos/Resources/AppIcon.iconset
    iconutil -c icns apps/macos/Resources/AppIcon.iconset -o apps/macos/Resources/AppIcon.icns
    rm -rf apps/macos/Resources/AppIcon.iconset
fi

echo "==> [2/5] Building Kilat Core (WhatsApp + SQLCipher + API/Webhook + VoIP, local cmake)..."
LOCAL_CMAKE="$ROOT_DIR/.tools/cmake-3.31.6-macos-universal/CMake.app/Contents/bin/cmake"
if [ -x "$LOCAL_CMAKE" ]; then
    export CMAKE="$LOCAL_CMAKE"
fi
FEATURES_ARG="--no-default-features"
if [ -x "$LOCAL_CMAKE" ] || command -v cmake >/dev/null 2>&1; then
    FEATURES_ARG="--no-default-features --features voip"
fi
cargo build --offline --release -p kilat-core $FEATURES_ARG

echo "==> [3/5] Generating UniFFI Swift bindings..."
mkdir -p apps/macos/Generated apps/macos/Sources/KilatCoreFFI/include apps/macos/Sources/KilatCore
cargo run --offline --release -p kilat-core $FEATURES_ARG --bin uniffi-bindgen -- \
    generate \
    --library target/release/libkilat_core.dylib \
    --language swift \
    --out-dir apps/macos/Generated

cp apps/macos/Generated/kilat_coreFFI.h apps/macos/Sources/KilatCoreFFI/include/kilat_coreFFI.h
cp apps/macos/Generated/kilat_coreFFI.modulemap apps/macos/Sources/KilatCoreFFI/include/module.modulemap
cp apps/macos/Generated/kilat_core.swift apps/macos/Sources/KilatCore/kilat_core.swift

echo "==> [4/5] Compiling Production SwiftUI macOS 27 App (Swift 6)..."
(cd apps/macos && swift build -c release)

echo "==> [5/5] Assembling & signing lightweight macOS 27 bundle dist/Kilat.app..."
APP_BUNDLE="$ROOT_DIR/dist/Kilat.app"
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$ROOT_DIR/apps/macos/.build/release/Kilat" "$APP_BUNDLE/Contents/MacOS/Kilat"
strip -x "$APP_BUNDLE/Contents/MacOS/Kilat" || true
chmod +x "$APP_BUNDLE/Contents/MacOS/Kilat"
cp "$ROOT_DIR/apps/macos/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp "$ROOT_DIR/apps/macos/Resources/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
printf "APPL????" > "$APP_BUNDLE/Contents/PkgInfo"

SIGN_ID="${KILAT_CODESIGN_IDENTITY:-}"
if [ -z "$SIGN_ID" ]; then
    if security find-identity -v -p codesigning 2>/dev/null | grep -q "Kilat Local Dev"; then
        SIGN_ID="Kilat Local Dev"
    else
        SIGN_ID="-"
    fi
fi
codesign --force --deep --sign "$SIGN_ID" "$APP_BUNDLE"

echo "==> Done! Lightweight macOS 27 bundle size (signed with '$SIGN_ID'):"
du -sh "$APP_BUNDLE"
