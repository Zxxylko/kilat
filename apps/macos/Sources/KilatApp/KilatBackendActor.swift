import AppKit
import AVFoundation
import CoreImage
import Foundation
import ImageIO
import KilatCore

// UniFFI-generated value records are pure immutable structs; KilatClient is Send + Sync in Rust.
extension KilatClient: @unchecked Sendable {}
extension WaChat: @unchecked Sendable {}
extension WaFeatureSettings: @unchecked Sendable {}
extension WaMemoryCard: @unchecked Sendable {}
extension WaMessage: @unchecked Sendable {}
extension WaPromiseItem: @unchecked Sendable {}
extension WaReaction: @unchecked Sendable {}
extension WaScheduledMessage: @unchecked Sendable {}
extension WaSearchHit: @unchecked Sendable {}
extension WaSessionSnapshot: @unchecked Sendable {}
extension WaStreakInfo: @unchecked Sendable {}
extension CallerTrustReport: @unchecked Sendable {}
extension MessageRiskReport: @unchecked Sendable {}
extension InnerCircleEntry: @unchecked Sendable {}
extension WatchlistEntry: @unchecked Sendable {}
extension NameHistoryEntry: @unchecked Sendable {}
extension SenderDossier: @unchecked Sendable {}
extension MessageRevision: @unchecked Sendable {}
extension VaultItem: @unchecked Sendable {}
extension LinkXRayReport: @unchecked Sendable {}
extension AttachmentXRayReport: @unchecked Sendable {}
extension GDriveBackupStatus: @unchecked Sendable {}
extension MediaCacheStats: @unchecked Sendable {}

extension KilatError {
    var userFacingMessage: String {
        switch self {
        case .InsecureTransport(let detail):
            return "Koneksi tidak aman ditolak: \(detail)"
        case .StorageError(let detail):
            return "Kesalahan database SQLCipher lokal: \(detail)"
        case .KeychainError(let detail):
            return "Kesalahan macOS Keychain: \(detail)"
        case .CryptoError(let detail):
            return "Verifikasi kriptografi gagal: \(detail)"
        case .NetworkError(let detail):
            return "Koneksi WhatsApp bermasalah: \(detail)"
        case .AccountNotInitialized:
            return "Sesi WhatsApp belum tertaut."
        case .ContactNotFound(let handle):
            return "Kontak \(handle) tidak ditemukan."
        case .KeyChangedWarning(let handle):
            return "Kunci identitas \(handle) berubah."
        case .ValidationError(let detail):
            return detail
        }
    }
}

/// Dual-queue background FFI bridge:
/// - `actionQueue` (`.userInitiated`) executes interactive UI commands immediately.
/// - `realtimeQueue` (`.utility`) parks `waitForWhatsappUpdate` on a separate thread so it never blocks UI clicks.
final class KilatBackendActor: Sendable {
    private let client: KilatClient
    private let actionQueue = DispatchQueue(label: "app.kilat.backend.actions", qos: .userInitiated)
    private let realtimeQueue = DispatchQueue(label: "app.kilat.backend.realtime", qos: .utility)
    private let mediaQueue = DispatchQueue(label: "app.kilat.backend.media", qos: .userInitiated, attributes: .concurrent)
    private let mediaLimit = DispatchSemaphore(value: 6)

    init(profile: String, dataDir: String) throws {
        self.client = try KilatClient.openWithKeychain(profile: profile, dataDir: dataDir)
    }

    private func runAction<T: Sendable>(_ work: @Sendable @escaping (KilatClient) throws -> T) async throws -> T {
        let c = self.client
        return try await withCheckedThrowingContinuation { continuation in
            actionQueue.async {
                do {
                    continuation.resume(returning: try work(c))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    private func runRealtime<T: Sendable>(_ work: @Sendable @escaping (KilatClient) throws -> T) async throws -> T {
        let c = self.client
        return try await withCheckedThrowingContinuation { continuation in
            realtimeQueue.async {
                do {
                    continuation.resume(returning: try work(c))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    func startWhatsapp(forceRestart: Bool = false) async throws -> WaSessionSnapshot {
        try await runAction { try $0.startWhatsapp(forceRestart: forceRestart) }
    }

    func startWhatsappPairCode(phoneNumber: String) async throws -> WaSessionSnapshot {
        try await runAction { try $0.startWhatsappPairCode(phoneNumber: phoneNumber) }
    }

    func waitForWhatsappUpdate(sinceRevision: UInt64, timeoutMs: UInt64 = 25_000) async -> WaSessionSnapshot {
        (try? await runRealtime {
            $0.waitForWhatsappUpdate(sinceRevision: sinceRevision, timeoutMs: timeoutMs)
        }) ?? WaSessionSnapshot(
            phase: "idle",
            qrCode: nil,
            qrExpiresAtMs: 0,
            pairCode: nil,
            pairCodeExpiresAtMs: 0,
            accountJid: nil,
            pushName: nil,
            syncProgress: 0,
            syncedChats: 0,
            errorMessage: nil,
            typingEntries: [],
            lastChangeKind: "session",
            lastChangedChat: nil,
            incomingCallId: nil,
            incomingCallFrom: nil,
            incomingCallJid: nil,
            incomingCallIsVideo: false,
            revision: sinceRevision
        )
    }

    func listWhatsappChats() async throws -> [WaChat] {
        try await runAction { try $0.listWhatsappChats() }
    }

    func listWhatsappMessages(chatJid: String, limit: UInt32 = 80, beforeTs: Int64? = nil) async throws -> [WaMessage] {
        try await runAction { try $0.listWhatsappMessages(chatJid: chatJid, limit: limit, beforeTs: beforeTs) }
    }

    func searchWhatsappMessages(query: String, limit: UInt32 = 35) async throws -> [WaSearchHit] {
        try await runAction { try $0.searchWhatsappMessages(query: query, limit: limit) }
    }

    func openWhatsappChat(phoneOrJid: String) async throws -> WaChat {
        try await runAction { try $0.openWhatsappChat(phoneOrJid: phoneOrJid) }
    }

    func sendWhatsappText(chatOrPhone: String, bodyText: String) async throws -> WaMessage {
        try await runAction { try $0.sendWhatsappText(chatOrPhone: chatOrPhone, bodyText: bodyText) }
    }

    func sendWhatsappReply(
        chatOrPhone: String,
        bodyText: String,
        quotedId: String,
        quotedSenderJid: String,
        quotedText: String
    ) async throws -> WaMessage {
        try await runAction {
            try $0.sendWhatsappReply(
                chatOrPhone: chatOrPhone,
                bodyText: bodyText,
                quotedId: quotedId,
                quotedSenderJid: quotedSenderJid,
                quotedText: quotedText
            )
        }
    }

    func sendWhatsappReaction(
        chatJid: String,
        messageId: String,
        senderJid: String,
        targetFromMe: Bool,
        emoji: String
    ) async throws {
        try await runAction {
            try $0.sendWhatsappReaction(
                chatJid: chatJid,
                messageId: messageId,
                senderJid: senderJid,
                targetFromMe: targetFromMe,
                emoji: emoji
            )
        }
    }

    func editWhatsappMessage(chatJid: String, messageId: String, newText: String) async throws {
        try await runAction {
            try $0.editWhatsappMessage(chatJid: chatJid, messageId: messageId, newText: newText)
        }
    }

    func revokeWhatsappMessage(chatJid: String, messageId: String) async throws {
        try await runAction {
            try $0.revokeWhatsappMessage(chatJid: chatJid, messageId: messageId)
        }
    }

    func setWhatsappChatPinned(chatJid: String, pinned: Bool) async throws {
        try await runAction { try $0.setWhatsappChatPinned(chatJid: chatJid, pinned: pinned) }
    }

    func setWhatsappChatArchived(chatJid: String, archived: Bool) async throws {
        try await runAction { try $0.setWhatsappChatArchived(chatJid: chatJid, archived: archived) }
    }

    func setWhatsappChatMuted(chatJid: String, muted: Bool) async throws {
        try await runAction { try $0.setWhatsappChatMuted(chatJid: chatJid, muted: muted) }
    }

    func setWhatsappChatUnread(chatJid: String, unread: Bool) async throws {
        try await runAction { try $0.setWhatsappChatUnread(chatJid: chatJid, unread: unread) }
    }

    func fetchWhatsappProfilePictureUrl(chatJid: String) async -> String? {
        (try? await runAction { try $0.fetchWhatsappProfilePictureUrl(chatJid: chatJid) }) ?? nil
    }

    func sendWhatsappMedia(
        chatOrPhone: String,
        fileName: String,
        mimeType: String,
        bytes: Data,
        caption: String
    ) async throws -> WaMessage {
        try await runAction {
            try $0.sendWhatsappMedia(
                chatOrPhone: chatOrPhone,
                fileName: fileName,
                mimeType: mimeType,
                bytes: bytes,
                caption: caption
            )
        }
    }

    func downloadWhatsappMedia(chatJid: String, messageId: String) async throws -> Data {
        let c = self.client
        let sem = self.mediaLimit
        return try await withCheckedThrowingContinuation { continuation in
            mediaQueue.async {
                sem.wait()
                defer { sem.signal() }
                do {
                    continuation.resume(returning: try c.downloadWhatsappMedia(chatJid: chatJid, messageId: messageId))
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    func markWhatsappChatRead(chatJid: String) async throws -> UInt32 {
        try await runAction { try $0.markWhatsappChatRead(chatJid: chatJid) }
    }

    func checkpointStorageSync() {
        client.checkpointWhatsappStorage()
    }

    func logoutWhatsapp() async throws {
        try await runAction { try $0.logoutWhatsapp() }
    }

    func getWhatsappSettings() async -> WaFeatureSettings {
        (try? await runAction { $0.getWhatsappSettings() })
            ?? WaFeatureSettings(
                ghostMode: false,
                antiDeleteEnabled: true,
                apiEnabled: false,
                apiPort: 8787,
                webhookUrl: "",
                webhookSecret: ""
            )
    }

    func saveWhatsappSettings(_ settings: WaFeatureSettings) async throws -> WaFeatureSettings {
        try await runAction { try $0.saveWhatsappSettings(settings: settings) }
    }

    func getApiBearerToken() async throws -> String {
        try await runAction { try $0.getApiBearerToken() }
    }

    func rotateApiBearerToken() async throws -> String {
        try await runAction { try $0.rotateApiBearerToken() }
    }

    func testWhatsappWebhook() async throws {
        try await runAction { try $0.testWhatsappWebhook() }
    }

    func setWhatsappChatLocked(chatJid: String, locked: Bool) async throws {
        try await runAction { try $0.setWhatsappChatLocked(chatJid: chatJid, locked: locked) }
    }

    func scheduleWhatsappMessage(chatOrPhone: String, bodyText: String, sendAtMs: Int64) async throws -> WaScheduledMessage {
        try await runAction {
            try $0.scheduleWhatsappMessage(chatOrPhone: chatOrPhone, bodyText: bodyText, sendAtMs: sendAtMs)
        }
    }

    func listScheduledWhatsappMessages() async throws -> [WaScheduledMessage] {
        try await runAction { try $0.listScheduledWhatsappMessages() }
    }

    func cancelScheduledWhatsappMessage(id: String) async throws {
        try await runAction { try $0.cancelScheduledWhatsappMessage(id: id) }
    }

    // MARK: - Two-Way Voice & Video Call Bridge

    func startWhatsappCall(chatOrPhone: String, isVideo: Bool) async throws -> String {
        try await runAction { try $0.startWhatsappCall(chatOrPhone: chatOrPhone, isVideo: isVideo) }
    }

    func acceptWhatsappCall(isVideo: Bool) async throws -> String {
        try await runAction { try $0.acceptWhatsappCall(isVideo: isVideo) }
    }

    func rejectWhatsappCall() async {
        _ = try? await runAction { try $0.rejectWhatsappCall() }
    }

    func hangupWhatsappCall() async {
        _ = try? await runAction { $0.hangupWhatsappCall() }
    }

    func setWhatsappCallMuted(_ muted: Bool) async throws {
        try await runAction { try $0.setWhatsappCallMuted(muted: muted) }
    }

    func setWhatsappCallVideoEnabled(_ enabled: Bool) async throws {
        try await runAction { try $0.setWhatsappCallVideoEnabled(enabled: enabled) }
    }

    func pushCallAudioPcm(_ samples: [Int16]) {
        client.pushCallAudioPcm(samples: samples)
    }

    func popCallAudioPcm(timeoutMs: UInt64 = 60) -> [Int16] {
        client.popCallAudioPcm(timeoutMs: timeoutMs)
    }

    func pushCallVideoH264(_ annexB: Data) {
        client.pushCallVideoH264(annexB: annexB)
    }

    func popCallVideoH264(timeoutMs: UInt64 = 80) -> Data {
        client.popCallVideoH264(timeoutMs: timeoutMs)
    }

    func getWhatsappCallPhase() -> String {
        client.getWhatsappCallPhase()
    }

    func getWhatsappCallLastError() -> String? {
        client.getWhatsappCallLastError()
    }

    // MARK: - Api Streak (2-Way), Save Contact (Sync to Phone), Memory Cards, Radar & Kilas Balik

    func listWhatsappStreaks(tzOffsetSecs: Int64) async -> [WaStreakInfo] {
        (try? await runAction { try $0.listWhatsappStreaks(tzOffsetSecs: tzOffsetSecs) }) ?? []
    }

    func getWhatsappStreak(chatJid: String, tzOffsetSecs: Int64) async -> WaStreakInfo? {
        try? await runAction { try $0.getWhatsappStreak(chatJid: chatJid, tzOffsetSecs: tzOffsetSecs) }
    }

    func saveWhatsappContact(chatOrPhone: String, fullName: String) async throws -> Bool {
        try await runAction { try $0.saveWhatsappContact(chatOrPhone: chatOrPhone, fullName: fullName) }
    }

    func getWhatsappMemoryCard(chatJid: String) async -> WaMemoryCard {
        (try? await runAction { $0.getWhatsappMemoryCard(chatJid: chatJid) })
            ?? WaMemoryCard(chatJid: chatJid, fullName: "", privateNote: "", pinNote: false)
    }

    func saveWhatsappMemoryNote(chatJid: String, note: String, pinNote: Bool) async throws {
        try await runAction {
            try $0.saveWhatsappMemoryNote(chatJid: chatJid, note: note, pinNote: pinNote)
        }
    }

    func listWhatsappPromises() async -> [WaPromiseItem] {
        (try? await runAction { try $0.listWhatsappPromises() }) ?? []
    }

    func addWhatsappPromise(chatJid: String, messageId: String?, summary: String, dueHint: String) async throws -> WaPromiseItem? {
        try await runAction {
            try $0.addWhatsappPromise(chatJid: chatJid, messageId: messageId, summary: summary, dueHint: dueHint)
        }
    }

    func toggleWhatsappPromise(id: String, done: Bool) async throws {
        try await runAction { try $0.toggleWhatsappPromise(id: id, done: done) }
    }

    func deleteWhatsappPromise(id: String) async throws {
        try await runAction { try $0.deleteWhatsappPromise(id: id) }
    }

    func getWhatsappOnThisDay(chatJid: String) async -> [WaMessage] {
        (try? await runAction { try $0.getWhatsappOnThisDay(chatJid: chatJid) }) ?? []
    }

    func evaluateCallerTrust(chatJid: String) async -> CallerTrustReport {
        (try? await runAction { $0.evaluateCallerTrust(chatJid: chatJid) })
            ?? CallerTrustReport(
                chatJid: chatJid,
                score: 30,
                level: "caution",
                isInnerCircle: false,
                isWatchlisted: false,
                hasSafeWord: false,
                safeWordHint: "",
                backupJid: "",
                watchlistNote: "",
                mutualGroupNames: [],
                reasons: [],
                verificationPrompt: "Verifikasi identitas sebelum percaya."
            )
    }

    func analyzeMessageRisk(body: String, fileName: String?) async -> MessageRiskReport {
        (try? await runAction { $0.analyzeMessageRisk(body: body, fileName: fileName) })
            ?? MessageRiskReport(level: "none", score: 0, label: "", triggers: [])
    }

    func setInnerCircle(chatJid: String, safeWordHint: String, backupJid: String) async throws {
        try await runAction {
            try $0.setInnerCircle(chatJid: chatJid, safeWordHint: safeWordHint, backupJid: backupJid)
        }
    }

    func removeInnerCircle(chatJid: String) async throws {
        try await runAction { try $0.removeInnerCircle(chatJid: chatJid) }
    }

    func listInnerCircle() async -> [InnerCircleEntry] {
        (try? await runAction { try $0.listInnerCircle() }) ?? []
    }

    func flagWatchlist(chatJid: String, note: String) async throws {
        try await runAction { try $0.flagWatchlist(chatJid: chatJid, note: note) }
    }

    func removeWatchlist(chatJid: String) async throws {
        try await runAction { try $0.removeWatchlist(chatJid: chatJid) }
    }

    func listWatchlist() async -> [WatchlistEntry] {
        (try? await runAction { try $0.listWatchlist() }) ?? []
    }

    func listMessageRevisions(chatJid: String, messageId: String) async -> [MessageRevision] {
        (try? await runAction {
            try $0.listMessageRevisions(chatJid: chatJid, messageId: messageId)
        }) ?? []
    }

    func saveEvidenceItem(chatJid: String, messageId: String, tag: String, note: String) async throws {
        try await runAction {
            try $0.saveEvidenceItem(chatJid: chatJid, messageId: messageId, tag: tag, note: note)
        }
    }

    func removeEvidenceItem(chatJid: String, messageId: String) async throws {
        try await runAction {
            try $0.removeEvidenceItem(chatJid: chatJid, messageId: messageId)
        }
    }

    func listVaultItems(filter: String, query: String) async -> [VaultItem] {
        (try? await runAction {
            try $0.listVaultItems(filter: filter, query: query)
        }) ?? []
    }

    func getSenderDossier(chatJid: String) async -> SenderDossier {
        (try? await runAction { $0.getSenderDossier(chatJid: chatJid) })
            ?? SenderDossier(
                chatJid: chatJid,
                countryHint: "Tidak diketahui",
                firstSeenAt: 0,
                lastSeenAt: 0,
                totalMessages: 0,
                incomingMessages: 0,
                outgoingMessages: 0,
                deletedCount: 0,
                editedCount: 0,
                linkCount: 0,
                mutualGroupNames: [],
                nameHistory: [],
                notes: []
            )
    }

    func inspectUrlOffline(_ url: String) async -> LinkXRayReport {
        (try? await runAction { $0.inspectUrlOffline(url: url) })
            ?? LinkXRayReport(
                rawUrl: url,
                scheme: "unknown",
                host: "",
                isHttps: false,
                isSuspicious: false,
                flags: [],
                finalUrl: nil
            )
    }

    func resolveUrlRedirectOptIn(_ url: String) async -> LinkXRayReport {
        (try? await runAction { $0.resolveUrlRedirectOptIn(url: url) })
            ?? LinkXRayReport(
                rawUrl: url,
                scheme: "unknown",
                host: "",
                isHttps: false,
                isSuspicious: false,
                flags: [],
                finalUrl: nil
            )
    }

    func inspectAttachmentOffline(fileName: String, bytes: Data) async -> AttachmentXRayReport {
        (try? await runAction { $0.inspectAttachmentOffline(fileName: fileName, bytes: bytes) })
            ?? AttachmentXRayReport(
                fileName: fileName,
                sha256Hex: "",
                detectedType: "Umum",
                sizeBytes: UInt64(bytes.count),
                isRisky: false,
                warnings: []
            )
    }

    func pruneVaultOlderThan(days: Int64) async -> UInt32 {
        (try? await runAction { try $0.pruneVaultOlderThan(days: days) }) ?? 0
    }

    func getMediaCacheStats() async -> MediaCacheStats {
        (try? await runAction { $0.getMediaCacheStats() })
            ?? MediaCacheStats(fileCount: 0, totalBytes: 0, maxBytes: 1_073_741_824)
    }

    func clearMediaCache() async throws {
        try await runAction { try $0.clearMediaCache() }
    }

    func getGDriveStatus() async -> GDriveBackupStatus {
        (try? await runAction { $0.getGdriveStatus() })
            ?? GDriveBackupStatus(configured: false, connected: false, clientId: "", accountEmail: "", lastBackupAtMs: 0, lastBackupSize: 0)
    }

    func configureGDriveOAuth(clientId: String, clientSecret: String) async throws {
        try await runAction { try $0.configureGdriveOauth(clientId: clientId, clientSecret: clientSecret) }
    }

    func connectGDriveOAuth() async throws -> GDriveBackupStatus {
        let c = self.client
        return try await withCheckedThrowingContinuation { continuation in
            mediaQueue.async {
                do {
                    continuation.resume(returning: try c.connectGdriveOauth())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    func disconnectGDrive() async throws {
        try await runAction { try $0.disconnectGdrive() }
    }

    func backupToGDrive(password: String) async throws -> GDriveBackupStatus {
        try await runAction { try $0.backupToGdrive(password: password) }
    }

    func restoreFromGDrive(password: String) async throws -> String {
        try await runAction { try $0.restoreFromGdrive(password: password) }
    }
}

/// Sandboxed image thumbnail decoder using macOS ImageIO (`CGImageSource`), never WebKit.
enum SandboxedImageDecoder {
    static let allowedImageMimePrefixes = ["image/png", "image/jpeg", "image/webp", "image/gif", "image/heic"]

    static func isSupportedImageMime(_ mime: String, fileName: String) -> Bool {
        let lower = mime.lowercased()
        if allowedImageMimePrefixes.contains(where: { lower.hasPrefix($0) }) {
            return true
        }
        let ext = (fileName as NSString).pathExtension.lowercased()
        return ["png", "jpg", "jpeg", "webp", "gif", "heic"].contains(ext)
    }

    static func decodeThumbnail(from data: Data, maxPixelSize: Int = 512) -> NSImage? {
        guard !data.isEmpty, data.count <= 52_428_800 else { return nil }
        let srcOptions: [CFString: Any] = [kCGImageSourceShouldCache: false]
        guard let source = CGImageSourceCreateWithData(data as CFData, srcOptions as CFDictionary),
              CGImageSourceGetCount(source) > 0 else {
            return nil
        }
        let thumbOptions: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize
        ]
        guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, thumbOptions as CFDictionary) else {
            return nil
        }
        return NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
    }

    /// Generates a lightweight poster frame for video / video-note (`ptv`) attachments using
    /// Apple `AVAssetImageGenerator` with keyframe-only tolerance for 3-5x faster decoding.
    static func decodeVideoPoster(from data: Data, maxPixelSize: Int = 560) async -> NSImage? {
        guard !data.isEmpty, data.count <= 52_428_800 else { return nil }
        let tmp = FileManager.default.temporaryDirectory
            .appendingPathComponent("kilat-vthumb-\(UUID().uuidString).mp4")
        do {
            try data.write(to: tmp)
            try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: tmp.path)
            defer { try? FileManager.default.removeItem(at: tmp) }
            let asset = AVURLAsset(url: tmp)
            let gen = AVAssetImageGenerator(asset: asset)
            gen.appliesPreferredTrackTransform = true
            gen.requestedTimeToleranceBefore = .positiveInfinity
            gen.requestedTimeToleranceAfter = .positiveInfinity
            gen.maximumSize = CGSize(width: maxPixelSize, height: maxPixelSize)
            let (cgImage, _) = try await gen.image(at: .zero)
            return NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
        } catch {
            return nil
        }
    }

    static func encodeJpeg(_ image: NSImage, quality: CGFloat = 0.78) -> Data? {
        guard let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        let rep = NSBitmapImageRep(cgImage: cg)
        return rep.representation(using: .jpeg, properties: [.compressionFactor: quality])
    }
}

/// Lightweight local disk thumbnail cache (`0600`) so scrolling back renders in <1 ms with zero RAM overhead.
enum ThumbDiskCache {
    private static func fileURL(dataDir: String, messageId: String) -> URL {
        let dir = URL(fileURLWithPath: dataDir, isDirectory: true).appendingPathComponent("thumb_cache", isDirectory: true)
        let safe = messageId.unicodeScalars.map { CharacterSet.alphanumerics.contains($0) ? Character($0) : "_" }
        return dir.appendingPathComponent("\(String(safe)).jpg")
    }

    static func load(dataDir: String, messageId: String) -> NSImage? {
        let url = fileURL(dataDir: dataDir, messageId: messageId)
        guard let data = try? Data(contentsOf: url), !data.isEmpty else { return nil }
        return NSImage(data: data)
    }

    static func save(_ image: NSImage, dataDir: String, messageId: String) {
        guard let jpeg = SandboxedImageDecoder.encodeJpeg(image, quality: 0.78) else { return }
        let url = fileURL(dataDir: dataDir, messageId: messageId)
        let dir = url.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: dir.path)
        try? jpeg.write(to: url, options: .atomic)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
    }
}

/// Native CoreImage QR code generator.
enum SafetyQrGenerator {
    static func makeQrImage(payload: String, dimension: CGFloat = 216) -> NSImage? {
        guard let data = payload.data(using: .utf8),
              let filter = CIFilter(name: "CIQRCodeGenerator") else {
            return nil
        }
        filter.setValue(data, forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let ciImage = filter.outputImage else { return nil }

        let scaleX = dimension / ciImage.extent.size.width
        let scaleY = dimension / ciImage.extent.size.height
        let transformed = ciImage.transformed(by: CGAffineTransform(scaleX: scaleX, y: scaleY))

        let rep = NSCIImageRep(ciImage: transformed)
        let nsImage = NSImage(size: rep.size)
        nsImage.addRepresentation(rep)
        return nsImage
    }
}
