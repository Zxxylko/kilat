import AppKit
import SwiftUI

@main
struct KilatMacApp: App {
    @StateObject private var vm = KilatViewModel()
    @StateObject private var lockManager = AppLockManager()

    init() {
        NSApplication.shared.setActivationPolicy(.regular)
    }

    var body: some Scene {
        WindowGroup("Kilat") {
            RootContainerView(vm: vm, lockManager: lockManager)
                .preferredColorScheme(vm.appearance.colorScheme)
                .frame(minWidth: 820, minHeight: 540)
                .onChange(of: lockManager.isLocked) { _, locked in
                    if locked {
                        vm.handleAppLocked()
                    } else {
                        vm.handleAppUnlocked()
                    }
                }
                .task {
                    await vm.bootstrap()
                }
        }
        .defaultSize(width: 1060, height: 680)
        .commands {
            CommandMenu("Percakapan") {
                Button("Command Palette & Pencarian Offline...") {
                    vm.isCommandPalettePresented.toggle()
                }
                .keyboardShortcut("k", modifiers: [.command])
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Button("Chat WhatsApp Baru...") {
                    vm.isNewChatSheetPresented = true
                }
                .keyboardShortcut("n", modifiers: [.command])
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Button("Cari di Percakapan Aktif") {
                    vm.isShowingInChatSearch.toggle()
                }
                .keyboardShortcut("f", modifiers: [.command])
                .disabled(lockManager.isLocked || vm.selectedChat == nil)

                Button("Tempel Gambar dari Clipboard") {
                    _ = vm.pasteImageFromClipboardIfPresent()
                }
                .keyboardShortcut("v", modifiers: [.command, .shift])
                .disabled(lockManager.isLocked || vm.selectedChat == nil)

                Button("Panel Info Kontak & Media") {
                    vm.isInspectorPresented.toggle()
                }
                .keyboardShortcut("i", modifiers: [.command])
                .disabled(lockManager.isLocked || vm.selectedChat == nil)

                Divider()

                Button("Radar Janji & Pengingat Offline...") {
                    vm.isPromisesSheetPresented = true
                }
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Button("Rangkum Chat Hari Ini (Offline)") {
                    vm.openOfflineDigest()
                }
                .keyboardShortcut("d", modifiers: [.command, .shift])
                .disabled(lockManager.isLocked || vm.selectedChat == nil)

                Button("Safe Vault & Cyber Dossier...") {
                    vm.openVault(tab: "deleted")
                }
                .keyboardShortcut("e", modifiers: [.command, .shift])
                .disabled(lockManager.isLocked)

                Button("Backup Terenkripsi (.kilatbackup)...") {
                    vm.isBackupSheetPresented = true
                }
                .disabled(lockManager.isLocked)

                Button("Quick Snippets (/)...") {
                    vm.isSnippetsSheetPresented = true
                }
                .disabled(lockManager.isLocked)

                Button("Konversi & Kompres File Offline...") {
                    vm.isFileConverterPresented = true
                }
                .disabled(lockManager.isLocked)

                Button("Cari Teks di Dalam Foto (OCR)...") {
                    vm.isOcrSearchSheetPresented = true
                }
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Button("Pengaturan Fitur, API & Webhook...") {
                    vm.isSettingsSheetPresented = true
                }
                .keyboardShortcut(",", modifiers: [.command])
                .disabled(lockManager.isLocked)

                Toggle("Ghost Mode (Tanpa Centang Biru)", isOn: Binding(
                    get: { vm.draftSettings.ghostMode },
                    set: { _ in Task { await vm.toggleGhostModeQuick() } }
                ))
                .disabled(lockManager.isLocked)

                Button("Sinkronkan Sekarang") {
                    Task { await vm.syncNow() }
                }
                .keyboardShortcut("r", modifiers: [.command])
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Button("Putuskan Tautan Perangkat WhatsApp...") {
                    Task { await vm.logoutWhatsApp() }
                }
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)

                Divider()

                Toggle("Sembunyikan Preview Teks di Notifikasi", isOn: $vm.hideNotificationPreview)
                    .disabled(lockManager.isLocked)

                Toggle("Kunci Otomatis Saat Idle (15 Menit)", isOn: $lockManager.autoLockEnabled)
                    .disabled(lockManager.isLocked)

                Button("Kunci Kilat Sekarang") {
                    lockManager.lockNow()
                }
                .keyboardShortcut("l", modifiers: [.command, .shift])
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)
            }

            CommandMenu("Navigasi Cepat") {
                ForEach(1..<10, id: \.self) { idx in
                    Button("Buka Chat #\(idx)") {
                        vm.selectChatAtIndex(idx - 1)
                    }
                    .keyboardShortcut(KeyEquivalent(Character("\(idx)")), modifiers: [.command])
                    .disabled(lockManager.isLocked || !vm.isReadyForMainChat)
                }

                Divider()

                Button("Batalkan Balas / Edit / Cari") {
                    vm.cancelActiveComposerMode()
                }
                .keyboardShortcut(.escape, modifiers: [])
                .disabled(lockManager.isLocked || !vm.isReadyForMainChat)
            }
        }

        MenuBarExtra("Kilat", systemImage: vm.focusModeEnabled ? "moon.fill" : "bolt.fill") {
            let unread = vm.chats.filter { $0.unreadCount > 0 }.prefix(5)
            Button("Buka Jendela Kilat") {
                vm.focusMainWindow()
            }
            Divider()
            if unread.isEmpty {
                Text("Tidak ada pesan belum dibaca")
                    .font(.caption)
            } else {
                ForEach(Array(unread), id: \.jid) { chat in
                    Button("\(chat.title) (\(chat.unreadCount))") {
                        vm.focusMainWindow()
                        vm.selectedChatJid = chat.jid
                    }
                }
            }
            Divider()
            Toggle("Ghost Mode (Tanpa Centang Biru)", isOn: Binding(
                get: { vm.draftSettings.ghostMode },
                set: { _ in Task { await vm.toggleGhostModeQuick() } }
            ))
            Toggle("Focus Shield (VIP Lingkaran Dalam)", isOn: $vm.focusModeEnabled)
            Button("Safe Vault & Cyber Dossier...") {
                vm.focusMainWindow()
                vm.openVault(tab: "deleted")
            }
            Button("Backup Terenkripsi...") {
                vm.focusMainWindow()
                vm.isBackupSheetPresented = true
            }
            Divider()
            Button("Kunci Kilat Sekarang") {
                lockManager.lockNow()
            }
            Button("Keluar dari Kilat") {
                NSApp.terminate(nil)
            }
        }
    }
}

private struct RootContainerView: View {
    @ObservedObject var vm: KilatViewModel
    @ObservedObject var lockManager: AppLockManager

    var body: some View {
        content
            .onAppear {
                let targetVm = vm
                lockManager.canAutoLockSession = vm.isReadyForMainChat
                lockManager.onDidLock = { [weak targetVm] in
                    targetVm?.handleAppLocked()
                }
            }
            .onChange(of: vm.isReadyForMainChat) { _, ready in
                lockManager.canAutoLockSession = ready
            }
    }

    @ViewBuilder
    private var content: some View {
        if lockManager.isLocked {
            AppLockOverlayView(lockManager: lockManager)
        } else if vm.isBootstrapping {
            VStack(spacing: 12) {
                ProgressView()
                Text("Membuka SQLCipher & macOS Keychain...")
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if !vm.isReadyForMainChat {
            OnboardingView(vm: vm)
        } else {
            ZStack {
                HStack(spacing: 0) {
                    NavigationSplitView {
                        SidebarView(vm: vm, lockManager: lockManager)
                            .navigationSplitViewColumnWidth(
                                min: KilatTheme.Layout.sidebarMinWidth,
                                ideal: KilatTheme.Layout.sidebarIdealWidth,
                                max: KilatTheme.Layout.sidebarMaxWidth
                            )
                    } detail: {
                        ConversationDetailView(vm: vm)
                    }

                    if vm.isInspectorPresented, vm.selectedChat != nil {
                        Divider()
                        ContactInspectorView(vm: vm)
                            .transition(.move(edge: .trailing))
                    }
                }

                if vm.isSharedMediaSheetPresented {
                    Color.black.opacity(0.45)
                        .ignoresSafeArea()
                        .onTapGesture {
                            vm.closeSharedMediaGallery()
                        }
                        .zIndex(40)

                    SharedMediaGallerySheet(vm: vm)
                        .frame(width: 680, height: 540)
                        .background(Color(nsColor: .windowBackgroundColor))
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.14), lineWidth: 1)
                        )
                        .shadow(color: Color.black.opacity(0.45), radius: 28, y: 12)
                        .zIndex(50)
                }
            }
            .sheet(isPresented: $vm.isCommandPalettePresented) {
                CommandPaletteSheet(vm: vm, lockManager: lockManager)
            }
            .sheet(isPresented: $vm.isNewChatSheetPresented) {
                NewDirectChatSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isSettingsSheetPresented) {
                SettingsAndApiSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isPromisesSheetPresented) {
                PromisesRadarSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isOnThisDaySheetPresented) {
                OnThisDaySheet(vm: vm)
            }
            .sheet(isPresented: $vm.isSaveContactSheetPresented) {
                if let chat = vm.selectedChat {
                    SaveContactSheet(vm: vm, chat: chat)
                }
            }
            .sheet(isPresented: $vm.isDigestSheetPresented) {
                if let digest = vm.activeDigest, let chat = vm.selectedChat {
                    ChatDigestSheet(chatTitle: chat.title, digest: digest)
                }
            }
            .sheet(isPresented: $vm.isInnerCircleSheetPresented) {
                InnerCircleConfigSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isWatchlistSheetPresented) {
                WatchlistFlagSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isPingCircleSheetPresented) {
                PingCircleSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isVaultSheetPresented) {
                VaultViewerSheet(vm: vm)
            }
            .sheet(isPresented: Binding(
                get: { vm.activeLinkXRay != nil },
                set: { if !$0 { vm.activeLinkXRay = nil } }
            )) {
                LinkXRaySheet(vm: vm)
            }
            .sheet(isPresented: Binding(
                get: { vm.activeAttachmentXRay != nil },
                set: { if !$0 { vm.activeAttachmentXRay = nil } }
            )) {
                AttachmentXRaySheet(vm: vm)
            }
            .sheet(isPresented: $vm.isEditHistorySheetPresented) {
                EditHistorySheet(vm: vm)
            }
            .sheet(isPresented: $vm.isSaveEvidenceSheetPresented) {
                SaveEvidenceSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isBackupSheetPresented) {
                BackupSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isSnippetsSheetPresented) {
                SnippetsManagerSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isFileConverterPresented) {
                FileConverterSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isOcrSearchSheetPresented) {
                OcrPhotoSearchSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isTitleEditorPresented) {
                ContactTitleEditorSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isTogetherSheetPresented) {
                KilatTogetherSheet(vm: vm)
            }
            .sheet(isPresented: $vm.isLiveSnapSheetPresented) {
                LiveSnapSheet(vm: vm)
            }
            .sheet(isPresented: Binding(
                get: { vm.activeVideoPlayerURL != nil },
                set: { if !$0 { vm.closeInAppVideoPlayer() } }
            )) {
                if let url = vm.activeVideoPlayerURL {
                    InAppVideoPlayerSheet(vm: vm, videoURL: url)
                }
            }
            .sheet(isPresented: Binding(
                get: { vm.lightboxImage != nil },
                set: { if !$0 { vm.lightboxImage = nil; vm.lightboxMessage = nil; vm.lightboxOcrText = nil; vm.lightboxQrPayloads = [] } }
            )) {
                if let img = vm.lightboxImage {
                    VStack(spacing: 0) {
                        HStack {
                            Text(vm.lightboxTitle)
                                .font(.system(size: 13.5, weight: .semibold))
                            Spacer()
                            Button {
                                Task { await vm.scanLightboxImageWithVision() }
                            } label: {
                                HStack(spacing: 4) {
                                    if vm.isScanningLightbox { ProgressView().controlSize(.mini) }
                                    Label("Salin Teks / QR (OCR)", systemImage: "text.viewfinder")
                                }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .disabled(vm.isScanningLightbox)

                            if let msg = vm.lightboxMessage {
                                Button {
                                    Task { await vm.saveMediaToDisk(message: msg) }
                                } label: {
                                    Label("Simpan", systemImage: "arrow.down.circle")
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                            Button("Tutup") {
                                vm.lightboxImage = nil
                                vm.lightboxMessage = nil
                                vm.lightboxOcrText = nil
                                vm.lightboxQrPayloads = []
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                        .padding(12)
                        Divider()
                        Image(nsImage: img)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 820, maxHeight: 520)
                            .padding(14)

                        if !vm.lightboxQrPayloads.isEmpty {
                            Divider()
                            VStack(alignment: .leading, spacing: 4) {
                                Label("QR Code Terdeteksi (Offline):", systemImage: "qrcode.viewfinder")
                                    .font(.caption.weight(.semibold))
                                ForEach(vm.lightboxQrPayloads, id: \.self) { qr in
                                    HStack {
                                        Text(qr)
                                            .font(.system(size: 11.5, design: .monospaced))
                                            .lineLimit(2)
                                            .textSelection(.enabled)
                                        Spacer()
                                        Button("Salin") {
                                            NSPasteboard.general.clearContents()
                                            NSPasteboard.general.setString(qr, forType: .string)
                                        }
                                        .buttonStyle(.bordered)
                                        .controlSize(.mini)
                                    }
                                }
                            }
                            .padding(10)
                            .background(Color.green.opacity(0.08))
                        }

                        if let ocr = vm.lightboxOcrText {
                            Divider()
                            VStack(alignment: .leading, spacing: 6) {
                                HStack {
                                    Label("Teks dari Gambar (Apple Vision Offline)", systemImage: "doc.text.viewfinder")
                                        .font(.caption.weight(.semibold))
                                    Spacer()
                                    Button("Salin Semua Teks") {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(ocr, forType: .string)
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.mini)
                                }
                                ScrollView {
                                    Text(ocr)
                                        .font(.system(size: 12))
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .textSelection(.enabled)
                                }
                                .frame(maxHeight: 110)
                            }
                            .padding(10)
                            .background(Color(nsColor: .controlBackgroundColor))
                        }
                    }
                    .frame(minWidth: 580, minHeight: 440)
                    .background(Color(nsColor: .windowBackgroundColor))
                }
            }
            .overlay(alignment: .top) {
                if let ping = vm.gentlePingBannerText {
                    HStack(spacing: 8) {
                        Image(systemName: "heart.fill")
                            .foregroundStyle(.pink)
                        Text(ping)
                            .font(.system(size: 12.5, weight: .semibold))
                        Button {
                            vm.gentlePingBannerText = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 10, weight: .bold))
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Capsule().fill(.regularMaterial))
                    .overlay(Capsule().strokeBorder(Color.pink.opacity(0.35), lineWidth: 1))
                    .shadow(color: .black.opacity(0.12), radius: 8, y: 3)
                    .padding(.top, 12)
                }
            }
            .overlay(alignment: .topTrailing) {
                if vm.callManager.isInCall {
                    ActiveCallBarView(
                        callManager: vm.callManager,
                        trust: vm.incomingCallTrust,
                        onToggleMute: { Task { await vm.toggleCallMute() } },
                        onToggleVideo: { Task { await vm.toggleCallVideo() } },
                        onPingCircle: { vm.openPingCircleSheet() },
                        onHangup: { Task { await vm.hangupActiveCall() } }
                    )
                } else if let call = vm.activeIncomingCallBanner {
                    IncomingCallBannerView(
                        callerName: call.caller,
                        isVideo: call.isVideo,
                        trust: vm.incomingCallTrust,
                        onAcceptVoice: { Task { await vm.acceptIncomingCall(isVideo: call.isVideo) } },
                        onQuickVerifyReply: { Task { await vm.sendQuickVerifyReplyForIncomingCall() } },
                        onPingCircle: { vm.openPingCircleSheet() },
                        onReject: { Task { await vm.rejectIncomingCall() } },
                        onRejectAndFlag: { Task { await vm.rejectAndFlagIncomingCall() } }
                    )
                    .task(id: call.id) {
                        await vm.refreshIncomingCallTrustIfNeeded()
                    }
                    .onDisappear {
                        if !vm.callManager.isInCall {
                            vm.callManager.stopTones()
                        }
                    }
                }
            }
        }
    }
}
