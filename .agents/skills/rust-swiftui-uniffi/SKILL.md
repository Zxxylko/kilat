---
name: rust-swiftui-uniffi
description: >-
  Workflow for connecting Kilat's Rust core (`kilat-core`) to the native macOS
  SwiftUI app via UniFFI, building the Apple Silicon XCFramework, and enforcing
  safe threading between Rust Tokio runtime and SwiftUI `@MainActor`. Use when
  modifying `kilat-core` public FFI interfaces, generating Swift bindings, or
  wiring SwiftUI view models to Rust.
---

# rust-swiftui-uniffi

Keeps the Rust ↔ Swift boundary clean, type-safe, and free of UI freezes.

## Rules

1. **Coarse-grained FFI.** Expose domain actions (`sendMessage`, `listConversations`,
   `searchMessages`, `verifySafetyNumber`) — never low-level DB handles or raw
   MLS structs across FFI.
2. **Never block `@MainActor`.** Run SQLCipher I/O, OpenMLS crypto, and network
   calls on background Rust/Tokio threads. Push updates to SwiftUI via UniFFI
   callback traits dispatched back onto `Task { @MainActor in ... }`.
3. **Immutable value types.** Return flat, `Sendable`-friendly records/enums
   from Rust so Swift 6 strict concurrency checks pass cleanly.
4. **Error modeling.** Define explicit Rust error enums (`#[derive(uniffi::Error, thiserror::Error)]`)
   with user-safe messages; never leak internal keys or stack traces across FFI.
5. **Single source of truth.** Never duplicate encryption, sync, or SQLite
   logic in Swift. SwiftUI handles rendering, Keychain bridge, Touch ID, menu
   bar, notifications, and keyboard shortcuts only.

## Standard Build Steps

1. Update `kilat-core` FFI structs/methods and run `cargo test -p kilat-core`.
2. Build staticlib for `aarch64-apple-darwin` in release or debug mode.
3. Generate Swift bindings using `uniffi-bindgen generate --language swift`.
4. Package headers + `libkilat_core.a` into `KilatCore.xcframework` (or link
   via Swift Package Manager binary target).
5. Build SwiftUI app (`swift build` / `xcodebuild`) and verify zero Swift 6
   concurrency warnings.
