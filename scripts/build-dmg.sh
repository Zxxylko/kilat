#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

APP_BUNDLE="$ROOT_DIR/dist/Kilat.app"
DMG_PATH="$ROOT_DIR/dist/Kilat-macOS-arm64.dmg"
STAGE_DIR="$ROOT_DIR/dist/.dmg-stage"

if [ ! -d "$APP_BUNDLE" ]; then
    echo "==> dist/Kilat.app belum ada, menjalankan build-macos-app.sh..."
    bash "$ROOT_DIR/scripts/build-macos-app.sh"
fi

echo "==> Menyiapkan staging installer DMG..."
rm -rf "$STAGE_DIR" "$DMG_PATH"
mkdir -p "$STAGE_DIR"

cp -R "$APP_BUNDLE" "$STAGE_DIR/Kilat.app"
ln -s /Applications "$STAGE_DIR/Applications"

echo "==> Membuat $DMG_PATH (kompresi UDZO)..."
hdiutil create \
    -volname "Kilat" \
    -srcfolder "$STAGE_DIR" \
    -ov \
    -format UDZO \
    "$DMG_PATH"

rm -rf "$STAGE_DIR"

echo "==> Menghitung checksum SHA-256..."
(cd "$ROOT_DIR/dist" && shasum -a 256 "Kilat-macOS-arm64.dmg" > SHA256SUMS.txt)

echo "==> Selesai! Siap dibagikan (GitHub Releases / Google Drive / dll.):"
ls -lh "$DMG_PATH" "$ROOT_DIR/dist/SHA256SUMS.txt"
cat "$ROOT_DIR/dist/SHA256SUMS.txt"
