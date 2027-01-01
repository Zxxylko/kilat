import AppKit
import CoreGraphics
import Foundation
import LocalAuthentication

/// Manages fail-closed Touch ID / macOS Password App Lock (`S07`, shortcut `Cmd+Shift+L`,
/// optional screen-sleep lock, and true user-inactivity auto-lock).
@MainActor
final class AppLockManager: ObservableObject {
    @Published private(set) var isLocked: Bool = false
    @Published var autoLockEnabled: Bool = false
    @Published var autoLockOnSleep: Bool = false
    @Published var autoLockIdleSeconds: TimeInterval = 900 // 15 minutes when enabled
    @Published var authError: String?

    /// Set by `RootContainerView` so auto-lock never triggers on the QR pairing / onboarding screen.
    var canAutoLockSession: Bool = false

    /// Invoked immediately whenever the app transitions to locked (`B-03`) so active sheets
    /// and in-memory decrypted caches are scrubbed right away.
    var onDidLock: (() -> Void)?
    private var idleWatchTask: Task<Void, Never>?
    private var lastUnlockOrActivityDate: Date = Date()

    /// CoreGraphics `kCGAnyInputEventType` (`~0`), NOT `.null` (`0`)!
    /// `.null` never fires for mouse/keyboard events and returns seconds-since-boot, causing a 15s re-lock loop.
    private static let anyInputEventType = CGEventType(rawValue: ~0)!

    init() {
        NotificationCenter.default.addObserver(
            forName: NSWorkspace.screensDidSleepNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                guard let self,
                      self.autoLockEnabled,
                      self.autoLockOnSleep,
                      self.canAutoLockSession else { return }
                self.lockNow()
            }
        }
        startIdleMonitor()
    }

    private func startIdleMonitor() {
        idleWatchTask?.cancel()
        idleWatchTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(30))
                guard let self,
                      !self.isLocked,
                      self.autoLockEnabled,
                      self.canAutoLockSession,
                      self.autoLockIdleSeconds > 0 else { continue }

                let osIdle = CGEventSource.secondsSinceLastEventType(
                    .combinedSessionState,
                    eventType: Self.anyInputEventType
                )
                let sinceUnlock = Date().timeIntervalSince(self.lastUnlockOrActivityDate)
                let effectiveIdle = min(osIdle, sinceUnlock)

                if effectiveIdle >= self.autoLockIdleSeconds {
                    self.lockNow()
                }
            }
        }
    }

    func lockNow() {
        authError = nil
        isLocked = true
        onDidLock?()
    }

    /// Fail-closed unlock (`K-01`): NEVER unlocks if OS biometric/password evaluation is unavailable or fails.
    func unlockWithBiometricsOrPassword() async {
        authError = nil
        let context = LAContext()
        var policyError: NSError?
        let reason = "Buka kunci pesan terenkripsi End-to-End di Kilat"

        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &policyError) else {
            isLocked = true
            authError = "Touch ID atau kata sandi login macOS tidak tersedia di perangkat ini."
            return
        }

        do {
            let ok = try await context.evaluatePolicy(
                .deviceOwnerAuthentication,
                localizedReason: reason
            )
            if ok {
                lastUnlockOrActivityDate = Date()
                isLocked = false
            } else {
                isLocked = true
                authError = "Autentikasi gagal."
            }
        } catch {
            isLocked = true
            authError = "Autentikasi dibatalkan atau gagal."
        }
    }
}
