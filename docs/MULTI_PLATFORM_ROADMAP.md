# Peta Multi-Platform Kilat (100% Gratis / Rp 0 Core)

Seluruh platform berbagi **1 mesin Rust yang sama (`crates/kilat-core`)** — WhatsApp Multi-Device E2EE, SQLCipher AES-256, Cyber Shield, Safe Vault, Dossier, Api Streak, dan Link/Attachment X-Ray.

| Platform | UI Shell | Format Distribusi | Status Saat Ini |
| --- | --- | --- | --- |
| **macOS (Apple Silicon)** | **SwiftUI Native** (macOS 27) | `dist/Kilat-macOS-arm64.dmg` (**13 MB**) | **Siap pakai & siap download** (`42 MB` RAM idle) |
| **Android (`arm64-v8a`)** | **Kotlin + Jetpack Compose** (Material 3) | `.apk` via GitHub Actions | **Scaffold + binding Kotlin (`185 KB`) siap** ([build-android.yml](file:///Users/zaidan/Documents/Coding/whatrust/.github/workflows/build-android.yml)) |
| **Windows (`x86_64`)** | Rekomendasi: **Tauri 2** (WebView2) atau **WinUI 3 / C#** | `.exe` / `.msi` (~10–20 MB) | **Workflow CI `kilat_core.dll` siap** ([build-desktop.yml](file:///Users/zaidan/Documents/Coding/whatrust/.github/workflows/build-desktop.yml)) |
| **Linux (`x86_64`)** | Rekomendasi: **Tauri 2** (WebKitGTK) atau **GTK4** | `.AppImage` / `.deb` (~12–22 MB) | **Workflow CI `libkilat_core.so` siap** ([build-desktop.yml](file:///Users/zaidan/Documents/Coding/whatrust/.github/workflows/build-desktop.yml)) |
| **iOS (iPhone)** | **SwiftUI Native** (reuse model macOS) | Xcode / TestFlight | Rencana tahap berikutnya (butuh Xcode penuh) |

## Langkah Cepat Membangun Windows & Linux (Tanpa Install di MacBook)
1. Push repository ini ke **GitHub** (gratis).
2. Jalankan workflow **Build Kilat Desktop Core (macOS, Windows, Linux)** di tab **Actions**.
3. Artifact **`kilat-core-windows-x64` (`kilat_core.dll`)** dan **`kilat-core-linux-x64` (`libkilat_core.so`)** langsung tersedia untuk disambungkan ke UI Windows/Linux (tanpa Electron, tetap super ringan).
