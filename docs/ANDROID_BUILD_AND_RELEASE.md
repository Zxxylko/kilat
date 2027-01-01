# Panduan Distribusi Kilat (macOS `.dmg` & Android `.apk`)

## 1. Bagikan `Kilat.app` untuk macOS (Rp 0)
Jalankan:
```bash
bash scripts/build-dmg.sh
```
Hasilnya ada di:
- `dist/Kilat-macOS-arm64.dmg` — installer drag-to-Applications
- `dist/SHA256SUMS.txt` — checksum verifikasi

Upload kedua file tersebut ke **GitHub Releases** agar siapa saja bisa mengunduh gratis.
> **Catatan Gatekeeper macOS:** Tanpa sertifikat berbayar Apple Developer (US\$99/tahun), pengguna baru cukup membuka *System Settings → Privacy & Security → Open Anyway* (atau menjalankan `xattr -cr /Applications/Kilat.app`) satu kali setelah memindahkan `Kilat.app` ke `Applications`.

---

## 2. Build `Kilat` untuk Android (`.apk`, Rp 0)
Project Android sudah disiapkan di `apps/android/` lengkap dengan **binding Kotlin UniFFI asli** (`apps/android/app/src/main/java/uniffi/kilat_core/kilat_core.kt`, `185 KB`) yang langsung memakai ulang seluruh logika Rust `kilat-core`.

### Opsi A — **Paling Mudah & Gratis (Cloud Build GitHub Actions, Tanpa Install SDK di MacBook!)**
1. Push repository ini ke **GitHub** (repo publik atau privat gratis).
2. Buka tab **Actions → Build Kilat Android APK (Free Cloud) → Run workflow**.
3. Tunggu beberapa menit, lalu download **`Kilat-android-arm64-apk`** langsung ke HP Android!
*(Workflow sudah siap di `.github/workflows/build-android.yml`.)*

### Opsi B — Build Lokal di MacBook
Membutuhkan toolchain yang saat ini belum terpasang di mesin ini:
- `rustup` + target `aarch64-linux-android`
- `cargo-ndk` (`cargo install cargo-ndk`)
- JDK 17 + Android SDK/NDK r27 (`ANDROID_NDK_HOME`)
- Gradle

Setelah terpasang, jalankan:
```bash
bash scripts/build-android.sh
```
