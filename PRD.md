# PRD Final v2.0: Kilat — Lightweight E2EE Messenger (Rust Core + SwiftUI)

> [!IMPORTANT]
> **Status:** Locked untuk Development (Personal / Self-Hosted First)
> **Pendekatan:** Clean-room design — membangun ulang pengalaman messaging modern dengan standar keamanan tinggi **tanpa** menyalin kode, aset, merek, maupun API privat WhatsApp.

---

## 1. Ringkasan Eksekutif & Tujuan

**Kilat** adalah aplikasi messaging native macOS yang sangat ringan (**tanpa Electron/CEF**), memiliki antarmuka bersih ala aplikasi bawaan MacBook (Apple HIG), serta keamanan **End-to-End Encryption (E2EE)** modern berbasis **OpenMLS (RFC 9420)**.

### Keputusan Arsitektur Terkunci
| Keputusan | Pilihan Final | Alasan |
| --- | --- | --- |
| **UI Desktop** | **SwiftUI** (macOS native, `Swift 6.4`) | 100% rasa native MacBook (vibrancy, SF Symbols, Keychain, Touch ID), RAM paling hemat |
| **Core Engine** | **Rust** (`kilat-core`, `rustc 1.100.1`) | Cepat, *memory-safe*, reusable untuk iOS/CLI di masa depan |
| **FFI Bridge** | **UniFFI** | Binding Rust ↔ Swift type-safe otomatis tanpa C glue manual |
| **Protokol E2EE** | **`openmls` (MLS / RFC 9420)** | Satu protokol modern untuk 1-on-1 DM & grup (Forward Secrecy + Post-Compromise Security) |
| **Enkripsi Media** | `AES-256-GCM` per file (client-side) | Server hanya menyimpan ciphertext blob buta |
| **Storage Lokal** | **SQLCipher** (SQLite terenkripsi) + **FTS5** | Data aman *at rest*, pencarian offline instan |
| **Key Storage** | **macOS Keychain** | Master key SQLCipher & token sesi tidak pernah disimpan plaintext di disk |
| **Server Relay** | **`axum` + `tokio` + WebSocket + `rustls` + SQLite WAL** | Cukup 1 binary Rust ringan untuk self-host personal, tanpa Docker/daemon DB tambahan |
| **Scope Awal** | **Personal / Self-Hosted** | Fokus kualitas, kecepatan, dan keamanan dulu sebelum ekspansi publik |

---

## 2. Target Performa & Non-Functional Requirements (NFR)

| Metrik | Target v1 | Pembanding (Electron) | Cara Verifikasi |
| --- | --- | --- | --- |
| RAM saat idle | **30–60 MB** | 250–600+ MB | Activity Monitor / `ps` / Instruments |
| Ukuran installer/app | **15–30 MB** | 120–250+ MB | `du -sh Kilat.app` |
| Cold startup time | **< 500 ms** | 1.5–4 detik | Stopwatch / launch signpost |
| CPU saat idle | **< 0.5%** | 1–5% | Activity Monitor (60s idle) |
| Latensi kirim pesan (LAN/p95) | **< 100 ms** | Bervariasi | Integration benchmark `kilat-cli` |
| Ukuran binary `kilat-server` | **< 15 MB** | N/A | Release build `cargo build --release` |

### Non-Goals (Out of Scope v1)
- Tidak menjembatani atau memakai protokol privat WhatsApp (melanggar ToS & berisiko banned).
- Tidak ada Status/Stories, Channels publik, iklan, analitik/telemetri pihak ketiga, atau katalog bisnis.
- Tidak ada Voice/Video call WebRTC di v1 (masuk opsi v2 setelah fondasi E2EE matang).
- Tidak merancang algoritma kriptografi sendiri (*never roll your own crypto*).

---

## 3. Spesifikasi Fungsional & Acceptance Criteria

### 3.1 Autentikasi & Identitas Perangkat (`S01`, `F01`)
- Registrasi akun baru dengan `handle` unik, `display_name`, dan nama perangkat.
- Pembuatan pasangan kunci `Ed25519` & batch awal **OpenMLS KeyPackages** (minimal 10 paket) secara lokal.
- Master key SQLCipher (32 byte acak) dan bearer token disimpan eksklusif di **macOS Keychain**.
- **Acceptance Criteria:** Tidak ada private key atau plaintext token di filesystem biasa; server hanya menerima public key & `token_hash` (SHA-256).

### 3.2 Messaging 1-on-1 E2EE (`S02`, `S03`, `F02`)
- Pengiriman & penerimaan pesan teks real-time melalui WebSocket (`TLS 1.3`).
- Offline outbox: pesan yang dikirim saat offline masuk status `queued` di SQLCipher dan terkirim otomatis saat koneksi pulih.
- Indikator status pesan: `queued` → `sent` → `delivered` → `read` / `failed`.
- Deduplikasi idempoten berbasis `msg_id` (UUIDv4) agar pesan tidak ganda saat reconnect.
- **Acceptance Criteria:** Isi payload di database server (`envelopes.ciphertext`) dan log jaringan **100% opaque ciphertext**; pesan dihapus dari server setelah `ACK` diterima.

### 3.3 Enkripsi Media & File (`S03`, `S06`, `F03`)
- Drag-and-drop atau file picker untuk gambar, PDF, dan file umum (maks. 50 MB di v1).
- Enkripsi `AES-256-GCM` dengan kunci acak unik per file di sisi client sebelum upload.
- Metadata (`blob_id`, `file_key`, `nonce`, `sha256`, `file_name`, `mime_type`) dikirim di dalam pesan MLS terenkripsi.
- **Acceptance Criteria:** File yang tersimpan di server tidak dapat dibuka tanpa `file_key`; preview gambar didekode via ImageIO macOS (bukan WebKit).

### 3.4 Keamanan Kontak & Privasi Lokal (`S04`, `S07`, `F04`)
- **Safety Number / QR Verification:** 60-digit fingerprint lokal (SHA-256 dari kedua kunci identitas) untuk deteksi MITM.
- **Key Change Warning:** Banner peringatan jelas jika public key kontak berubah tak terduga.
- **Touch ID / Password App Lock:** Kunci aplikasi otomatis saat idle atau via shortcut `Cmd+Shift+L`.
- **Disappearing Messages:** Timer hapus otomatis per percakapan (mis. off, 1 jam, 24 jam, 7 hari).
- **Acceptance Criteria:** Database SQLCipher tidak dapat dibuka dengan `sqlite3` biasa tanpa master key dari Keychain.

### 3.5 Pencarian & Navigasi Cepat (`S02`, `S08`)
- Pencarian pesan offline super cepat menggunakan **SQLite FTS5** di dalam file SQLCipher.
- **Command Palette (`Cmd+K`):** loncat ke kontak, buat chat baru, cari pesan, toggle tema, atau kunci aplikasi.
- **Acceptance Criteria:** Pencarian 10.000 pesan lokal mengembalikan hasil dalam `< 100 ms` tanpa menyentuh server.

### 3.6 Grup E2EE (`S05`, Fase M3)
- Membuat grup terenkripsi dengan **OpenMLS**; penambahan/penghapusan anggota memicu rotasi kunci (*commit/epoch advance*).
- Server mengurutkan envelope `commit` per `group_id_hash` secara monotonik untuk mencegah *epoch race*.

---

## 4. Desain UI/UX Clean ala macOS (Apple HIG)

- **Struktur Split View 2–3 Kolom:**
  1. **Sidebar Kiri (Translucency/Vibrancy):** Search bar, filter pill (`All`, `Unread`, `Groups`), list chat bersih (avatar inisial/foto, nama, preview 1 baris, waktu, badge unread).
  2. **Area Chat Tengah:** Header minimalis (nama, badge kunci E2EE terverifikasi, tombol cari & inspector), bubble bersih dengan `SF Pro`, separator tanggal sticky, composer minimalis dengan drag-and-drop.
  3. **Inspector Kanan (opsional/toggle):** Profil kontak, status verifikasi Safety Number, daftar shared media/file.
- **Keyboard-First Shortcuts:**
  - `Cmd + K`: Command Palette / Quick Switcher
  - `Cmd + F`: Cari di percakapan aktif
  - `Cmd + N`: Chat baru
  - `Cmd + Shift + L`: Kunci aplikasi cepat
  - `Cmd + I`: Buka/tutup panel info kontak & E2EE
- **Kualitas Native:** Sinkronisasi otomatis Light/Dark Mode, dukungan ProMotion 60–120 fps (virtualized list), notifikasi macOS native dengan opsi sembunyikan preview teks.

---

## 5. Model Ancaman & Keamanan (Threat Model Ringkas)

| Ancaman | Mitigasi di Kilat |
| --- | --- |
| **Server diretas / database bocor** | Zero-knowledge relay: hanya ada ciphertext MLS, blob AES-256-GCM, dan `token_hash`; pesan dihapus setelah `ACK`. |
| **Penyadap jaringan (ISP / Wi-Fi publik)** | Wajib TLS 1.3 (`rustls`) + lapisan E2EE OpenMLS ganda (defense-in-depth). |
| **Man-in-the-Middle (MITM) saat key exchange** | Safety Number 60 digit / QR verification + peringatan perubahan kunci identitas. |
| **Kunci bocor di masa depan** | Forward Secrecy & Post-Compromise Security bawaan OpenMLS. |
| **Laptop hilang / diakses orang lain** | SQLCipher AES-256 + macOS Keychain + opsi Touch ID App Lock + notifikasi tanpa preview. |
| **Sisa kunci sensitif di RAM** | Crate `zeroize` untuk membersihkan material kunci segera setelah dipakai. |
| **Malicious attachment** | Sanitasi MIME/ekstensi, decode gambar sandboxed (ImageIO), tidak pernah auto-eksekusi file. |
| **Duplicate / replay / epoch race** | Dedup `msg_id`, autentikasi frame WebSocket, dan pengurutan monotonik commit di server. |

---

## 6. Arsitektur Teknis & Struktur Repo

Detail lengkap skema SQL dan kontrak REST/WebSocket ada di:
- [architecture.md](./replica/architecture.md)
- [schema.sql](./replica/schema.sql)
- [features.csv](./replica/features.csv)

```text
kilat/
├── Cargo.toml               # Rust workspace
├── crates/
│   ├── kilat-proto/         # Shared DTOs & WebSocket frame enums
│   ├── kilat-core/          # OpenMLS + SQLCipher + FTS5 + WS client + UniFFI
│   ├── kilat-server/        # axum zero-knowledge relay + SQLite WAL + blob store
│   └── kilat-cli/           # Terminal test client untuk validasi E2EE
├── apps/macos/              # SwiftUI native macOS shell (via XCFramework)
├── replica/                 # architecture.md, schema.sql, features.csv
└── .agents/skills/          # Custom project skills untuk development Kilat
```

---

## 7. Saran, Kekurangan (Risiko), & Tambahan

### Kekurangan & Risiko Realistis
- **Efek Jaringan:** Nilai utama WhatsApp adalah jumlah penggunanya. Untuk v1 personal/tim kecil, hal ini bukan masalah.
- **Belum Diaudit Pihak Ketiga:** Walau memakai crate teruji (`openmls`, `aes-gcm`, `rustls`), klaim keamanan formal tingkat produksi tetap butuh audit independen jika nanti dibuka untuk publik.
- **Kehilangan Riwayat jika Key Hilang:** Konsekuensi E2EE tanpa salinan server adalah jika DB lokal & Keychain dihapus tanpa backup, chat tidak bisa dipulihkan.
- **Notifikasi Background di Mobile (Nanti):** Saat nanti masuk iOS/Android, tetap butuh APNs/FCM dengan payload kosong/terenkripsi.

### Tambahan Bernilai Tinggi (Roadmap)
- **M0 (1–2 minggu):** Workspace Rust + `kilat-server` + `kilat-core` + `kilat-cli` (bukti E2EE end-to-end di 2 terminal).
- **M1 (3–5 minggu):** Binding UniFFI + SwiftUI Split View clean (S01–S03), Dark/Light Mode, status delivery, offline outbox.
- **M2 (3–4 minggu):** Media E2EE, Safety Number/QR, Touch ID App Lock, `Cmd+K` Command Palette, FTS5 search, disappearing messages, benchmark RAM/CPU.
- **M3 (4–6 minggu):** Grup E2EE (MLS), backup terenkripsi (Argon2id + AES-256-GCM), panduan deploy self-host (Caddy/Cloudflared TLS) ke VPS pribadi.

---

## 8. Definisi Selesai (Release Gate v1 Personal)
- [ ] `kilat-cli` & `Kilat.app` saling bertukar pesan teks & file terenkripsi dengan sukses.
- [ ] `sqlite3` biasa gagal membuka file DB client (terbukti SQLCipher aktif).
- [ ] Inspeksi DB server membuktikan **0 plaintext** isi pesan.
- [ ] RAM idle `Kilat.app` ≤ 60 MB dan cold start ≤ 500 ms pada MacBook Apple Silicon.
- [ ] Semua unit/integration test Rust lolos + sweep SonarQube bersih dari secret/bug kritis.
