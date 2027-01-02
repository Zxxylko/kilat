import AppKit
import AVFoundation
import Foundation
import KilatCore
import LocalAuthentication
import UniformTypeIdentifiers
@preconcurrency import UserNotifications

enum SidebarFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case unread = "Unread"
    case groups = "Groups"
    case archived = "Archived"

    var id: String { rawValue }

    var label: String {
        switch self {
        case .all: return "Semua"
        case .unread: return "Belum Dibaca"
        case .groups: return "Grup"
        case .archived: return "Arsip"
        }
    }
}

@MainActor
final class KilatViewModel: ObservableObject {
    // WhatsApp Session & Presence State
    @Published var usePhonePairCode: Bool = false
    @Published var waPairPhoneNumber: String = ""
    @Published private(set) var waSnapshot: WaSessionSnapshot = WaSessionSnapshot(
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
        revision: 0
    )
    @Published private(set) var hasCachedWhatsAppSession: Bool = false
    @Published private(set) var typingByChat: [String: String] = [:]
    @Published var dismissedCallId: String?
    let callManager = CallManager()

    // Unique Features & Local API / Webhook Settings
    @Published var isSettingsSheetPresented: Bool = false
    @Published var draftSettings: WaFeatureSettings = WaFeatureSettings(
        ghostMode: false,
        antiDeleteEnabled: true,
        apiEnabled: false,
        apiPort: 8787,
        webhookUrl: "",
        webhookSecret: ""
    )
    @Published private(set) var scheduledMessages: [WaScheduledMessage] = []
    @Published private(set) var unlockedLockedChatJids: Set<String> = []
    @Published private(set) var vnTranscripts: [String: String] = [:]
    @Published private(set) var transcribingMessageIds: Set<String> = []

    // Api Streak (2-Way), Save Contact (Sync to Phone), Memory Cards, Promise Radar & Kilas Balik
    @Published private(set) var streaksByChat: [String: WaStreakInfo] = [:]
    @Published private(set) var activeMemoryCard: WaMemoryCard?
    @Published private(set) var promises: [WaPromiseItem] = []
    @Published private(set) var onThisDayMessages: [WaMessage] = []
    @Published var isSaveContactSheetPresented: Bool = false
    @Published var isPromisesSheetPresented: Bool = false
    @Published var isOnThisDaySheetPresented: Bool = false
    @Published var editContactName: String = ""
    @Published var editMemoryNote: String = ""
    @Published var editMemoryPinBanner: Bool = false

    // Conversations & Messages
    @Published private(set) var isBootstrapping: Bool = true
    @Published private(set) var chats: [WaChat] = []
    @Published var selectedChatJid: String? {
        didSet {
            if selectedChatJid != oldValue {
                loadChatTask?.cancel()
                replyingTo = nil
                editingMessage = nil
                pastedImageData = nil
                pastedImagePreview = nil
                if let jid = selectedChatJid {
                    loadChatTask = Task {
                        await loadSelectedChat(jid: jid, markRead: true)
                    }
                } else {
                    messages = []
                    hasMoreOlderMessages = false
                }
            }
        }
    }
    @Published private(set) var messages: [WaMessage] = []
    @Published private(set) var hasMoreOlderMessages: Bool = false
    @Published private(set) var isLoadingOlder: Bool = false
    @Published var unreadDividerMessageId: String?
    @Published var unreadDividerCount: Int = 0
    @Published var forwardSearchQuery: String = ""

    // Search & Filtering
    @Published var sidebarFilter: SidebarFilter = .all
    @Published var sidebarSearchText: String = ""
    @Published var isShowingInChatSearch: Bool = false
    @Published var inChatSearchQuery: String = ""
    @Published private(set) var globalSearchHits: [WaSearchHit] = []

    // Interactive Composer State (Reply / Edit / Paste Screenshot)
    @Published var composerText: String = ""
    @Published var replyingTo: WaMessage?
    @Published var editingMessage: WaMessage?
    @Published var pastedImageData: Data?
    @Published var pastedImagePreview: NSImage?
    @Published var isComposerDropTargeted: Bool = false

    // Modals, Panels & UX Flags
    @Published var isInspectorPresented: Bool = false
    @Published var isCommandPalettePresented: Bool = false
    @Published var isNewChatSheetPresented: Bool = false
    @Published var paletteQuery: String = ""
    @Published var newChatPhone: String = ""
    @Published var newChatMessage: String = ""

    @Published private(set) var isOffline: Bool = false
    @Published private(set) var isBusy: Bool = false
    @Published var isAppLocked: Bool = false
    @Published var errorBanner: String?
    @Published var infoToast: String?
    @Published var appearance: AppearancePreference = .system
    @Published var hideNotificationPreview: Bool = true

    // Bounded in-memory caches (RAM-light)
    @Published private(set) var imageThumbnails: [String: NSImage] = [:]
    private var imageThumbnailOrder: [String] = []
    @Published private(set) var avatarImages: [String: NSImage] = [:]
    @Published var lightboxImage: NSImage?
    @Published var lightboxTitle: String = ""
    @Published var lightboxMessage: WaMessage?
    @Published var lightboxOcrText: String?
    @Published var lightboxQrPayloads: [String] = []
    @Published var isScanningLightbox: Bool = false

    // Native In-App Video Player (`AVKit`)
    @Published var activeVideoPlayerURL: URL?
    @Published var activeVideoPlayerTitle: String = "Video"
    @Published var activeVideoPlayerMessage: WaMessage?

    // Second Brain Offline Summary
    @Published var activeDigest: ChatDigestSummary?
    @Published var isDigestSheetPresented: Bool = false

    // Cyber Shield (Offline Anti-Scam & Urgent Call Verification)
    @Published var trustReportsByChat: [String: CallerTrustReport] = [:]
    @Published var messageRiskByMsgId: [String: MessageRiskReport] = [:]
    @Published var incomingCallTrust: CallerTrustReport?
    @Published var isInnerCircleSheetPresented: Bool = false
    @Published var isWatchlistSheetPresented: Bool = false
    @Published var isPingCircleSheetPresented: Bool = false
    @Published var shieldTargetJid: String = ""
    @Published var draftSafeWordHint: String = ""
    @Published var draftBackupJid: String = ""
    @Published var draftWatchlistNote: String = ""
    @Published var draftPingText: String = "Ada telepon/pesan darurat yang menyebut kamu. Posisi kamu aman?"

    // Safe Vault Suite & Cyber Transparency Dossier
    @Published var isVaultSheetPresented: Bool = false
    @Published var isVaultUnlocked: Bool = false
    @Published var vaultActiveTab: String = "deleted"
    @Published var vaultSearchQuery: String = ""
    @Published var vaultItems: [VaultItem] = []
    @Published var activeSenderDossier: SenderDossier?
    @Published var activeLinkXRay: LinkXRayReport?
    @Published var isCheckingRedirect: Bool = false
    @Published var activeAttachmentXRay: AttachmentXRayReport?
    @Published var isEditHistorySheetPresented: Bool = false
    @Published var activeEditRevisions: [MessageRevision] = []
    @Published var isSaveEvidenceSheetPresented: Bool = false
    @Published var evidenceTargetChatJid: String = ""
    @Published var evidenceTargetMessageId: String = ""
    @Published var draftEvidenceTag: String = "Penting"
    @Published var draftEvidenceNote: String = ""
    @Published var vaultRetentionDays: Int = 90

    // Focus Shield (VIP Lingkaran Dalam Bypass) + Portable Encrypted Backup (.kilatbackup)
    @Published var focusModeEnabled: Bool = UserDefaults.standard.bool(forKey: "kilat.focus.enabled") {
        didSet { UserDefaults.standard.set(focusModeEnabled, forKey: "kilat.focus.enabled") }
    }
    @Published var focusStartHour: Int = UserDefaults.standard.object(forKey: "kilat.focus.start") as? Int ?? 22 {
        didSet { UserDefaults.standard.set(focusStartHour, forKey: "kilat.focus.start") }
    }
    @Published var focusEndHour: Int = UserDefaults.standard.object(forKey: "kilat.focus.end") as? Int ?? 7 {
        didSet { UserDefaults.standard.set(focusEndHour, forKey: "kilat.focus.end") }
    }
    @Published var focusVipBypass: Bool = UserDefaults.standard.object(forKey: "kilat.focus.vip") as? Bool ?? true {
        didSet { UserDefaults.standard.set(focusVipBypass, forKey: "kilat.focus.vip") }
    }
    @Published var isBackupSheetPresented: Bool = false
    @Published var backupPassword: String = ""
    @Published var backupStatusMessage: String?
    @Published var gdriveStatus: GDriveBackupStatus = GDriveBackupStatus(configured: false, connected: false, clientId: "", accountEmail: "", lastBackupAtMs: 0, lastBackupSize: 0)
    @Published var gdriveClientIdDraft: String = ""
    @Published var gdriveClientSecretDraft: String = ""
    @Published var isGDriveBusy: Bool = false
    @Published var mediaCacheStats: MediaCacheStats = MediaCacheStats(fileCount: 0, totalBytes: 0, maxBytes: 1_073_741_824)

    // Quick Snippets (`/`), Offline File Converter & OCR Photo Search Index
    @Published var quickSnippets: [QuickSnippet] = QuickSnippetsStore.load()
    @Published var isSnippetsSheetPresented: Bool = false
    @Published var newSnippetShortcut: String = ""
    @Published var newSnippetTitle: String = ""
    @Published var newSnippetBody: String = ""

    @Published var isFileConverterPresented: Bool = false
    @Published var converterSourceURL: URL?
    @Published var converterTargetFormat: ConvertTargetFormat = .pdf
    @Published var converterQuality: Double = 0.78
    @Published var converterStatusMessage: String?
    @Published var isConvertingFile: Bool = false

    // Per-Chat Bubble Themes (classic, doomsday, cyber, rose, aurora, mono)
    @Published var chatThemesByJid: [String: String] = (UserDefaults.standard.dictionary(forKey: "kilat.chatThemes.v1") as? [String: String]) ?? [:]
    private var lastSyncedThemeMsgIdByChat: [String: String] = [:]
    private var activeThemePickerSheet: NSWindow?

    @Published var isOcrSearchSheetPresented: Bool = false
    @Published var ocrSearchQuery: String = ""
    @Published var ocrSearchResults: [OcrIndexEntry] = []
    private lazy var ocrIndex = OcrSearchIndex(dataDirectoryPath: dataDirectoryPath)

    // Custom Contact Titles ("Girlfriend", "Boss", "Friend", etc.)
    @Published var contactTitles: [String: ContactTitleTag] = ContactTitleStore.load()
    @Published var isTitleEditorPresented: Bool = false

    // Shared Media, Files & Links Gallery (viewport-driven on-demand, pre-indexed off main thread)
    @Published var isSharedMediaSheetPresented: Bool = false
    @Published var sharedMediaHistory: [WaMessage] = []
    @Published var sharedMediaVisuals: [WaMessage] = []
    @Published var sharedMediaDocs: [WaMessage] = []
    @Published var sharedMediaLinks: [SharedLinkEntry] = []
    @Published var isLoadingSharedMedia: Bool = false
    @Published var sharedMediaTab: String = "media"
    @Published var sharedMediaQuery: String = ""
    @Published private(set) var galleryThumbnails: [String: NSImage] = [:]
    private var inFlightGalleryThumbnails: Set<String> = []
    @Published var galleryPreviewImage: NSImage?
    @Published var galleryPreviewMessage: WaMessage?
    @Published var galleryPreviewLoading: Bool = false
    @Published var galleryErrorText: String?
    @Published var titleTargetJid: String = ""
    @Published var titleTargetName: String = ""
    @Published var draftContactTitle: String = ""
    @Published var draftTitleColorKey: String = "rose"
    @Published var draftTitleIconName: String = "heart.fill"

    // Kilat-to-Kilat Together (Live Snap, Shared Mood, Countdown, Bucket List, Gentle Ping)
    @Published var togetherDataByChat: [String: KilatTogetherData] = KilatTogetherStore.load()
    @Published var isTogetherSheetPresented: Bool = false
    @Published var togetherActiveTab: String = "mood"
    @Published var isLiveSnapSheetPresented: Bool = false
    @Published var draftMoodText: String = ""
    @Published var draftEventTitle: String = ""
    @Published var draftEventDate: Date = Date().addingTimeInterval(86_400 * 7)
    @Published var draftBucketText: String = ""
    @Published var gentlePingBannerText: String?

    private var inFlightThumbnails: Set<String> = []
    private var fetchedAvatarJids: Set<String> = []

    private var backend: KilatBackendActor?
    private var waLoopTask: Task<Void, Never>?
    private var loadChatTask: Task<Void, Never>?
    private var lastKnownUnreadTotal: Int64 = 0
    private let pageSize: UInt32 = 40

    let profileName: String
    let dataDirectoryPath: String

    init() {
        let env = ProcessInfo.processInfo.environment
        let rawProfile = env["KILAT_PROFILE"] ?? "default"
        let sanitized = rawProfile.filter { $0.isLetter || $0.isNumber || $0 == "_" || $0 == "-" }
        let profile = sanitized.isEmpty ? "default" : sanitized
        self.profileName = profile

        let appSupport = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        ).first!
        self.dataDirectoryPath = appSupport
            .appendingPathComponent("Kilat", isDirectory: true)
            .appendingPathComponent(profile, isDirectory: true)
            .path

        NotificationCenter.default.addObserver(
            forName: NSWorkspace.didWakeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor in
                await self?.syncNow()
            }
        }

        NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.backend?.checkpointStorageSync()
            }
        }
    }

    var isReadyForMainChat: Bool {
        let phase = waSnapshot.phase
        if ["qr_ready", "pair_code_ready", "qr_expired", "logged_out"].contains(phase) {
            return false
        }
        if phase == "connected" {
            return true
        }
        if phase == "syncing" && !chats.isEmpty {
            return true
        }
        return hasCachedWhatsAppSession && !chats.isEmpty
    }

    var activeAccountLabel: String {
        if let name = waSnapshot.pushName, !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return name
        }
        if let jid = waSnapshot.accountJid, !jid.isEmpty {
            return Self.formatPhoneOrJid(jid)
        }
        return "WhatsApp Tertaut"
    }

    var activeAccountSubtitle: String? {
        guard let jid = waSnapshot.accountJid, !jid.isEmpty else { return nil }
        return Self.formatPhoneOrJid(jid)
    }

    var selectedChat: WaChat? {
        guard let jid = selectedChatJid else { return nil }
        return chats.first(where: { $0.jid == jid })
    }

    var filteredChats: [WaChat] {
        chats.filter { chat in
            let matchesFilter: Bool = {
                switch sidebarFilter {
                case .all: return !chat.archived
                case .unread: return !chat.archived && chat.unreadCount > 0
                case .groups: return !chat.archived && chat.isGroup
                case .archived: return chat.archived
                }
            }()
            guard matchesFilter else { return false }

            let q = sidebarSearchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if q.isEmpty { return true }
            return chat.title.lowercased().contains(q)
                || chat.jid.lowercased().contains(q)
                || (chat.lastPreview?.lowercased().contains(q) ?? false)
        }
    }

    var visibleMessages: [WaMessage] {
        let q = inChatSearchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard isShowingInChatSearch, !q.isEmpty else { return messages }
        return messages.filter { $0.bodyText.lowercased().contains(q) }
    }

    static func formatPhoneOrJid(_ jid: String) -> String {
        let user = jid.split(separator: "@").first.map(String.init) ?? jid
        let base = user.split(separator: ":").first.map(String.init) ?? user
        if jid.hasSuffix("@s.whatsapp.net"), base.allSatisfy(\.isNumber) {
            return "+\(base)"
        }
        return jid
    }

    func selectChatAtIndex(_ index: Int) {
        let list = filteredChats
        guard index >= 0, index < list.count else { return }
        selectedChatJid = list[index].jid
    }

    func cancelActiveComposerMode() {
        if editingMessage != nil {
            editingMessage = nil
            composerText = ""
        } else if replyingTo != nil {
            replyingTo = nil
        } else if pastedImageData != nil {
            pastedImageData = nil
            pastedImagePreview = nil
        } else if isShowingInChatSearch {
            isShowingInChatSearch = false
            inChatSearchQuery = ""
        }
    }

    func handleAppLocked() {
        isAppLocked = true
        isCommandPalettePresented = false
        isNewChatSheetPresented = false
        isSettingsSheetPresented = false
        paletteQuery = ""
        globalSearchHits = []
        imageThumbnails.removeAll()
        imageThumbnailOrder.removeAll()
        avatarImages.removeAll()
        fetchedAvatarJids.removeAll()
        unlockedLockedChatJids.removeAll()
        vnTranscripts.removeAll()
        pastedImageData = nil
        pastedImagePreview = nil
    }

    func handleAppUnlocked() {
        isAppLocked = false
        if let jid = selectedChatJid {
            loadChatTask?.cancel()
            loadChatTask = Task { await loadSelectedChat(jid: jid, markRead: true) }
        }
    }

    // MARK: - Bootstrap & Session Lifecycle

    func bootstrap() async {
        guard backend == nil else { return }
        let profile = profileName
        let dataDir = dataDirectoryPath

        do {
            // Initialize SQLCipher + Keychain off @MainActor so startup never blocks UI
            let actor = try await Task.detached(priority: .userInitiated) {
                try KilatBackendActor(profile: profile, dataDir: dataDir)
            }.value
            self.backend = actor

            let signalPath = (dataDirectoryPath as NSString).appendingPathComponent("wa_signal.db")
            self.hasCachedWhatsAppSession = FileManager.default.fileExists(atPath: signalPath)

            await reloadChats()
            await refreshSettingsAndScheduled()
            await refreshPromises()
            if selectedChatJid == nil, let first = filteredChats.first {
                selectedChatJid = first.jid
            }
            isBootstrapping = false
            startWhatsAppEventLoop(forceRestart: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
            isBootstrapping = false
        } catch {
            errorBanner = "Gagal membuka penyimpanan SQLCipher: \(error.localizedDescription)"
            isBootstrapping = false
        }
    }

    func restartWhatsAppQr() async {
        guard let actor = backend else { return }
        errorBanner = nil
        isBusy = true
        defer { isBusy = false }
        do {
            let snap = try await actor.startWhatsapp(forceRestart: true)
            applySnapshot(snap)
            startWhatsAppEventLoop(forceRestart: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func requestWhatsAppPairCode() async {
        guard let actor = backend else { return }
        let phone = waPairPhoneNumber.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !phone.isEmpty else { return }
        isBusy = true
        errorBanner = nil
        defer { isBusy = false }
        do {
            let snap = try await actor.startWhatsappPairCode(phoneNumber: phone)
            applySnapshot(snap)
            startWhatsAppEventLoop(forceRestart: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func syncNow() async {
        guard let actor = backend else { return }
        _ = try? await actor.startWhatsapp(forceRestart: false)
        await reloadChats()
        if let jid = selectedChatJid {
            await loadSelectedChat(jid: jid, markRead: !isAppLocked)
        }
    }

    func logoutWhatsApp() async {
        guard let actor = backend else { return }
        waLoopTask?.cancel()
        isBusy = true
        errorBanner = nil
        defer { isBusy = false }
        do {
            try await actor.logoutWhatsapp()
            hasCachedWhatsAppSession = false
            selectedChatJid = nil
            chats = []
            messages = []
            typingByChat = [:]
            imageThumbnails.removeAll()
        imageThumbnailOrder.removeAll()
            avatarImages.removeAll()
            fetchedAvatarJids.removeAll()
            updateDockBadge(unreadTotal: 0)
            let snap = try await actor.startWhatsapp(forceRestart: true)
            applySnapshot(snap)
            startWhatsAppEventLoop(forceRestart: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private func startWhatsAppEventLoop(forceRestart: Bool) {
        waLoopTask?.cancel()
        waLoopTask = Task { [weak self] in
            guard let self, let actor = self.backend else { return }
            do {
                let initial = try await actor.startWhatsapp(forceRestart: forceRestart)
                self.applySnapshot(initial)
                await self.reloadChats()
            } catch let err as KilatError {
                self.errorBanner = err.userFacingMessage
            } catch {
                self.errorBanner = error.localizedDescription
            }

            while !Task.isCancelled {
                let rev = self.waSnapshot.revision
                let updated = await actor.waitForWhatsappUpdate(sinceRevision: rev, timeoutMs: 25_000)
                if Task.isCancelled { break }
                guard updated.revision != rev || updated.phase != self.waSnapshot.phase else { continue }

                let prevUnread = self.lastKnownUnreadTotal
                self.applySnapshot(updated)

                // Differential refresh: presence updates touch ZERO SQLCipher queries!
                if updated.lastChangeKind == "presence" {
                    continue
                }

                await self.reloadChats()
                if let currentJid = self.selectedChatJid,
                   updated.lastChangedChat == nil || updated.lastChangedChat == currentJid {
                    await self.loadSelectedChat(jid: currentJid, markRead: !self.isAppLocked)
                }

                let newUnread = self.lastKnownUnreadTotal
                if newUnread > prevUnread && updated.phase == "connected" {
                    self.notifyIncomingMessages(count: Int(newUnread - prevUnread))
                }
            }
        }
    }

    private func applySnapshot(_ snap: WaSessionSnapshot) {
        self.waSnapshot = snap
        var map: [String: String] = [:]
        for entry in snap.typingEntries {
            if let sep = entry.firstIndex(of: "|") {
                let jid = String(entry[..<sep])
                let label = String(entry[entry.index(after: sep)...])
                map[jid] = label
            }
        }
        self.typingByChat = map

        if snap.phase == "connected" {
            self.hasCachedWhatsAppSession = true
            self.isOffline = false
        } else if snap.phase == "logged_out" {
            self.hasCachedWhatsAppSession = false
        } else if snap.phase == "error" {
            self.isOffline = hasCachedWhatsAppSession
        }
    }

    // MARK: - Data Loading & Lazy Avatars

    func reloadChats() async {
        guard let actor = backend else { return }
        do {
            let list = try await actor.listWhatsappChats()
            self.chats = list
            let tzOffset = Int64(TimeZone.current.secondsFromGMT())
            let streakList = await actor.listWhatsappStreaks(tzOffsetSecs: tzOffset)
            var sMap: [String: WaStreakInfo] = [:]
            for s in streakList {
                sMap[s.chatJid] = s
            }
            self.streaksByChat = sMap
            let unreadTotal = list
                .filter { !$0.archived && !$0.muted }
                .reduce(Int64(0)) { $0 + max(0, $1.unreadCount) }
            self.lastKnownUnreadTotal = unreadTotal
            updateDockBadge(unreadTotal: unreadTotal)

            if selectedChatJid == nil, let first = filteredChats.first {
                selectedChatJid = first.jid
            }
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func isChatCurrentlyLocked(_ chat: WaChat) -> Bool {
        chat.locked && !unlockedLockedChatJids.contains(chat.jid)
    }

    func unlockSingleChatWithTouchId(_ chat: WaChat) async {
        let context = LAContext()
        var err: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &err) else {
            errorBanner = "Touch ID / Password macOS tidak tersedia."
            return
        }
        do {
            let ok = try await context.evaluatePolicy(
                .deviceOwnerAuthentication,
                localizedReason: "Buka chat terkunci \"\(chat.title)\""
            )
            if ok {
                unlockedLockedChatJids.insert(chat.jid)
                await loadSelectedChat(jid: chat.jid, markRead: true)
            }
        } catch {
            infoToast = "Pembukaan chat dibatalkan."
        }
    }

    func toggleChatLock(_ chat: WaChat) async {
        guard let actor = backend else { return }
        do {
            let nextLocked = !chat.locked
            try await actor.setWhatsappChatLocked(chatJid: chat.jid, locked: nextLocked)
            if nextLocked {
                unlockedLockedChatJids.remove(chat.jid)
            }
            await reloadChats()
            infoToast = nextLocked ? "Chat dikunci dengan Touch ID." : "Kunci Touch ID chat dilepas."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func refreshSettingsAndScheduled() async {
        guard let actor = backend else { return }
        self.draftSettings = await actor.getWhatsappSettings()
        self.scheduledMessages = (try? await actor.listScheduledWhatsappMessages()) ?? []
    }

    func saveFeatureSettings() async {
        guard let actor = backend else { return }
        do {
            let saved = try await actor.saveWhatsappSettings(draftSettings)
            self.draftSettings = saved
            infoToast = saved.apiEnabled
                ? "Pengaturan disimpan · API aktif di http://127.0.0.1:\(saved.apiPort)"
                : "Pengaturan disimpan."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func toggleGhostModeQuick() async {
        draftSettings.ghostMode.toggle()
        await saveFeatureSettings()
    }

    func copyApiToken() async {
        guard let actor = backend else { return }
        do {
            let token = try await actor.getApiBearerToken()
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(token, forType: .string)
            infoToast = "Bearer Token API disalin dari macOS Keychain."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func rotateApiToken() async {
        guard let actor = backend else { return }
        do {
            let token = try await actor.rotateApiBearerToken()
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(token, forType: .string)
            infoToast = "Token baru dibuat & disalin ke clipboard."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func sendTestWebhook() async {
        guard let actor = backend else { return }
        do {
            _ = try await actor.saveWhatsappSettings(draftSettings)
            try await actor.testWhatsappWebhook()
            infoToast = "Webhook tes dikirim (periksa server tujuan Anda)."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func scheduleCurrentComposerMessage(delaySeconds: Int64) async {
        guard let actor = backend, let chat = selectedChat else { return }
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else {
            infoToast = "Tulis pesan dulu sebelum menjadwalkan."
            return
        }
        let sendAtMs = Int64(Date().timeIntervalSince1970 * 1000.0) + (delaySeconds * 1000)
        do {
            _ = try await actor.scheduleWhatsappMessage(
                chatOrPhone: chat.jid,
                bodyText: text,
                sendAtMs: sendAtMs
            )
            composerText = ""
            scheduledMessages = (try? await actor.listScheduledWhatsappMessages()) ?? []
            infoToast = "Pesan dijadwalkan untuk dikirim otomatis."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func cancelScheduledMessage(id: String) async {
        guard let actor = backend else { return }
        do {
            try await actor.cancelScheduledWhatsappMessage(id: id)
            scheduledMessages = (try? await actor.listScheduledWhatsappMessages()) ?? []
            infoToast = "Pesan terjadwal dibatalkan."
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func transcribeVoiceNote(message: WaMessage) async {
        guard let actor = backend,
              !transcribingMessageIds.contains(message.id) else { return }
        transcribingMessageIds.insert(message.id)
        defer { transcribingMessageIds.remove(message.id) }
        do {
            let bytes = try await actor.downloadWhatsappMedia(chatJid: message.chatJid, messageId: message.id)
            let ext = (message.mediaFileName as NSString?)?.pathExtension ?? "ogg"
            let transcript = try await SpeechTranscriber.shared.transcribe(
                audioData: bytes,
                fileExtension: ext.isEmpty ? "ogg" : ext
            )
            vnTranscripts[message.id] = transcript.isEmpty ? "(Tidak ada suara terdeteksi)" : transcript
        } catch {
            errorBanner = "Transkrip offline gagal: \(error.localizedDescription)"
        }
    }

    private func updateDockBadge(unreadTotal: Int64) {
        NSApplication.shared.dockTile.badgeLabel = unreadTotal > 0 ? "\(unreadTotal)" : nil
    }

    func loadSelectedChat(jid: String, markRead: Bool) async {
        guard let actor = backend else { return }
        if !isAppLocked {
            requestLazyAvatar(for: jid)
        }
        do {
            let prevUnread = markRead ? Int(chats.first(where: { $0.jid == jid })?.unreadCount ?? 0) : 0
            if markRead && !isAppLocked {
                let marked = (try? await actor.markWhatsappChatRead(chatJid: jid)) ?? 0
                guard !Task.isCancelled, self.selectedChatJid == jid else { return }
                if marked > 0 {
                    await reloadChats()
                }
            }
            let fetched = try await actor.listWhatsappMessages(chatJid: jid, limit: pageSize, beforeTs: nil)
            guard !Task.isCancelled, self.selectedChatJid == jid else { return }
            self.messages = fetched
            if markRead {
                if prevUnread > 0 {
                    let incoming = fetched.filter { !$0.isFromMe }
                    self.unreadDividerMessageId = incoming.suffix(prevUnread).first?.id
                    self.unreadDividerCount = prevUnread
                } else {
                    self.unreadDividerMessageId = nil
                    self.unreadDividerCount = 0
                }
            }
            self.hasMoreOlderMessages = fetched.count >= Int(pageSize)
            self.activeMemoryCard = await actor.getWhatsappMemoryCard(chatJid: jid)
            self.trustReportsByChat[jid] = await actor.evaluateCallerTrust(chatJid: jid)

            var risks: [String: MessageRiskReport] = [:]
            for msg in fetched.suffix(40) where !msg.isFromMe {
                let r = await actor.analyzeMessageRisk(body: msg.bodyText, fileName: msg.mediaFileName)
                if r.level != "none" {
                    risks[msg.id] = r
                }
            }
            self.messageRiskByMsgId = risks
            applyKilatTogetherTokens(chatJid: jid, from: fetched)

            let activeIds = Set(fetched.map(\.id))
            imageThumbnails = imageThumbnails.filter { activeIds.contains($0.key) }

            if !isAppLocked {
                for msg in fetched.suffix(8) {
                    let isImg = msg.mediaKind == "image" || msg.mediaKind == "sticker"
                    if imageThumbnails[msg.id] == nil,
                       !inFlightThumbnails.contains(msg.id),
                       isImg || (msg.mediaMime.map { SandboxedImageDecoder.isSupportedImageMime($0, fileName: msg.mediaFileName ?? "") } ?? false) {
                        inFlightThumbnails.insert(msg.id)
                        let mid = msg.id
                        let kind = msg.mediaKind ?? "image"
                        Task { await loadSandboxedThumbnail(chatJid: jid, messageId: mid, mediaKind: kind) }
                    }
                }
            }
        } catch let err as KilatError {
            guard self.selectedChatJid == jid else { return }
            errorBanner = err.userFacingMessage
        } catch {
            guard self.selectedChatJid == jid else { return }
            errorBanner = error.localizedDescription
        }
    }

    func loadOlderMessages() async {
        guard let actor = backend,
              let jid = selectedChatJid,
              let oldest = messages.first,
              !isLoadingOlder else { return }
        isLoadingOlder = true
        defer { isLoadingOlder = false }
        do {
            let older = try await actor.listWhatsappMessages(
                chatJid: jid,
                limit: pageSize,
                beforeTs: oldest.timestamp
            )
            guard self.selectedChatJid == jid else { return }
            if older.isEmpty {
                hasMoreOlderMessages = false
            } else {
                let existingIds = Set(messages.map(\.id))
                let uniqueOlder = older.filter { !existingIds.contains($0.id) }
                messages.insert(contentsOf: uniqueOlder, at: 0)
                hasMoreOlderMessages = older.count >= Int(pageSize)
            }
        } catch {
            hasMoreOlderMessages = false
        }
    }

    /// Fetches profile picture preview lazily for visible/selected chats (bounded to 48 in RAM).
    func requestLazyAvatar(for jid: String) {
        guard !isAppLocked,
              avatarImages[jid] == nil,
              !fetchedAvatarJids.contains(jid),
              let actor = backend else { return }
        fetchedAvatarJids.insert(jid)
        Task {
            guard let urlStr = await actor.fetchWhatsappProfilePictureUrl(chatJid: jid),
                  let url = URL(string: urlStr),
                  url.scheme == "https" else { return }
            guard let (data, _) = try? await URLSession.shared.data(from: url) else { return }
            let image = await Task.detached(priority: .utility) {
                SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: 128)
            }.value
            guard !self.isAppLocked, let image else { return }
            if avatarImages.count > 20 {
                avatarImages.removeAll(keepingCapacity: false)
            }
            self.avatarImages[jid] = image
        }
    }

    func requestImagePreview(for msg: WaMessage, maxPixelSize: Int = 360) {
        let kind = msg.mediaKind ?? ""
        guard !isAppLocked,
              kind == "image" || kind == "sticker" || kind == "video" || kind == "ptv",
              imageThumbnails[msg.id] == nil,
              !inFlightThumbnails.contains(msg.id) else { return }
        inFlightThumbnails.insert(msg.id)
        let chatJid = msg.chatJid
        let mid = msg.id
        Task { await loadSandboxedThumbnail(chatJid: chatJid, messageId: mid, mediaKind: kind, maxPixelSize: maxPixelSize) }
    }

    func openInAppVideoPlayer(for msg: WaMessage) async {
        guard let actor = backend, !isAppLocked else { return }
        closeInAppVideoPlayer()
        do {
            let data = try await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id)
            guard !data.isEmpty else {
                errorBanner = "File video kosong atau belum tersedia di server WhatsApp."
                return
            }
            let mime = (msg.mediaMime ?? "video/mp4").lowercased()
            let ext: String
            if mime.contains("quicktime") || mime.contains("mov") {
                ext = "mov"
            } else if mime.contains("webm") {
                ext = "webm"
            } else {
                ext = "mp4"
            }
            let tmp = FileManager.default.temporaryDirectory
                .appendingPathComponent("kilat-play-\(UUID().uuidString).\(ext)")
            try data.write(to: tmp, options: .atomic)
            try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: tmp.path)
            activeVideoPlayerTitle = msg.mediaFileName ?? (msg.mediaKind == "ptv" ? "Video Note" : "Video")
            activeVideoPlayerMessage = msg
            activeVideoPlayerURL = tmp
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = "Gagal memuat video: \(error.localizedDescription)"
        }
    }

    func closeInAppVideoPlayer() {
        if let url = activeVideoPlayerURL {
            try? FileManager.default.removeItem(at: url)
        }
        activeVideoPlayerURL = nil
        activeVideoPlayerMessage = nil
    }

    func openOfflineDigest() {
        activeDigest = ChatSummaryHelper.summarize(messages: messages)
        isDigestSheetPresented = true
    }

    func scanLightboxImageWithVision() async {
        guard let img = lightboxImage, !isScanningLightbox else { return }
        isScanningLightbox = true
        defer { isScanningLightbox = false }
        let res = await ImageVisionHelper.scan(image: img)
        lightboxOcrText = res.text.isEmpty ? "(Tidak ada teks terdeteksi di gambar)" : res.text
        lightboxQrPayloads = res.qrPayloads
        if !res.text.isEmpty, let msg = lightboxMessage {
            let title = chats.first(where: { $0.jid == msg.chatJid })?.title ?? msg.chatJid
            ocrIndex.record(chatJid: msg.chatJid, chatTitle: title, messageId: msg.id, text: res.text)
        }
    }

    func copyImageToClipboard(for msg: WaMessage) async {
        guard let actor = backend, !isAppLocked else { return }
        do {
            let data = try await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id)
            let img: NSImage? = await Task.detached(priority: .userInitiated) {
                NSImage(data: data) ?? SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: 2048)
            }.value
            guard let img else {
                errorBanner = "Gambar tidak dapat disalin ke clipboard."
                return
            }
            NSPasteboard.general.clearContents()
            NSPasteboard.general.writeObjects([img])
            infoToast = "Gambar disalin ke clipboard"
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = "Gagal menyalin gambar: \(error.localizedDescription)"
        }
    }

    func openForwardPicker(for msg: WaMessage) {
        forwardSearchQuery = ""
        ForwardMessageSheetController.shared.present(vm: self, message: msg)
    }

    func forwardMessage(_ msg: WaMessage, to target: WaChat) async {
        guard let actor = backend, !isAppLocked else { return }
        ForwardMessageSheetController.shared.dismissIfPresented()
        do {
            if msg.mediaKind != nil {
                let data = try await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id)
                let ext = msg.mediaKind == "image" ? "jpg" : (msg.mediaKind == "sticker" ? "webp" : ((msg.mediaKind == "video" || msg.mediaKind == "ptv") ? "mp4" : "bin"))
                let fileName = msg.mediaFileName ?? "kilat-media.\(ext)"
                let mime = msg.mediaMime ?? (msg.mediaKind == "image" ? "image/jpeg" : "application/octet-stream")
                let cap = msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
                let cleanCap = ["Foto", "📷 Foto", "Video", "🎬 Video", "Stiker", "🏷️ Stiker"].contains(cap) ? "" : cap
                _ = try await actor.sendWhatsappMedia(
                    chatOrPhone: target.jid,
                    fileName: fileName,
                    mimeType: mime,
                    bytes: data,
                    caption: cleanCap
                )
            } else {
                let text = msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty else { return }
                _ = try await actor.sendWhatsappText(chatOrPhone: target.jid, bodyText: text)
            }
            infoToast = "Diteruskan ke \(target.title)"
            await reloadChats()
            if selectedChatJid == target.jid {
                await loadSelectedChat(jid: target.jid, markRead: false)
            }
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = "Gagal meneruskan pesan: \(error.localizedDescription)"
        }
    }

    func openImageLightbox(for msg: WaMessage) async {
        lightboxMessage = msg
        lightboxTitle = msg.mediaFileName ?? "Foto WhatsApp"
        lightboxOcrText = nil
        lightboxQrPayloads = []
        if let cached = imageThumbnails[msg.id] ?? galleryThumbnails[msg.id] {
            lightboxImage = cached
        }
        guard let actor = backend, !isAppLocked else { return }
        if let data = try? await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id) {
            let full = await Task.detached(priority: .userInitiated) {
                SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: 1600)
            }.value
            if let full {
                lightboxImage = full
            }
        }
    }

    private func loadSandboxedThumbnail(chatJid: String, messageId: String, mediaKind: String = "image", maxPixelSize: Int = 360) async {
        defer { inFlightThumbnails.remove(messageId) }
        guard let actor = backend, !isAppLocked else { return }
        guard let data = try? await actor.downloadWhatsappMedia(chatJid: chatJid, messageId: messageId) else { return }
        let isVideo = mediaKind == "video" || mediaKind == "ptv"
        let image: NSImage?
        if isVideo {
            image = await SandboxedImageDecoder.decodeVideoPoster(from: data, maxPixelSize: maxPixelSize)
        } else {
            image = await Task.detached(priority: .utility) {
                SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: maxPixelSize)
            }.value
        }
        guard !isAppLocked, let image else { return }
        if imageThumbnails[messageId] == nil {
            imageThumbnailOrder.append(messageId)
        }
        imageThumbnails[messageId] = image
        let cap = isSharedMediaSheetPresented ? 36 : 16
        while imageThumbnailOrder.count > cap {
            let oldest = imageThumbnailOrder.removeFirst()
            imageThumbnails.removeValue(forKey: oldest)
        }
    }

    func trimMemoryForBackground() {
        if !isSharedMediaSheetPresented {
            galleryThumbnails.removeAll(keepingCapacity: false)
        }
        while imageThumbnailOrder.count > 8 {
            let oldest = imageThumbnailOrder.removeFirst()
            imageThumbnails.removeValue(forKey: oldest)
        }
    }

    nonisolated static func deduplicateMessages(_ list: [WaMessage]) -> [WaMessage] {
        var seenIds: Set<String> = []
        var seenMediaFingerprints: Set<String> = []
        var out: [WaMessage] = []
        out.reserveCapacity(list.count)
        for msg in list {
            if !seenIds.insert(msg.id).inserted { continue }
            if let kind = msg.mediaKind, !kind.isEmpty {
                let bucket = msg.timestamp / 3000
                let fp = "\(kind)|\(msg.mediaSize)|\(msg.mediaFileName ?? "")|\(msg.isFromMe)|\(bucket)"
                if msg.mediaSize > 0, !seenMediaFingerprints.insert(fp).inserted {
                    continue
                }
            }
            out.append(msg)
        }
        return out
    }

    // MARK: - Messaging, Reply, Edit, Reaction, Delete, Media & Clipboard Paste

    func submitComposer() async {
        guard let actor = backend, let chat = selectedChat else { return }
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)

        // 1. If a pasted screenshot/image is staged, send it with optional caption
        if let imgBytes = pastedImageData {
            pastedImageData = nil
            pastedImagePreview = nil
            composerText = ""
            errorBanner = nil
            do {
                _ = try await actor.sendWhatsappMedia(
                    chatOrPhone: chat.jid,
                    fileName: "screenshot-\(Int(Date().timeIntervalSince1970)).png",
                    mimeType: "image/png",
                    bytes: imgBytes,
                    caption: text
                )
                await reloadChats()
                await loadSelectedChat(jid: chat.jid, markRead: false)
            } catch let err as KilatError {
                errorBanner = err.userFacingMessage
            } catch {
                errorBanner = error.localizedDescription
            }
            return
        }

        guard !text.isEmpty else { return }
        // Auto-expand `/shortcut` Quick Snippet when sending.
        let effectiveText: String
        if text.hasPrefix("/"), !text.contains(" ") {
            let needle = String(text.dropFirst()).lowercased()
            effectiveText = quickSnippets.first(where: { $0.shortcut.lowercased() == needle })?.body ?? text
        } else {
            effectiveText = text
        }
        errorBanner = nil

        // 2. If editing an existing own message
        if let target = editingMessage {
            editingMessage = nil
            composerText = ""
            do {
                try await actor.editWhatsappMessage(chatJid: chat.jid, messageId: target.id, newText: text)
                await loadSelectedChat(jid: chat.jid, markRead: false)
            } catch let err as KilatError {
                errorBanner = err.userFacingMessage
            } catch {
                errorBanner = error.localizedDescription
            }
            return
        }

        // 3. If replying to a quoted message
        let quote = replyingTo
        replyingTo = nil
        composerText = ""
        do {
            if let quote {
                _ = try await actor.sendWhatsappReply(
                    chatOrPhone: chat.jid,
                    bodyText: text,
                    quotedId: quote.id,
                    quotedSenderJid: quote.senderJid,
                    quotedText: quote.bodyText
                )
            } else {
                _ = try await actor.sendWhatsappText(chatOrPhone: chat.jid, bodyText: effectiveText)
            }
            await reloadChats()
            await loadSelectedChat(jid: chat.jid, markRead: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func beginReply(to message: WaMessage) {
        editingMessage = nil
        replyingTo = message
    }

    func beginEdit(_ message: WaMessage) {
        guard message.isFromMe, message.mediaKind == nil else { return }
        replyingTo = nil
        editingMessage = message
        composerText = message.bodyText
    }

    func sendReaction(to message: WaMessage, emoji: String) async {
        guard let actor = backend else { return }
        // Toggle off if the user already reacted with the exact same emoji
        let alreadyMine = message.reactions.contains(where: { $0.emoji == emoji && $0.fromMe })
        let finalEmoji = alreadyMine ? "" : emoji
        do {
            try await actor.sendWhatsappReaction(
                chatJid: message.chatJid,
                messageId: message.id,
                senderJid: message.senderJid,
                targetFromMe: message.isFromMe,
                emoji: finalEmoji
            )
            await loadSelectedChat(jid: message.chatJid, markRead: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func revokeMessage(_ message: WaMessage) async {
        guard let actor = backend, message.isFromMe else { return }
        do {
            try await actor.revokeWhatsappMessage(chatJid: message.chatJid, messageId: message.id)
            await loadSelectedChat(jid: message.chatJid, markRead: false)
            await reloadChats()
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func pasteImageFromClipboardIfPresent() -> Bool {
        guard selectedChat != nil else { return false }
        let pb = NSPasteboard.general
        if let img = NSImage(pasteboard: pb),
           let tiff = img.tiffRepresentation,
           let rep = NSBitmapImageRep(data: tiff),
           let png = rep.representation(using: .png, properties: [:]) {
            pastedImageData = png
            pastedImagePreview = SandboxedImageDecoder.decodeThumbnail(from: png, maxPixelSize: 240) ?? img
            return true
        }
        return false
    }

    func startNewDirectChat(phone: String, firstMessage: String) async -> Bool {
        guard let actor = backend else { return false }
        let target = phone.trimmingCharacters(in: .whitespacesAndNewlines)
        let body = firstMessage.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !target.isEmpty else { return false }

        isBusy = true
        errorBanner = nil
        defer { isBusy = false }
        do {
            if body.isEmpty {
                let chat = try await actor.openWhatsappChat(phoneOrJid: target)
                await reloadChats()
                selectedChatJid = chat.jid
            } else {
                let sent = try await actor.sendWhatsappText(chatOrPhone: target, bodyText: body)
                await reloadChats()
                selectedChatJid = sent.chatJid
            }
            return true
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
            return false
        } catch {
            errorBanner = error.localizedDescription
            return false
        }
    }

    // MARK: - Chat Context Menu Actions

    func togglePin(_ chat: WaChat) async {
        guard let actor = backend else { return }
        do {
            try await actor.setWhatsappChatPinned(chatJid: chat.jid, pinned: !chat.pinned)
            await reloadChats()
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func toggleArchive(_ chat: WaChat) async {
        guard let actor = backend else { return }
        do {
            try await actor.setWhatsappChatArchived(chatJid: chat.jid, archived: !chat.archived)
            await reloadChats()
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func toggleMute(_ chat: WaChat) async {
        guard let actor = backend else { return }
        do {
            try await actor.setWhatsappChatMuted(chatJid: chat.jid, muted: !chat.muted)
            await reloadChats()
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func toggleUnread(_ chat: WaChat) async {
        guard let actor = backend else { return }
        do {
            try await actor.setWhatsappChatUnread(chatJid: chat.jid, unread: chat.unreadCount == 0)
            await reloadChats()
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    // MARK: - Media Upload, Download & FTS5 Search

    func attachAndSendFile(url: URL, caption: String = "") async {
        guard let actor = backend, let chat = selectedChat else { return }
        let chatJid = chat.jid
        do {
            let (fileName, mimeType, data) = try await Task.detached(priority: .userInitiated) {
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                let attrs = try FileManager.default.attributesOfItem(atPath: url.path)
                let fileSize = (attrs[.size] as? NSNumber)?.intValue ?? 0
                if fileSize <= 0 || fileSize > 52_428_800 {
                    throw KilatError.ValidationError(detail: "Ukuran file maksimal 50 MB.")
                }
                let bytes = try Data(contentsOf: url)
                let name = url.lastPathComponent
                let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType
                    ?? "application/octet-stream"
                return (name, mime, bytes)
            }.value

            _ = try await actor.sendWhatsappMedia(
                chatOrPhone: chatJid,
                fileName: fileName,
                mimeType: mimeType,
                bytes: data,
                caption: caption
            )
            await reloadChats()
            await loadSelectedChat(jid: chatJid, markRead: false)
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = "Gagal mengirim lampiran: \(error.localizedDescription)"
        }
    }

    func saveMediaToDisk(message: WaMessage) async {
        guard let actor = backend, message.mediaKind != nil else { return }
        do {
            let bytes = try await actor.downloadWhatsappMedia(chatJid: message.chatJid, messageId: message.id)
            let panel = NSSavePanel()
            panel.nameFieldStringValue = message.mediaFileName ?? "lampiran.bin"
            panel.canCreateDirectories = true
            panel.title = "Simpan Media WhatsApp"
            if panel.runModal() == .OK, let dest = panel.url {
                try await Task.detached(priority: .userInitiated) {
                    try bytes.write(to: dest, options: .atomic)
                }.value
                infoToast = "Tersimpan: \(dest.lastPathComponent)"
            }
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    private static func inferredExtension(for mime: String?, kind: String?) -> String {
        let m = (mime ?? "").lowercased()
        if m.contains("pdf") { return "pdf" }
        if m.contains("wordprocessingml") { return "docx" }
        if m.contains("msword") { return "doc" }
        if m.contains("spreadsheetml") { return "xlsx" }
        if m.contains("presentationml") { return "pptx" }
        if m.contains("zip") { return "zip" }
        if m.contains("png") { return "png" }
        if m.contains("jpeg") || m.contains("jpg") { return "jpg" }
        if m.contains("webp") { return "webp" }
        if m.contains("mp4") { return "mp4" }
        if m.contains("quicktime") { return "mov" }
        if m.contains("ogg") || m.contains("opus") { return "ogg" }
        if m.contains("mpeg") || m.contains("mp3") { return "mp3" }
        if m.contains("audio/mp4") || m.contains("m4a") { return "m4a" }
        if m.contains("text/plain") { return "txt" }
        switch (kind ?? "").lowercased() {
        case "image": return "jpg"
        case "sticker": return "webp"
        case "video", "ptv": return "mp4"
        case "audio", "ptt": return "ogg"
        default: return "bin"
        }
    }

    func openMediaInDefaultApp(message: WaMessage) async {
        guard let actor = backend, message.mediaKind != nil, !isAppLocked else { return }
        galleryErrorText = nil
        do {
            let bytes = try await actor.downloadWhatsappMedia(chatJid: message.chatJid, messageId: message.id)
            guard !bytes.isEmpty else {
                let msg = "File tidak tersedia di server WhatsApp atau kosong."
                errorBanner = msg
                galleryErrorText = msg
                return
            }
            let ext = Self.inferredExtension(for: message.mediaMime, kind: message.mediaKind)
            var rawName = (message.mediaFileName ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .replacingOccurrences(of: "/", with: "_")
                .replacingOccurrences(of: ":", with: "_")
            if rawName.isEmpty {
                rawName = "kilat-media.\(ext)"
            } else if !(rawName as NSString).pathExtension.isEmpty == false {
                rawName = "\(rawName).\(ext)"
            }
            let dir = FileManager.default.temporaryDirectory.appendingPathComponent("kilat-open", isDirectory: true)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let dest = dir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(rawName)")
            try await Task.detached(priority: .userInitiated) {
                try bytes.write(to: dest, options: .atomic)
                try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: dest.path)
            }.value
            if !NSWorkspace.shared.open(dest) {
                NSWorkspace.shared.activateFileViewerSelecting([dest])
            }
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
            galleryErrorText = err.userFacingMessage
        } catch {
            let msg = "Gagal membuka file: \(error.localizedDescription)"
            errorBanner = msg
            galleryErrorText = msg
        }
    }

    func openSharedMediaItem(_ msg: WaMessage) async {
        let kind = msg.mediaKind ?? ""
        let isVideo = kind == "video" || kind == "ptv"
        galleryErrorText = nil
        if isSharedMediaSheetPresented {
            if isVideo {
                closeSharedMediaGallery()
                try? await Task.sleep(nanoseconds: 180_000_000)
                await openInAppVideoPlayer(for: msg)
                return
            }
            // Show instant inline lightbox overlay inside the gallery sheet (no sheet collision!)
            galleryPreviewMessage = msg
            galleryPreviewImage = galleryThumbnails[msg.id] ?? imageThumbnails[msg.id]
            galleryPreviewLoading = true
            defer { galleryPreviewLoading = false }
            guard let actor = backend, !isAppLocked else { return }
            do {
                let data = try await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id)
                let full = await Task.detached(priority: .userInitiated) {
                    SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: 1600)
                }.value
                if let full {
                    galleryPreviewImage = full
                } else if galleryPreviewImage == nil {
                    galleryErrorText = "Format gambar tidak dapat ditampilkan."
                }
            } catch let err as KilatError {
                galleryErrorText = err.userFacingMessage
            } catch {
                galleryErrorText = "Gagal memuat gambar: \(error.localizedDescription)"
            }
        } else {
            if isVideo {
                await openInAppVideoPlayer(for: msg)
            } else if let chat = selectedChat {
                let seedThumb = galleryThumbnails[msg.id] ?? imageThumbnails[msg.id]
                openSharedMediaGallery(for: chat)
                if let seedThumb {
                    galleryThumbnails[msg.id] = seedThumb
                }
                await openSharedMediaItem(msg)
            } else {
                await openImageLightbox(for: msg)
            }
        }
    }

    func loadGalleryThumbnailIfNeeded(for msg: WaMessage, maxPixelSize: Int = 240) async {
        let kind = msg.mediaKind ?? ""
        guard !isAppLocked,
              kind == "image" || kind == "sticker" || kind == "video" || kind == "ptv" else { return }
        if galleryThumbnails[msg.id] != nil { return }
        if let cached = imageThumbnails[msg.id] {
            galleryThumbnails[msg.id] = cached
            return
        }
        guard !inFlightGalleryThumbnails.contains(msg.id) else { return }
        inFlightGalleryThumbnails.insert(msg.id)
        defer { inFlightGalleryThumbnails.remove(msg.id) }

        let dir = dataDirectoryPath
        let mid = msg.id
        // 1. Instant (<1 ms) SSD thumb cache hit — zero network, zero video decoding!
        let diskHit: NSImage? = await Task.detached(priority: .userInitiated) {
            ThumbDiskCache.load(dataDir: dir, messageId: mid)
        }.value
        if let diskHit, !Task.isCancelled, !isAppLocked {
            galleryThumbnails[mid] = diskHit
            return
        }

        // 2. Concurrent download + fast hardware ImageIO / keyframe video poster decode
        guard let actor = backend, !Task.isCancelled else { return }
        guard let data = try? await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: mid),
              !Task.isCancelled else { return }
        let isVideo = kind == "video" || kind == "ptv"
        let image: NSImage?
        if isVideo {
            image = await SandboxedImageDecoder.decodeVideoPoster(from: data, maxPixelSize: maxPixelSize)
        } else {
            image = await Task.detached(priority: .userInitiated) {
                SandboxedImageDecoder.decodeThumbnail(from: data, maxPixelSize: maxPixelSize)
            }.value
        }
        guard !Task.isCancelled, !isAppLocked, let image else { return }
        galleryThumbnails[mid] = image
        // Save tiny ~6 KB JPEG to local disk cache asynchronously for instant future scroll-back
        Task.detached(priority: .utility) {
            ThumbDiskCache.save(image, dataDir: dir, messageId: mid)
        }
    }

    func releaseGalleryThumbnail(for messageId: String) {
        galleryThumbnails.removeValue(forKey: messageId)
    }

    nonisolated private static func splitSharedMedia(_ list: [WaMessage]) -> ([WaMessage], [WaMessage], [SharedLinkEntry]) {
        let dedup = deduplicateMessages(list)
        var visuals: [WaMessage] = []
        var docs: [WaMessage] = []
        var links: [SharedLinkEntry] = []
        let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)
        for msg in dedup {
            let k = msg.mediaKind ?? ""
            if k == "image" || k == "video" || k == "ptv" || k == "sticker" {
                visuals.append(msg)
            } else if !k.isEmpty {
                docs.append(msg)
            }
            let text = msg.bodyText
            if (text.contains("http://") || text.contains("https://")), let detector {
                let range = NSRange(text.startIndex..<text.endIndex, in: text)
                for match in detector.matches(in: text, options: [], range: range) {
                    guard let url = match.url else { continue }
                    let str = url.absoluteString
                    links.append(SharedLinkEntry(
                        id: "\(msg.id)-\(match.range.location)",
                        urlString: str,
                        host: url.host ?? str,
                        senderName: msg.isFromMe ? "Anda" : msg.senderName,
                        timestamp: msg.timestamp
                    ))
                }
            }
        }
        return (visuals, docs, links)
    }

    func openSharedMediaGallery(for chat: WaChat) {
        galleryErrorText = nil
        galleryPreviewImage = nil
        galleryPreviewMessage = nil
        galleryThumbnails.removeAll(keepingCapacity: false)
        inFlightGalleryThumbnails.removeAll()
        sharedMediaTab = "media"
        sharedMediaQuery = ""
        let initialSeed = Array(messages.reversed())
        let (v0, d0, l0) = Self.splitSharedMedia(initialSeed)
        sharedMediaHistory = initialSeed
        sharedMediaVisuals = v0
        sharedMediaDocs = d0
        sharedMediaLinks = l0
        isLoadingSharedMedia = true
        isSharedMediaSheetPresented = true
        SharedMediaSheetController.shared.present(vm: self, title: chat.title)
        let jid = chat.jid
        Task {
            defer { isLoadingSharedMedia = false }
            guard let actor = backend, !isAppLocked else { return }
            if let fetched = try? await actor.listWhatsappMessages(chatJid: jid, limit: 500) {
                let rev = Array(fetched.reversed())
                let (v, d, l) = await Task.detached(priority: .userInitiated) {
                    Self.splitSharedMedia(rev)
                }.value
                guard self.isSharedMediaSheetPresented else { return }
                self.sharedMediaHistory = rev
                self.sharedMediaVisuals = v
                self.sharedMediaDocs = d
                self.sharedMediaLinks = l
            }
        }
    }

    func closeSharedMediaGallery() {
        isSharedMediaSheetPresented = false
        SharedMediaSheetController.shared.dismissIfPresented()
        sharedMediaHistory = []
        sharedMediaVisuals = []
        sharedMediaDocs = []
        sharedMediaLinks = []
        sharedMediaQuery = ""
        galleryThumbnails.removeAll(keepingCapacity: false)
        inFlightGalleryThumbnails.removeAll()
        galleryPreviewImage = nil
        galleryPreviewMessage = nil
        galleryErrorText = nil
    }

    func refreshGDriveAndCacheStatus() async {
        guard let actor = backend else { return }
        let st = await actor.getGDriveStatus()
        let mc = await actor.getMediaCacheStats()
        gdriveStatus = st
        mediaCacheStats = mc
        if gdriveClientIdDraft.isEmpty && !st.clientId.isEmpty {
            gdriveClientIdDraft = st.clientId
        }
    }

    func connectGDrive() async {
        guard let actor = backend else { return }
        let cid = gdriveClientIdDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cid.isEmpty else {
            backupStatusMessage = "Masukkan Google OAuth Client ID terlebih dahulu."
            return
        }
        isGDriveBusy = true
        backupStatusMessage = "Membuka login Google di browser..."
        defer { isGDriveBusy = false }
        do {
            try await actor.configureGDriveOAuth(clientId: cid, clientSecret: gdriveClientSecretDraft)
            gdriveStatus = try await actor.connectGDriveOAuth()
            backupStatusMessage = "Terhubung ke Google Drive (\(gdriveStatus.accountEmail.isEmpty ? "aktif" : gdriveStatus.accountEmail))."
        } catch let err as KilatError {
            backupStatusMessage = err.userFacingMessage
        } catch {
            backupStatusMessage = error.localizedDescription
        }
    }

    func disconnectGDrive() async {
        guard let actor = backend else { return }
        do {
            try await actor.disconnectGDrive()
            gdriveStatus = await actor.getGDriveStatus()
            backupStatusMessage = "Tautan Google Drive diputuskan."
        } catch {
            backupStatusMessage = error.localizedDescription
        }
    }

    func backupToGDrive() async {
        guard let actor = backend else { return }
        guard backupPassword.count >= 6 else {
            backupStatusMessage = "Password backup minimal 6 karakter."
            return
        }
        isGDriveBusy = true
        backupStatusMessage = "Mengenkripsi & mengunggah ke Google Drive..."
        defer { isGDriveBusy = false }
        do {
            gdriveStatus = try await actor.backupToGDrive(password: backupPassword)
            backupStatusMessage = "Backup E2EE berhasil diunggah ke Google Drive (\(KilatTheme.formatByteCount(Int64(gdriveStatus.lastBackupSize))))."
        } catch let err as KilatError {
            backupStatusMessage = err.userFacingMessage
        } catch {
            backupStatusMessage = error.localizedDescription
        }
    }

    func restoreFromGDrive() async {
        guard let actor = backend else { return }
        guard backupPassword.count >= 6 else {
            backupStatusMessage = "Masukkan password backup (min. 6 karakter)."
            return
        }
        isGDriveBusy = true
        backupStatusMessage = "Mengunduh & mendekripsi dari Google Drive..."
        defer { isGDriveBusy = false }
        do {
            backupStatusMessage = try await actor.restoreFromGDrive(password: backupPassword)
        } catch let err as KilatError {
            backupStatusMessage = err.userFacingMessage
        } catch {
            backupStatusMessage = error.localizedDescription
        }
    }

    func clearEncryptedMediaCache() async {
        guard let actor = backend else { return }
        try? await actor.clearMediaCache()
        mediaCacheStats = await actor.getMediaCacheStats()
        backupStatusMessage = "Cache media terenkripsi lokal dibersihkan."
    }

    func runGlobalFtsSearch(_ query: String) async {
        guard let actor = backend, !isAppLocked else { return }
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            globalSearchHits = []
            return
        }
        do {
            globalSearchHits = try await actor.searchWhatsappMessages(query: trimmed, limit: 35)
        } catch {
            globalSearchHits = []
        }
    }

    var totalUnreadCount: Int64 {
        chats
            .filter { !$0.archived && !$0.muted }
            .reduce(Int64(0)) { $0 + max(0, $1.unreadCount) }
    }

    var activeIncomingCallBanner: (id: String, caller: String, isVideo: Bool)? {
        guard !callManager.isInCall,
              let cid = waSnapshot.incomingCallId,
              let caller = waSnapshot.incomingCallFrom,
              cid != dismissedCallId else {
            return nil
        }
        return (cid, caller, waSnapshot.incomingCallIsVideo)
    }

    func refreshIncomingCallTrustIfNeeded() async {
        guard let actor = backend,
              let callerTarget = waSnapshot.incomingCallJid ?? waSnapshot.incomingCallFrom else {
            incomingCallTrust = nil
            callManager.stopTones()
            return
        }
        callManager.startIncomingRingtone()
        let report = await actor.evaluateCallerTrust(chatJid: callerTarget)
        incomingCallTrust = report
        trustReportsByChat[callerTarget] = report
    }

    func openInnerCircleSheet(for chat: WaChat) {
        shieldTargetJid = chat.jid
        let existing = trustReportsByChat[chat.jid]
        draftSafeWordHint = existing?.safeWordHint ?? ""
        draftBackupJid = existing?.backupJid ?? ""
        isInnerCircleSheetPresented = true
    }

    func saveInnerCircleEntry() async {
        guard let actor = backend, !shieldTargetJid.isEmpty else { return }
        do {
            try await actor.setInnerCircle(
                chatJid: shieldTargetJid,
                safeWordHint: draftSafeWordHint,
                backupJid: draftBackupJid
            )
            trustReportsByChat[shieldTargetJid] = await actor.evaluateCallerTrust(chatJid: shieldTargetJid)
            isInnerCircleSheetPresented = false
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func removeInnerCircleEntry() async {
        guard let actor = backend, !shieldTargetJid.isEmpty else { return }
        try? await actor.removeInnerCircle(chatJid: shieldTargetJid)
        trustReportsByChat[shieldTargetJid] = await actor.evaluateCallerTrust(chatJid: shieldTargetJid)
        isInnerCircleSheetPresented = false
    }

    func openWatchlistSheet(for chat: WaChat) {
        shieldTargetJid = chat.jid
        draftWatchlistNote = trustReportsByChat[chat.jid]?.watchlistNote ?? ""
        isWatchlistSheetPresented = true
    }

    func confirmFlagWatchlist() async {
        guard let actor = backend, !shieldTargetJid.isEmpty else { return }
        do {
            try await actor.flagWatchlist(chatJid: shieldTargetJid, note: draftWatchlistNote)
            trustReportsByChat[shieldTargetJid] = await actor.evaluateCallerTrust(chatJid: shieldTargetJid)
            if incomingCallTrust?.chatJid == trustReportsByChat[shieldTargetJid]?.chatJid {
                incomingCallTrust = trustReportsByChat[shieldTargetJid]
            }
            isWatchlistSheetPresented = false
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func removeFromWatchlist(chatJid: String) async {
        guard let actor = backend else { return }
        try? await actor.removeWatchlist(chatJid: chatJid)
        trustReportsByChat[chatJid] = await actor.evaluateCallerTrust(chatJid: chatJid)
    }

    func openPingCircleSheet(defaultText: String? = nil) {
        if let defaultText, !defaultText.isEmpty {
            draftPingText = defaultText
        } else {
            draftPingText = "Ada telepon/pesan darurat yang menyebut kamu. Posisi kamu aman?"
        }
        isPingCircleSheetPresented = true
    }

    func sendVerificationPing(to chat: WaChat) async {
        guard let actor = backend else { return }
        let text = draftPingText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        do {
            _ = try await actor.sendWhatsappText(chatOrPhone: chat.jid, bodyText: text)
            isPingCircleSheetPresented = false
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func sendQuickVerifyReplyForIncomingCall() async {
        guard let actor = backend, let caller = waSnapshot.incomingCallJid ?? waSnapshot.incomingCallFrom else { return }
        callManager.stopTones()
        dismissedCallId = waSnapshot.incomingCallId
        await actor.rejectWhatsappCall()
        let verifyMsg = "Sebentar, saya verifikasi dulu ya. Tolong sebutkan nama lengkap, hubungan dengan saya, dan lokasi kejadian saat ini."
        _ = try? await actor.sendWhatsappText(chatOrPhone: caller, bodyText: verifyMsg)
    }

    func openVault(tab: String = "deleted") {
        vaultActiveTab = tab
        isVaultSheetPresented = true
    }

    func openVaultMedia(_ item: VaultItem) async {
        guard let mk = item.mediaKind else { return }
        let msg = WaMessage(
            id: item.messageId,
            chatJid: item.chatJid,
            senderJid: "",
            senderName: item.senderName,
            isFromMe: false,
            bodyText: item.originalText.isEmpty ? item.currentText : item.originalText,
            timestamp: item.timestamp,
            status: "received",
            mediaKind: mk,
            mediaMime: nil,
            mediaFileName: item.mediaFileName,
            mediaSize: 0,
            quotedId: nil,
            quotedSender: nil,
            quotedText: nil,
            reactions: [],
            isEdited: false,
            deletedOriginalBody: item.originalText
        )
        isVaultSheetPresented = false
        try? await Task.sleep(nanoseconds: 180_000_000)
        if mk == "video" || mk == "ptv" {
            await openInAppVideoPlayer(for: msg)
        } else if mk == "image" || mk == "sticker" {
            await openImageLightbox(for: msg)
        } else {
            await openMediaInDefaultApp(message: msg)
        }
    }

    func authenticateVaultAccess() async {
        let ctx = LAContext()
        var error: NSError?
        guard ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &error) else {
            isVaultUnlocked = true
            await reloadVaultItems()
            return
        }
        do {
            let ok = try await ctx.evaluatePolicy(
                .deviceOwnerAuthentication,
                localizedReason: "Buka Safe Vault & Cyber Dossier di Kilat"
            )
            if ok {
                isVaultUnlocked = true
                if vaultActiveTab == "dossier" {
                    await reloadActiveDossier()
                } else {
                    await reloadVaultItems()
                }
            }
        } catch {
            isVaultUnlocked = false
        }
    }

    func reloadVaultItems() async {
        guard let actor = backend else { return }
        let filter = vaultActiveTab == "dossier" ? "all" : vaultActiveTab
        vaultItems = await actor.listVaultItems(filter: filter, query: vaultSearchQuery)
    }

    func reloadActiveDossier() async {
        guard let actor = backend, let jid = selectedChatJid else {
            activeSenderDossier = nil
            return
        }
        activeSenderDossier = await actor.getSenderDossier(chatJid: jid)
    }

    func openSaveEvidenceSheet(for msg: WaMessage) {
        evidenceTargetChatJid = msg.chatJid
        evidenceTargetMessageId = msg.id
        draftEvidenceTag = "Penting"
        draftEvidenceNote = ""
        isSaveEvidenceSheetPresented = true
    }

    func confirmSaveEvidence() async {
        guard let actor = backend, !evidenceTargetMessageId.isEmpty else { return }
        do {
            try await actor.saveEvidenceItem(
                chatJid: evidenceTargetChatJid,
                messageId: evidenceTargetMessageId,
                tag: draftEvidenceTag,
                note: draftEvidenceNote
            )
            isSaveEvidenceSheetPresented = false
            infoToast = "Tersimpan ke Brankas Bukti."
            if isVaultUnlocked {
                await reloadVaultItems()
            }
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func removeEvidence(_ item: VaultItem) async {
        guard let actor = backend else { return }
        try? await actor.removeEvidenceItem(chatJid: item.chatJid, messageId: item.messageId)
        await reloadVaultItems()
    }

    func openEditHistory(for msg: WaMessage) async {
        guard let actor = backend else { return }
        activeEditRevisions = await actor.listMessageRevisions(chatJid: msg.chatJid, messageId: msg.id)
        isEditHistorySheetPresented = true
    }

    func openLinkXRay(url: String) async {
        guard let actor = backend else { return }
        activeLinkXRay = await actor.inspectUrlOffline(url)
    }

    func checkLinkRedirectOptIn() async {
        guard let actor = backend, let current = activeLinkXRay, !isCheckingRedirect else { return }
        isCheckingRedirect = true
        defer { isCheckingRedirect = false }
        activeLinkXRay = await actor.resolveUrlRedirectOptIn(current.rawUrl)
    }

    func openAttachmentXRay(for msg: WaMessage) async {
        guard let actor = backend else { return }
        do {
            let bytes = try await actor.downloadWhatsappMedia(chatJid: msg.chatJid, messageId: msg.id)
            let name = msg.mediaFileName ?? "lampiran.bin"
            activeAttachmentXRay = await actor.inspectAttachmentOffline(fileName: name, bytes: bytes)
        } catch {
            errorBanner = "Gagal membaca file untuk X-Ray: \(error.localizedDescription)"
        }
    }

    func runVaultPruneNow() async {
        guard let actor = backend else { return }
        guard vaultRetentionDays > 0 else {
            infoToast = "Retensi disetel ke Selamanya (tidak ada yang dihapus)."
            return
        }
        let pruned = await actor.pruneVaultOlderThan(days: Int64(vaultRetentionDays))
        infoToast = "Membersihkan \(pruned) catatan riwayat lama."
    }

    func exportVaultReportToFile() {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [.plainText]
        panel.nameFieldStringValue = "kilat-vault-report.txt"
        guard panel.runModal() == .OK, let url = panel.url else { return }

        var lines: [String] = ["KILAT SAFE VAULT REPORT", "=======================", ""]
        for item in vaultItems {
            lines.append("[\(item.tag.uppercased())] \(item.chatTitle) (\(item.senderName)) - \(VaultViewerSheet.formatShortTs(item.timestamp))")
            if let mk = item.mediaKind {
                lines.append("Media: \(item.mediaFileName ?? mk)")
            }
            if item.kind == "edited" {
                lines.append("Sebelum: \(item.originalText)")
                lines.append("Sesudah: \(item.currentText)")
            } else {
                lines.append("Isi: \(item.originalText.isEmpty ? item.currentText : item.originalText)")
            }
            if !item.note.isEmpty {
                lines.append("Catatan: \(item.note)")
            }
            lines.append("")
        }
        do {
            try lines.joined(separator: "\n").write(to: url, atomically: true, encoding: .utf8)
            infoToast = "Laporan Vault diekspor."
        } catch {
            errorBanner = "Gagal mengekspor laporan: \(error.localizedDescription)"
        }
    }

    static func extractFirstUrl(from text: String) -> String? {
        for token in text.split(whereSeparator: { $0.isWhitespace }) {
            let trimmed = String(token).trimmingCharacters(in: CharacterSet(charactersIn: "()[]<>,;\"'"))
            let lower = trimmed.lowercased()
            if lower.hasPrefix("https://") || lower.hasPrefix("http://") {
                return trimmed.trimmingCharacters(in: CharacterSet(charactersIn: "."))
            }
        }
        return nil
    }

    var isFocusShieldActiveNow: Bool {
        guard focusModeEnabled else { return false }
        let hour = Calendar.current.component(.hour, from: Date())
        if focusStartHour == focusEndHour { return true }
        if focusStartHour < focusEndHour {
            return hour >= focusStartHour && hour < focusEndHour
        }
        return hour >= focusStartHour || hour < focusEndHour
    }

    func focusMainWindow() {
        NSApp.activate(ignoringOtherApps: true)
        for win in NSApplication.shared.windows where win.title == "Kilat" || win.canBecomeMain {
            win.makeKeyAndOrderFront(nil)
            break
        }
    }

    func exportEncryptedBackup() {
        backend?.checkpointStorageSync()
        let dir = URL(fileURLWithPath: dataDirectoryPath, isDirectory: true)
        let dbNames = ["wa_messages.db", "wa_signal.db"]
        var files: [String: Data] = [:]
        for name in dbNames {
            let url = dir.appendingPathComponent(name)
            if let data = try? Data(contentsOf: url) {
                files[name] = data
            }
        }
        guard !files.isEmpty else {
            backupStatusMessage = "Tidak ada database lokal yang ditemukan untuk dibackup."
            return
        }
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "kilatbackup") ?? .data]
        panel.nameFieldStringValue = "kilat-backup.kilatbackup"
        guard panel.runModal() == .OK, let dest = panel.url else { return }
        do {
            let payload = BackupPayload(createdAtMs: Int64(Date().timeIntervalSince1970 * 1000), files: files)
            let raw = try JSONEncoder().encode(payload)
            let encrypted = try KilatBackupCrypto.encrypt(payload: raw, password: backupPassword)
            try encrypted.write(to: dest, options: .atomic)
            backupStatusMessage = "Backup terenkripsi berhasil disimpan (\(KilatTheme.formatByteCount(Int64(encrypted.count))))."
            backupPassword = ""
        } catch {
            backupStatusMessage = "Gagal backup: \(error.localizedDescription)"
        }
    }

    func restoreEncryptedBackup() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let src = panel.url else { return }
        do {
            let archive = try Data(contentsOf: src)
            let raw = try KilatBackupCrypto.decrypt(archive: archive, password: backupPassword)
            let payload = try JSONDecoder().decode(BackupPayload.self, from: raw)
            let dir = URL(fileURLWithPath: dataDirectoryPath, isDirectory: true)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            for (name, data) in payload.files where name == "wa_messages.db" || name == "wa_signal.db" {
                try data.write(to: dir.appendingPathComponent(name), options: .atomic)
            }
            backupStatusMessage = "Backup dipulihkan (\(payload.files.count) file). Tutup dan buka ulang Kilat untuk memuat data."
            backupPassword = ""
        } catch {
            backupStatusMessage = "Gagal memulihkan: \(error.localizedDescription)"
        }
    }

    func addSnippet() {
        let sc = newSnippetShortcut
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            .lowercased()
        let body = newSnippetBody.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sc.isEmpty, !body.isEmpty else { return }
        let title = newSnippetTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        quickSnippets.removeAll { $0.shortcut.lowercased() == sc }
        quickSnippets.append(QuickSnippet(shortcut: sc, title: title.isEmpty ? sc : title, body: body))
        QuickSnippetsStore.save(quickSnippets)
        newSnippetShortcut = ""
        newSnippetTitle = ""
        newSnippetBody = ""
    }

    func deleteSnippet(_ s: QuickSnippet) {
        quickSnippets.removeAll { $0.id == s.id }
        QuickSnippetsStore.save(quickSnippets)
    }

    func insertSnippet(_ s: QuickSnippet) {
        composerText = s.body
    }

    var matchingComposerSnippets: [QuickSnippet] {
        guard composerText.hasPrefix("/"), !composerText.contains("\n") else { return [] }
        let q = String(composerText.dropFirst()).lowercased()
        if q.isEmpty { return Array(quickSnippets.prefix(5)) }
        return Array(quickSnippets.filter {
            $0.shortcut.lowercased().contains(q) || $0.title.lowercased().contains(q)
        }.prefix(5))
    }

    func pickFileForConversion() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        converterSourceURL = url
        let supported = OfflineFileConverter.supportedTargets(for: url)
        if !supported.contains(converterTargetFormat), let first = supported.first {
            converterTargetFormat = first
        }
        converterStatusMessage = "Siap dikonversi ke \(converterTargetFormat.rawValue)."
    }

    func runFileConversion(sendToChat: Bool) {
        guard let src = converterSourceURL, !isConvertingFile else { return }
        let target = converterTargetFormat
        let quality = converterQuality
        isConvertingFile = true
        converterStatusMessage = "Mengonversi offline..."
        Task {
            defer { self.isConvertingFile = false }
            do {
                let result = try await OfflineFileConverter.convert(sourceURL: src, to: target, jpegQuality: quality)
                if sendToChat {
                    guard let actor = backend, let chat = selectedChat else { return }
                    _ = try await actor.sendWhatsappMedia(
                        chatOrPhone: chat.jid,
                        fileName: result.fileName,
                        mimeType: result.mimeType,
                        bytes: result.data,
                        caption: ""
                    )
                    converterStatusMessage = "Terkirim: \(result.fileName) (\(KilatTheme.formatByteCount(Int64(result.data.count))))."
                    await reloadChats()
                    await loadSelectedChat(jid: chat.jid, markRead: false)
                } else {
                    let panel = NSSavePanel()
                    panel.nameFieldStringValue = result.fileName
                    if panel.runModal() == .OK, let dest = panel.url {
                        try result.data.write(to: dest, options: .atomic)
                        converterStatusMessage = "Tersimpan: \(dest.lastPathComponent) (\(KilatTheme.formatByteCount(Int64(result.data.count))))."
                    } else {
                        converterStatusMessage = "Dibatalkan."
                    }
                }
            } catch {
                converterStatusMessage = "Gagal konversi: \(error.localizedDescription)"
            }
        }
    }

    func runOcrSearch() {
        ocrSearchResults = ocrIndex.search(ocrSearchQuery)
    }

    func openTitleEditor(for chat: WaChat) {
        titleTargetJid = chat.jid
        titleTargetName = chat.title
        if let existing = contactTitles[chat.jid] {
            draftContactTitle = existing.title
            draftTitleColorKey = existing.colorKey
            draftTitleIconName = existing.iconName
        } else {
            draftContactTitle = ""
            draftTitleColorKey = "blue"
            draftTitleIconName = "tag.fill"
        }
        isTitleEditorPresented = true
    }

    func saveContactTitle() {
        let clean = draftContactTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !titleTargetJid.isEmpty, !clean.isEmpty else { return }
        contactTitles[titleTargetJid] = ContactTitleTag(
            title: clean,
            colorKey: draftTitleColorKey,
            iconName: draftTitleIconName
        )
        ContactTitleStore.save(contactTitles)
        isTitleEditorPresented = false
    }

    func removeContactTitle() {
        guard !titleTargetJid.isEmpty else { return }
        contactTitles.removeValue(forKey: titleTargetJid)
        ContactTitleStore.save(contactTitles)
        isTitleEditorPresented = false
    }

    func sendMoodUpdate(icon: String, text: String, hours: Int) async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        let msg = KilatTogetherProtocol.encodeMood(icon: icon, text: text, hours: hours)
        var d = togetherDataByChat[jid] ?? KilatTogetherData()
        let exp = Int64(Date().timeIntervalSince1970 * 1000) + Int64(hours) * 3_600_000
        d.mood = KilatMood(iconName: icon, text: text, expiresAtMs: exp)
        togetherDataByChat[jid] = d
        KilatTogetherStore.save(togetherDataByChat)
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: msg)
        infoToast = "Mood diperbarui."
    }

    func addCountdownEvent() async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        let title = draftEventTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else { return }
        let fmt = DateFormatter()
        fmt.dateFormat = "yyyy-MM-dd"
        let ds = fmt.string(from: draftEventDate)
        var d = togetherDataByChat[jid] ?? KilatTogetherData()
        d.events.append(KilatCountdownEvent(title: title, dateString: ds))
        togetherDataByChat[jid] = d
        KilatTogetherStore.save(togetherDataByChat)
        draftEventTitle = ""
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: KilatTogetherProtocol.encodeEvent(title: title, dateString: ds))
    }

    func addBucketItem() async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        let clean = draftBucketText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        let item = KilatBucketItem(text: clean, done: false)
        var d = togetherDataByChat[jid] ?? KilatTogetherData()
        d.bucketList.append(item)
        togetherDataByChat[jid] = d
        KilatTogetherStore.save(togetherDataByChat)
        draftBucketText = ""
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: KilatTogetherProtocol.encodeBucketAdd(id: item.id, text: item.text))
    }

    func toggleBucketItem(_ item: KilatBucketItem) async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        var d = togetherDataByChat[jid] ?? KilatTogetherData()
        guard let idx = d.bucketList.firstIndex(where: { $0.id == item.id }) else { return }
        let next = !d.bucketList[idx].done
        d.bucketList[idx].done = next
        togetherDataByChat[jid] = d
        KilatTogetherStore.save(togetherDataByChat)
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: KilatTogetherProtocol.encodeBucketToggle(id: item.id, done: next))
    }

    func sendGentlePing() async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: KilatTogetherProtocol.encodePing())
        infoToast = "Ping terkirim."
    }

    func sendSnapRequest() async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        _ = try? await actor.sendWhatsappText(chatOrPhone: jid, bodyText: KilatTogetherProtocol.encodeSnapRequest())
        isTogetherSheetPresented = false
        infoToast = "Permintaan Live Snap terkirim."
    }

    func sendLiveSnapPhoto(jpegData: Data) async {
        guard let actor = backend, let jid = selectedChatJid else { return }
        isLiveSnapSheetPresented = false
        do {
            _ = try await actor.sendWhatsappMedia(
                chatOrPhone: jid,
                fileName: "kilat-snap-\(Int(Date().timeIntervalSince1970)).jpg",
                mimeType: "image/jpeg",
                bytes: jpegData,
                caption: "Live Snap"
            )
            await loadSelectedChat(jid: jid, markRead: false)
        } catch {
            errorBanner = "Gagal mengirim Live Snap: \(error.localizedDescription)"
        }
    }

    func applyKilatTogetherTokens(chatJid: String, from messages: [WaMessage]) {
        var d = togetherDataByChat[chatJid] ?? KilatTogetherData()
        var changed = false
        for msg in messages {
            let b = msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
            guard b.hasPrefix("[KILAT:") && b.hasSuffix("]") else { continue }
            let inner = String(b.dropFirst(7).dropLast(1))
            let parts = inner.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
            guard let kind = parts.first else { continue }
            switch kind {
            case "MOOD":
                if parts.count >= 4, let exp = Int64(parts[3]) {
                    let mood = KilatMood(iconName: parts[1], text: parts[2], expiresAtMs: exp)
                    if !mood.isExpired && d.mood != mood {
                        d.mood = mood
                        changed = true
                    }
                }
            case "EVENT":
                if parts.count >= 3, !d.events.contains(where: { $0.title == parts[1] && $0.dateString == parts[2] }) {
                    d.events.append(KilatCountdownEvent(title: parts[1], dateString: parts[2]))
                    changed = true
                }
            case "BUCKET":
                if parts.count >= 4 && parts[1] == "ADD" {
                    if !d.bucketList.contains(where: { $0.id == parts[2] }) {
                        d.bucketList.append(KilatBucketItem(id: parts[2], text: parts[3], done: false))
                        changed = true
                    }
                } else if parts.count >= 4 && parts[1] == "DONE" {
                    if let idx = d.bucketList.firstIndex(where: { $0.id == parts[2] }) {
                        let flag = parts[3] == "1"
                        if d.bucketList[idx].done != flag {
                            d.bucketList[idx].done = flag
                            changed = true
                        }
                    }
                }
            case "PING":
                if !msg.isFromMe, msg.id == messages.last?.id {
                    gentlePingBannerText = "Ping lembut dari \(msg.senderName.isEmpty ? "Pasangan" : msg.senderName)"
                }
            case "THEME":
                if parts.count >= 2, let parsed = ChatBubbleTheme(rawValue: parts[1]) {
                    if lastSyncedThemeMsgIdByChat[chatJid] != msg.id {
                        lastSyncedThemeMsgIdByChat[chatJid] = msg.id
                        if chatThemesByJid[chatJid] != parsed.rawValue {
                            chatThemesByJid[chatJid] = parsed.rawValue
                            UserDefaults.standard.set(chatThemesByJid, forKey: "kilat.chatThemes.v1")
                        }
                    }
                }
            default:
                break
            }
        }
        if changed {
            togetherDataByChat[chatJid] = d
            KilatTogetherStore.save(togetherDataByChat)
        }
        if let lastNobar = messages.last(where: { $0.bodyText.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("[KILAT:NOBAR|REACT|") }) {
            let b = lastNobar.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
            let inner = String(b.dropFirst(7).dropLast(1))
            let parts = inner.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
            if !lastNobar.isFromMe, parts.count > 2, lastNobar.id != lastAppliedNobarReactionId {
                lastAppliedNobarReactionId = lastNobar.id
                callManager.pushFloatingReaction(parts[2])
            }
        }
    }

    private var lastAppliedNobarReactionId: String = ""

    func toggleCallScreenShare() async {
        guard let actor = backend, callManager.isInCall else { return }
        if callManager.isScreenSharing {
            // Stop screen sharing and turn video off cleanly
            do {
                try await actor.setWhatsappCallVideoEnabled(false)
                callManager.stopVideo()
            } catch let err as KilatError {
                errorBanner = err.userFacingMessage
            } catch {
                errorBanner = error.localizedDescription
            }
        } else if callManager.isCameraOn {
            // Already on video call -> hot-swap webcam to screen share with zero reconnect
            callManager.switchVideoSource(screenShare: true)
        } else {
            // Started from Voice Call -> upgrade to video channel & stream screen directly!
            do {
                try await actor.setWhatsappCallVideoEnabled(true)
                callManager.startVideo(backend: actor, screenShare: true)
            } catch let err as KilatError {
                errorBanner = err.userFacingMessage
            } catch {
                errorBanner = error.localizedDescription
            }
        }
    }

    func sendNobarReaction(_ emoji: String) {
        callManager.pushFloatingReaction(emoji)
        guard let jid = selectedChat?.jid else { return }
        Task { @MainActor [weak self] in
            await self?.sendRawProtocolToken(chatJid: jid, token: "[KILAT:NOBAR|REACT|\(emoji)]")
        }
    }

    private func sendRawProtocolToken(chatJid: String, token: String) async {
        guard let actor = backend, !isAppLocked else { return }
        _ = try? await actor.sendWhatsappText(chatOrPhone: chatJid, bodyText: token)
    }

    func rejectAndFlagIncomingCall() async {
        guard let actor = backend, let caller = waSnapshot.incomingCallJid ?? waSnapshot.incomingCallFrom else { return }
        callManager.stopTones()
        dismissedCallId = waSnapshot.incomingCallId
        await actor.rejectWhatsappCall()
        try? await actor.flagWatchlist(chatJid: caller, note: "Ditandai dari panggilan masuk")
        let updated = await actor.evaluateCallerTrust(chatJid: caller)
        trustReportsByChat[caller] = updated
        incomingCallTrust = updated
    }

    func startCall(to chat: WaChat, isVideo: Bool) async {
        guard let actor = backend else { return }
        if chat.isGroup {
            errorBanner = "Panggilan grup belum didukung. Silakan pilih kontak pribadi (1-on-1)."
            return
        }
        // Request microphone (and camera for video calls) permission cleanly.
        let micGranted = await AVCaptureDevice.requestAccess(for: .audio)
        if !micGranted {
            errorBanner = "Izin mikrofon ditolak. Aktifkan di System Settings → Privacy & Security → Microphone."
            return
        }
        if isVideo {
            let camGranted = await AVCaptureDevice.requestAccess(for: .video)
            if !camGranted {
                errorBanner = "Izin kamera ditolak. Aktifkan di System Settings → Privacy & Security → Camera."
                return
            }
        }
        do {
            _ = try await actor.startWhatsappCall(chatOrPhone: chat.jid, isVideo: isVideo)
            callManager.beginAudioPump(backend: actor, peerName: chat.title, isVideo: isVideo, initialPhase: "ringing")
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func acceptIncomingCall(isVideo: Bool) async {
        guard let actor = backend else { return }
        callManager.stopTones()
        let micGranted = await AVCaptureDevice.requestAccess(for: .audio)
        if !micGranted {
            errorBanner = "Izin mikrofon ditolak. Aktifkan di System Settings → Privacy & Security → Microphone."
            return
        }
        if isVideo {
            let camGranted = await AVCaptureDevice.requestAccess(for: .video)
            if !camGranted {
                errorBanner = "Izin kamera ditolak. Aktifkan di System Settings → Privacy & Security → Camera."
                return
            }
        }
        let caller = waSnapshot.incomingCallFrom ?? "WhatsApp"
        let currentCallId = waSnapshot.incomingCallId
        do {
            _ = try await actor.acceptWhatsappCall(isVideo: isVideo)
            dismissedCallId = currentCallId
            callManager.beginAudioPump(backend: actor, peerName: caller, isVideo: isVideo, initialPhase: "connected")
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func rejectIncomingCall() async {
        guard let actor = backend else { return }
        callManager.stopTones()
        dismissedCallId = waSnapshot.incomingCallId
        await actor.rejectWhatsappCall()
    }

    func hangupActiveCall() async {
        guard let actor = backend else { return }
        callManager.stopAudio()
        await actor.hangupWhatsappCall()
    }

    func toggleCallMute() async {
        guard let actor = backend else { return }
        let next = !callManager.isMuted
        callManager.isMuted = next
        try? await actor.setWhatsappCallMuted(next)
    }

    func openSaveContactSheet(for chat: WaChat) async {
        guard let actor = backend else { return }
        let card = await actor.getWhatsappMemoryCard(chatJid: chat.jid)
        self.editContactName = card.fullName.isEmpty ? chat.title : card.fullName
        self.editMemoryNote = card.privateNote
        self.editMemoryPinBanner = card.pinNote
        self.isSaveContactSheetPresented = true
    }

    func saveContactAndMemory(for chat: WaChat) async -> Bool {
        guard let actor = backend else { return false }
        let cleanName = editContactName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanName.isEmpty else { return false }
        isBusy = true
        defer { isBusy = false }
        do {
            let syncedToPhone = try await actor.saveWhatsappContact(chatOrPhone: chat.jid, fullName: cleanName)
            try await actor.saveWhatsappMemoryNote(
                chatJid: chat.jid,
                note: editMemoryNote,
                pinNote: editMemoryPinBanner
            )
            self.activeMemoryCard = await actor.getWhatsappMemoryCard(chatJid: chat.jid)
            await reloadChats()
            infoToast = syncedToPhone
                ? "Kontak tersimpan lokal (SQLCipher) & disinkronkan ke HP!"
                : "Nama & catatan memori tersimpan lokal di Mac."
            return true
        } catch let err as KilatError {
            errorBanner = err.userFacingMessage
            return false
        } catch {
            errorBanner = error.localizedDescription
            return false
        }
    }

    func refreshPromises() async {
        guard let actor = backend else { return }
        self.promises = await actor.listWhatsappPromises()
    }

    func saveMessageToPromiseRadar(_ msg: WaMessage) async {
        guard let actor = backend else { return }
        do {
            _ = try await actor.addWhatsappPromise(
                chatJid: msg.chatJid,
                messageId: msg.id,
                summary: msg.bodyText,
                dueHint: "Disimpan"
            )
            await refreshPromises()
            infoToast = "Disimpan ke Radar Janji."
        } catch {
            errorBanner = error.localizedDescription
        }
    }

    func togglePromiseDone(_ item: WaPromiseItem) async {
        guard let actor = backend else { return }
        try? await actor.toggleWhatsappPromise(id: item.id, done: !item.done)
        await refreshPromises()
    }

    func deletePromise(id: String) async {
        guard let actor = backend else { return }
        try? await actor.deleteWhatsappPromise(id: id)
        await refreshPromises()
    }

    func openOnThisDay(for chat: WaChat) async {
        guard let actor = backend else { return }
        self.onThisDayMessages = await actor.getWhatsappOnThisDay(chatJid: chat.jid)
        self.isOnThisDaySheetPresented = true
    }

    func toggleCallVideo() async {
        guard let actor = backend else { return }
        let next = !callManager.isCameraOn
        if next {
            let camGranted = await AVCaptureDevice.requestAccess(for: .video)
            if !camGranted {
                errorBanner = "Izin kamera ditolak. Aktifkan di System Settings → Privacy & Security → Camera."
                return
            }
            do {
                try await actor.setWhatsappCallVideoEnabled(true)
                callManager.startVideo(backend: actor)
            } catch let err as KilatError {
                errorBanner = err.userFacingMessage
            } catch {
                errorBanner = error.localizedDescription
            }
        } else {
            callManager.stopVideo()
            try? await actor.setWhatsappCallVideoEnabled(false)
        }
    }

    func theme(for jid: String) -> ChatBubbleTheme {
        ChatBubbleTheme(rawValue: chatThemesByJid[jid] ?? "") ?? .classic
    }

    func applyChatTheme(_ theme: ChatBubbleTheme, for chatJid: String, syncToPeer: Bool) {
        chatThemesByJid[chatJid] = theme.rawValue
        UserDefaults.standard.set(chatThemesByJid, forKey: "kilat.chatThemes.v1")
        infoToast = syncToPeer
            ? "Tema \"\(theme.displayName)\" diterapkan & disinkronkan."
            : "Tema \"\(theme.displayName)\" diterapkan di perangkat ini."
        if syncToPeer, let actor = backend {
            Task {
                _ = try? await actor.sendWhatsappText(
                    chatOrPhone: chatJid,
                    bodyText: KilatTogetherProtocol.encodeTheme(theme)
                )
            }
        }
    }

    func openChatThemePicker(for chat: WaChat) {
        guard let hostWin = NSApp.keyWindow ?? NSApp.mainWindow ?? NSApp.windows.first(where: { $0.isVisible }) else {
            return
        }
        if let existing = activeThemePickerSheet {
            hostWin.endSheet(existing)
            activeThemePickerSheet = nil
        }
        let closeSheet: () -> Void = { [weak self, weak hostWin] in
            if let hw = hostWin, let sw = self?.activeThemePickerSheet {
                hw.endSheet(sw)
            }
            self?.activeThemePickerSheet = nil
        }
        let sheetWin = ChatThemePickerSheetView.makeWindow(
            chatTitle: chat.title,
            initial: theme(for: chat.jid),
            onApply: { [weak self] theme, sync in
                self?.applyChatTheme(theme, for: chat.jid, syncToPeer: sync)
                closeSheet()
            },
            onCancel: closeSheet
        )
        activeThemePickerSheet = sheetWin
        hostWin.beginSheet(sheetWin, completionHandler: nil)
    }

    private func notifyIncomingMessages(count: Int) {
        guard !NSApplication.shared.isActive, !callManager.isInCall else { return }
        let redact = isAppLocked || hideNotificationPreview
        let bodyText = redact
            ? "\(count) pesan baru diterima"
            : (chats.first?.lastPreview ?? "Pesan baru diterima")
        Task {
            let center = UNUserNotificationCenter.current()
            let granted = (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = "Kilat"
            content.body = bodyText
            content.sound = .default
            if isFocusShieldActiveNow {
                let topJid = chats.first?.jid ?? ""
                let isVip = focusVipBypass && (trustReportsByChat[topJid]?.isInnerCircle == true)
                if !isVip {
                    return
                }
            }
            let req = UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)
            try? await center.add(req)
        }
    }
}
