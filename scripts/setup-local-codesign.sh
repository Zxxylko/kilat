#!/usr/bin/env bash
set -euo pipefail

# Creates a free, local self-signed code-signing certificate named "Kilat Local Dev"
# in your login Keychain so macOS Keychain stops asking for your password after every rebuild.
# `scripts/build-macos-app.sh` automatically detects and uses this identity.

CERT_NAME="Kilat Local Dev"
if security find-identity -v -p codesigning 2>/dev/null | grep -q "$CERT_NAME"; then
    echo "Sertifikat '$CERT_NAME' sudah tersedia."
    exit 0
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

cat > "$TMP_DIR/openssl.cnf" <<EOF
[req]
distinguished_name = req_distinguished_name
x509_extensions = v3_codesign
prompt = no

[req_distinguished_name]
CN = $CERT_NAME

[v3_codesign]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:false
EOF

openssl req -x509 -newkey rsa:2048 -nodes \
    -keyout "$TMP_DIR/key.pem" \
    -out "$TMP_DIR/cert.pem" \
    -days 3650 \
    -config "$TMP_DIR/openssl.cnf"

if openssl pkcs12 -help 2>&1 | grep -q -- "-legacy"; then
    openssl pkcs12 -export -legacy \
        -out "$TMP_DIR/kilat.p12" \
        -inkey "$TMP_DIR/key.pem" \
        -in "$TMP_DIR/cert.pem" \
        -name "$CERT_NAME" \
        -passout pass:kilat-temp-pass
else
    openssl pkcs12 -export \
        -out "$TMP_DIR/kilat.p12" \
        -inkey "$TMP_DIR/key.pem" \
        -in "$TMP_DIR/cert.pem" \
        -name "$CERT_NAME" \
        -passout pass:kilat-temp-pass
fi

security import "$TMP_DIR/kilat.p12" \
    -k "$HOME/Library/Keychains/login.keychain-db" \
    -P "kilat-temp-pass" \
    -T /usr/bin/codesign

security add-trusted-cert -d -r trustRoot \
    -p codeSign \
    -k "$HOME/Library/Keychains/login.keychain-db" \
    "$TMP_DIR/cert.pem"

echo "Selesai! Sekarang jalankan: bash scripts/build-macos-app.sh"
echo "Setelah itu, rebuild Kilat.app tidak akan meminta password Mac lagi."
