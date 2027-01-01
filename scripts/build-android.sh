#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "==> Checking Android build prerequisites..."
for cmd in rustup cargo-ndk java; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "ERROR: '$cmd' belum terpasang."
        echo "Lihat panduan lengkap (termasuk opsi build GRATIS via GitHub Actions): docs/ANDROID_BUILD_AND_RELEASE.md"
        exit 1
    fi
done

if [ -z "${ANDROID_NDK_HOME:-}" ]; then
    echo "ERROR: ANDROID_NDK_HOME belum diset."
    echo "Contoh: export ANDROID_NDK_HOME=\$HOME/Library/Android/sdk/ndk/27.2.12479018"
    exit 1
fi

echo "==> [1/4] Installing Rust Android target (aarch64-linux-android)..."
rustup target add aarch64-linux-android

echo "==> [2/4] Compiling kilat-core (.so arm64-v8a)..."
mkdir -p "$ROOT_DIR/apps/android/app/src/main/jniLibs"
cargo ndk -t arm64-v8a -o "$ROOT_DIR/apps/android/app/src/main/jniLibs" \
    build --release -p kilat-core --no-default-features

echo "==> [3/4] Regenerating Kotlin UniFFI bindings..."
cargo run --release -p kilat-core --no-default-features --bin uniffi-bindgen -- \
    generate \
    --library "$ROOT_DIR/target/aarch64-linux-android/release/libkilat_core.so" \
    --language kotlin \
    --out-dir "$ROOT_DIR/apps/android/app/src/main/java"

echo "==> [4/4] Building Android APK..."
cd "$ROOT_DIR/apps/android"
if [ -x "./gradlew" ]; then
    ./gradlew assembleRelease
else
    gradle assembleRelease
fi

mkdir -p "$ROOT_DIR/dist"
APK_OUT="$ROOT_DIR/apps/android/app/build/outputs/apk/release/app-release-unsigned.apk"
if [ -f "$APK_OUT" ]; then
    cp "$APK_OUT" "$ROOT_DIR/dist/Kilat-android-arm64.apk"
    (cd "$ROOT_DIR/dist" && shasum -a 256 "Kilat-android-arm64.apk" >> SHA256SUMS.txt)
    echo "==> Selesai! APK siap dibagikan: dist/Kilat-android-arm64.apk"
    du -sh "$ROOT_DIR/dist/Kilat-android-arm64.apk"
fi
