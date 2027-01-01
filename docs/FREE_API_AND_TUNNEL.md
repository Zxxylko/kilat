# Panduan API Lokal, Webhook & Server Gratis Tercepat untuk Kilat

Kilat sudah dilengkapi **Local REST + WebSocket API** (`http://127.0.0.1:<port>`) dan **Webhook Keluar bertanda tangan HMAC-SHA256** — **100% gratis (Rp 0)** tanpa VPS berbayar dan tanpa domain berbayar.

---

## Rekomendasi Server / Tunnel Gratis & Tercepat (Terurut dari Paling Cocok)

| Pilihan | Biaya | Kecepatan / Latensi (ID) | Kapan Dipakai |
| --- | --- | --- | --- |
| **1. Cloudflare Tunnel (`cloudflared`)** *(Paling direkomendasikan untuk publik)* | **Rp 0** | Sangat cepat (edge server Jakarta/SG, HTTPS/TLS 1.3 otomatis) | Saat n8n / Cloudflare Workers / server luar perlu memanggil API Kilat di Mac Anda |
| **2. Tailscale (WireGuard Mesh)** *(Paling aman untuk privat)* | **Rp 0** (hingga 100 perangkat) | Sangat cepat (*peer-to-peer* langsung, terenkripsi E2E) | Saat hanya HP/laptop/server Anda sendiri yang memanggil API Kilat |
| **3. Webhook Keluar + Cloudflare Workers** *(Gratis 100k req/hari)* | **Rp 0** | Instan (< 30 ms ke edge) | Saat Kilat cukup **mendorong** pesan masuk ke bot/AI/automation tanpa membuka port |
| **4. Oracle Cloud Always Free (ARM)** | **Rp 0 selamanya** | Cepat (region Singapore `ap-singapore-1`) | Jika nanti butuh bot/relay berjalan 24/7 meski MacBook Anda mati |

---

## Cara Pakai Cepat (Gratis 0 Rupiah)

### A. Aktifkan API di Kilat
1. Buka **Kilat** → menu **Percakapan → Pengaturan Fitur, API & Webhook...** (atau `⌘,`).
2. Aktifkan **Local API Server** (default port `8787`, bind khusus `127.0.0.1`).
3. Klik **Salin Bearer Token** (disimpan aman di **macOS Keychain**).

### B. Contoh Panggil API Lokal
```bash
# Cek status WhatsApp
curl -H "Authorization: Bearer <TOKEN>" http://127.0.0.1:8787/v1/status

# Daftar chat (chat yang dikunci Touch ID otomatis disembunyikan)
curl -H "Authorization: Bearer <TOKEN>" http://127.0.0.1:8787/v1/chats

# Kirim pesan teks
curl -X POST http://127.0.0.1:8787/v1/messages/send \
  -H "Authorization: Bearer <TOKEN>" \
  -H "Content-Type: application/json" \
  -d '{"to":"6281234567890","text":"Halo dari Kilat API!"}'

# Pencarian offline FTS5 super cepat
curl -H "Authorization: Bearer <TOKEN>" "http://127.0.0.1:8787/v1/search?q=meeting&limit=10"
```

### C. Akses dari Server Luar dengan Cloudflare Tunnel (Gratis, 1 Perintah)
```bash
brew install cloudflared
cloudflared tunnel --url http://127.0.0.1:8787
```
Cloudflare langsung memberi URL publik `https://xxxx.trycloudflare.com` (sudah HTTPS/TLS 1.3!). Tetap wajib kirim header `Authorization: Bearer <TOKEN>` dari Mac Anda.

### D. Verifikasi Webhook Keluar (`X-Kilat-Signature`)
Setiap `POST` webhook dari Kilat ke URL server Anda disertai header:
```text
X-Kilat-Signature: sha256=<HMAC-SHA256 hex dari raw body memakai webhook_secret>
```
Contoh verifikasi di Node.js / Cloudflare Workers:
```js
const sig = request.headers.get("X-Kilat-Signature"); // "sha256=..."
```
