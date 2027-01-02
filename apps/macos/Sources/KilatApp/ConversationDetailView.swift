import AppKit
import KilatCore
import SwiftUI
import UniformTypeIdentifiers

/// Native macOS 27 Chat Timeline with Reply/Quote, Reactions, Edit/Delete,
/// Pagination, Multi-line Composer (`Shift+Return`), and Clipboard Image Paste.
struct ConversationDetailView: View {
    @ObservedObject var vm: KilatViewModel
    @Environment(\.colorScheme) private var colorScheme

    @FocusState private var isComposerFocused: Bool
    @FocusState private var isSearchFieldFocused: Bool

    private static let quickReactionEmojis = ["👍", "❤️", "😂", "😮", "🙏", "😢"]

    var body: some View {
        if let chat = vm.selectedChat {
            if vm.isChatCurrentlyLocked(chat) {
                VStack(spacing: 14) {
                    Image(systemName: "lock.shield.fill")
                        .font(.system(size: 40))
                        .foregroundStyle(Color.accentColor)
                    Text("Chat \"\(chat.title)\" Terkunci")
                        .font(.system(size: 17, weight: .semibold))
                    Text("Gunakan Touch ID atau password macOS untuk melihat isi percakapan ini.")
                        .font(.system(size: 12.5))
                        .foregroundStyle(.secondary)
                    Button {
                        Task { await vm.unlockSingleChatWithTouchId(chat) }
                    } label: {
                        Label("Buka dengan Touch ID", systemImage: "touchid")
                            .padding(.horizontal, 10)
                            .padding(.vertical, 4)
                    }
                    .buttonStyle(.borderedProminent)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color(nsColor: .windowBackgroundColor))
            } else {
                VStack(spacing: 0) {
                    chatHeader(for: chat)
                    Divider()

                    if let card = vm.activeMemoryCard, card.pinNote, !card.privateNote.isEmpty {
                        HStack(spacing: 8) {
                            Image(systemName: "note.text")
                                .font(.system(size: 11.5))
                                .foregroundStyle(.purple)
                            Text(card.privateNote)
                                .font(.system(size: 11.5, weight: .medium))
                                .lineLimit(1)
                            Spacer()
                            Button("Edit") {
                                Task { await vm.openSaveContactSheet(for: chat) }
                            }
                            .buttonStyle(.link)
                            .font(.caption)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 6)
                        .background(Color.purple.opacity(0.09))
                        Divider()
                    }

                    if vm.isShowingInChatSearch {
                        inChatSearchBar
                            .transition(.move(edge: .top).combined(with: .opacity))
                        Divider()
                    }

                    if let err = vm.errorBanner {
                        errorBannerStrip(err)
                            .transition(.move(edge: .top).combined(with: .opacity))
                    }

                    if let toast = vm.infoToast {
                        infoToastStrip(toast)
                            .transition(.move(edge: .top).combined(with: .opacity))
                    }

                    messageTimeline(for: chat)
                        .background {
                            if let tint = vm.theme(for: chat.jid).timelineTint(for: colorScheme) {
                                tint.ignoresSafeArea()
                            }
                        }

                    Divider()
                    composerContainer(for: chat)
                }
                .animation(.spring(response: 0.26, dampingFraction: 0.84), value: vm.isShowingInChatSearch)
                .animation(.spring(response: 0.26, dampingFraction: 0.84), value: vm.infoToast != nil)
                .animation(.spring(response: 0.26, dampingFraction: 0.84), value: vm.errorBanner != nil)
                .background(Color(nsColor: .windowBackgroundColor))
                .onDrop(of: [.fileURL], isTargeted: $vm.isComposerDropTargeted) { providers in
                    handleDroppedFiles(providers)
                }
                .overlay {
                    if vm.isComposerDropTargeted {
                        ZStack {
                            RoundedRectangle(cornerRadius: 12)
                                .fill(Color.accentColor.opacity(0.10))
                            RoundedRectangle(cornerRadius: 12)
                                .strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 2, dash: [8]))
                            Label("Lepas file untuk dikirim terenkripsi via WhatsApp", systemImage: "arrow.up.doc.fill")
                                .font(.system(size: 14, weight: .semibold))
                                .padding(14)
                                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 10))
                        }
                        .padding(12)
                    }
                }
            }
        } else {
            emptyDetailPlaceholder
        }
    }

    // MARK: - Header

    private func chatHeader(for chat: WaChat) -> some View {
        HStack(spacing: 12) {
            ZStack {
                if let avatar = vm.avatarImages[chat.jid] {
                    Image(nsImage: avatar)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 34, height: 34)
                        .clipShape(Circle())
                } else {
                    Circle()
                        .fill(KilatTheme.avatarTint(for: chat.title))
                        .frame(width: 34, height: 34)
                    if chat.isGroup {
                        Image(systemName: "person.3.fill")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(.white)
                    } else {
                        Text(KilatTheme.initials(from: chat.title))
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(chat.title)
                        .font(.system(size: 14, weight: .semibold))
                        .lineLimit(1)
                        .truncationMode(.tail)

                    if let tag = vm.contactTitles[chat.jid] {
                        Button {
                            vm.openTitleEditor(for: chat)
                        } label: {
                            ContactTitleBadgeView(tag: tag, compact: true)
                        }
                        .buttonStyle(.plain)
                        .fixedSize(horizontal: true, vertical: false)
                        .help("Ubah Title kontak")
                    }
                }

                HStack(spacing: 6) {
                    if let typing = vm.typingByChat[chat.jid] {
                        Text(typing)
                            .font(.system(size: 11.5, weight: .medium))
                            .foregroundStyle(.green)
                            .lineLimit(1)
                    } else {
                        Text(chat.isGroup ? "Grup WhatsApp" : KilatViewModel.formatPhoneOrJid(chat.jid))
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }

                    if let st = vm.streaksByChat[chat.jid], st.currentDays > 0 {
                        Text("·")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.tertiary)
                        Button {
                            vm.isInspectorPresented = true
                        } label: {
                            HStack(spacing: 2) {
                                Image(systemName: st.atRisk ? "hourglass" : "flame.fill")
                                    .font(.system(size: 9.5, weight: .semibold))
                                Text("\(st.currentDays)")
                                    .font(.system(size: 11, weight: .semibold))
                            }
                            .foregroundStyle(st.atRisk ? Color.orange : Color(red: 1.0, green: 0.38, blue: 0.08))
                            .fixedSize(horizontal: true, vertical: false)
                        }
                        .buttonStyle(.plain)
                        .help("Api Streak (⌘I)")
                    }

                    Button {
                        vm.isInspectorPresented = true
                    } label: {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 9.5))
                            .foregroundStyle(.tertiary)
                    }
                    .buttonStyle(.plain)
                    .help("Terenkripsi E2EE Signal (⌘I)")
                }
            }
            .layoutPriority(1)

            Spacer(minLength: 8)

            Button {
                Task { await vm.startCall(to: chat, isVideo: false) }
            } label: {
                Image(systemName: "phone")
                    .font(.system(size: 13.5))
            }
            .buttonStyle(.borderless)
            .help("Panggilan Suara")

            Button {
                Task { await vm.startCall(to: chat, isVideo: true) }
            } label: {
                Image(systemName: "video")
                    .font(.system(size: 13.5))
            }
            .buttonStyle(.borderless)
            .help("Panggilan Video")

            Menu {
                Button {
                    vm.isShowingInChatSearch.toggle()
                    if vm.isShowingInChatSearch {
                        isSearchFieldFocused = true
                    } else {
                        vm.inChatSearchQuery = ""
                    }
                } label: {
                    Label("Cari di Chat", systemImage: "magnifyingglass")
                }

                Button {
                    vm.openOfflineDigest()
                } label: {
                    Label("Rangkum Hari Ini", systemImage: "sparkles")
                }

                Button {
                    vm.openSharedMediaGallery(for: chat)
                } label: {
                    Label("Media, File & Tautan", systemImage: "photo.on.rectangle.angled")
                }

                Button {
                    vm.openChatThemePicker(for: chat)
                } label: {
                    Label("Tema Bubble Chat...", systemImage: "paintpalette")
                }

                Divider()

                Button {
                    Task { await vm.openSaveContactSheet(for: chat) }
                } label: {
                    Label("Simpan Kontak & Memori", systemImage: "person.crop.circle.badge.plus")
                }

                Button {
                    vm.openTitleEditor(for: chat)
                } label: {
                    Label("Atur Title Kontak", systemImage: "tag")
                }

                Divider()

                Button {
                    Task { await vm.toggleGhostModeQuick() }
                } label: {
                    Label(
                        vm.draftSettings.ghostMode ? "Matikan Ghost Mode" : "Aktifkan Ghost Mode",
                        systemImage: vm.draftSettings.ghostMode ? "eye.slash.fill" : "eye"
                    )
                }

                Button {
                    vm.openVault(tab: "dossier")
                } label: {
                    Label("Safe Vault & Dossier", systemImage: "lock.shield")
                }

                Divider()

                Button {
                    vm.togetherActiveTab = "mood"
                    vm.isTogetherSheetPresented = true
                } label: {
                    Label("Kilat Together", systemImage: "heart.circle")
                }

                Button {
                    vm.isLiveSnapSheetPresented = true
                } label: {
                    Label("Kirim Live Snap", systemImage: "camera")
                }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .font(.system(size: 13.5))
                    .foregroundStyle(vm.draftSettings.ghostMode ? Color.purple : Color.secondary)
            }
            .menuStyle(.borderlessButton)
            .menuIndicator(.hidden)
            .frame(width: 24)
            .help("Menu chat lainnya")

            Button {
                vm.isInspectorPresented.toggle()
            } label: {
                Image(systemName: "sidebar.right")
                    .font(.system(size: 13.5))
            }
            .buttonStyle(.borderless)
            .help("Buka/tutup info kontak & media (⌘I)")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(.ultraThinMaterial)
    }

    private var inChatSearchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
            TextField("Filter pesan di percakapan ini...", text: $vm.inChatSearchQuery)
                .textFieldStyle(.plain)
                .font(.system(size: 12.5))
                .focused($isSearchFieldFocused)
            Text("\(vm.visibleMessages.count) pesan")
                .font(.caption)
                .foregroundStyle(.secondary)
            Button("Tutup") {
                vm.isShowingInChatSearch = false
                vm.inChatSearchQuery = ""
            }
            .buttonStyle(.borderless)
            .font(.caption)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private func errorBannerStrip(_ text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
            Text(text).font(.system(size: 12)).lineLimit(2)
            Spacer()
            Button { vm.errorBanner = nil } label: {
                Image(systemName: "xmark").font(.system(size: 11))
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .background(Color.red.opacity(0.12))
    }

    private func infoToastStrip(_ text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
            Text(text).font(.system(size: 12))
            Spacer()
            Button("OK") { vm.infoToast = nil }
                .buttonStyle(.borderless)
                .font(.caption)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
        .background(Color.green.opacity(0.10))
    }

    // MARK: - Virtualized Chat Timeline

    private func messageTimeline(for chat: WaChat) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 8) {
                    if vm.hasMoreOlderMessages && !vm.isShowingInChatSearch {
                        Button {
                            Task { await vm.loadOlderMessages() }
                        } label: {
                            HStack(spacing: 6) {
                                if vm.isLoadingOlder { ProgressView().controlSize(.mini) }
                                Text(vm.isLoadingOlder ? "Memuat pesan lama..." : "Muat pesan lebih lama")
                                    .font(.system(size: 11.5, weight: .medium))
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 5)
                            .background(Capsule().fill(Color.primary.opacity(0.06)))
                        }
                        .buttonStyle(.plain)
                        .padding(.bottom, 4)
                    }

                    let list = vm.visibleMessages
                    ForEach(Array(list.enumerated()), id: \.element.id) { index, msg in
                        let currentBucket = KilatTheme.formatDayBucket(epochMs: msg.timestamp)
                        let prevBucket = index > 0
                            ? KilatTheme.formatDayBucket(epochMs: list[index - 1].timestamp)
                            : nil

                        if currentBucket != prevBucket {
                            dateSeparator(currentBucket)
                        }

                        if vm.unreadDividerMessageId == msg.id, vm.unreadDividerCount > 0 {
                            HStack(spacing: 10) {
                                Rectangle().fill(Color.accentColor.opacity(0.35)).frame(height: 1)
                                Text("\(vm.unreadDividerCount) Pesan Belum Dibaca")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(Color.accentColor)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 3)
                                    .background(Capsule().fill(Color.accentColor.opacity(0.12)))
                                Rectangle().fill(Color.accentColor.opacity(0.35)).frame(height: 1)
                            }
                            .padding(.vertical, 6)
                        }

                        MessageBubbleView(
                            message: msg,
                            isGroupChat: chat.isGroup,
                            theme: vm.theme(for: chat.jid),
                            thumbnail: vm.imageThumbnails[msg.id],
                            transcript: vm.vnTranscripts[msg.id],
                            isTranscribing: vm.transcribingMessageIds.contains(msg.id),
                            riskReport: vm.messageRiskByMsgId[msg.id],
                            onPingCircle: {
                                vm.openPingCircleSheet(
                                    defaultText: "Ada pesan darurat/mencurigakan di chat. Posisi kamu aman?"
                                )
                            },
                            onTranscribe: { Task { await vm.transcribeVoiceNote(message: msg) } },
                            onOpenImage: { Task { await vm.openImageLightbox(for: msg) } },
                            onPlayVideo: { Task { await vm.openInAppVideoPlayer(for: msg) } },
                            onAcceptSnap: { vm.isLiveSnapSheetPresented = true },
                            onApplyTheme: { picked in vm.applyChatTheme(picked, for: chat.jid, syncToPeer: false) },
                            onDownloadMedia: { Task { await vm.saveMediaToDisk(message: msg) } },
                            onReact: { emoji in Task { await vm.sendReaction(to: msg, emoji: emoji) } }
                        )
                        .id(msg.id)
                        .onAppear {
                            vm.requestImagePreview(for: msg)
                        }
                        .contextMenu {
                            Button {
                                vm.beginReply(to: msg)
                                isComposerFocused = true
                            } label: {
                                Label("Balas Pesan", systemImage: "arrowshape.turn.up.left")
                            }

                            Menu("Beri Reaksi") {
                                ForEach(Self.quickReactionEmojis, id: \.self) { emoji in
                                    Button(emoji) {
                                        Task { await vm.sendReaction(to: msg, emoji: emoji) }
                                    }
                                }
                            }

                            if !KilatTogetherProtocol.isProtocolMessage(msg.bodyText)
                                && msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines) != "[KILAT:SNAP_REQ]" {
                                Button {
                                    vm.openForwardPicker(for: msg)
                                } label: {
                                    Label("Teruskan Pesan...", systemImage: "arrowshape.turn.up.right")
                                }

                                if msg.mediaKind == "image" || msg.mediaKind == "sticker" {
                                    Button {
                                        Task { await vm.copyImageToClipboard(for: msg) }
                                    } label: {
                                        Label("Salin Gambar", systemImage: "photo.on.rectangle")
                                    }
                                }

                                Button {
                                    NSPasteboard.general.clearContents()
                                    NSPasteboard.general.setString(msg.bodyText, forType: .string)
                                    vm.infoToast = "Teks pesan disalin."
                                } label: {
                                    Label("Salin Teks", systemImage: "doc.on.doc")
                                }
                            }

                            Button {
                                Task { await vm.saveMessageToPromiseRadar(msg) }
                            } label: {
                                Label("Simpan ke Radar Janji", systemImage: "scope")
                            }

                            Button {
                                vm.openSaveEvidenceSheet(for: msg)
                            } label: {
                                Label("Simpan ke Brankas Bukti", systemImage: "bookmark")
                            }

                            if msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines) == "[KILAT:SNAP_REQ]" && !msg.isFromMe {
                                Button {
                                    vm.isLiveSnapSheetPresented = true
                                } label: {
                                    Label("Terima & Jepret Live Snap", systemImage: "camera")
                                }
                            }

                            if msg.isEdited {
                                Button {
                                    Task { await vm.openEditHistory(for: msg) }
                                } label: {
                                    Label("Lihat Riwayat Edit", systemImage: "clock.arrow.circlepath")
                                }
                            }

                            if let url = KilatViewModel.extractFirstUrl(from: msg.bodyText) {
                                Button {
                                    Task { await vm.openLinkXRay(url: url) }
                                } label: {
                                    Label("Inspeksi Tautan (X-Ray)", systemImage: "link.badge.plus")
                                }
                            }

                            if msg.mediaKind != nil {
                                Button {
                                    Task { await vm.openAttachmentXRay(for: msg) }
                                } label: {
                                    Label("Inspeksi File (SHA-256)", systemImage: "doc.viewfinder")
                                }

                                Button {
                                    Task { await vm.saveMediaToDisk(message: msg) }
                                } label: {
                                    Label("Simpan Media...", systemImage: "arrow.down.circle")
                                }
                            }

                            if msg.isFromMe {
                                Divider()
                                if msg.mediaKind == nil {
                                    Button {
                                        vm.beginEdit(msg)
                                        isComposerFocused = true
                                    } label: {
                                        Label("Edit Pesan", systemImage: "pencil")
                                    }
                                }

                                Button(role: .destructive) {
                                    Task { await vm.revokeMessage(msg) }
                                } label: {
                                    Label("Hapus untuk Semua Orang", systemImage: "trash")
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, 18)
                .padding(.vertical, 14)
            }
            .onChange(of: vm.messages.last?.id) { _, lastId in
                if let lastId {
                    withAnimation(.easeOut(duration: 0.16)) {
                        proxy.scrollTo(lastId, anchor: .bottom)
                    }
                }
            }
            .onAppear {
                if let lastId = vm.messages.last?.id {
                    proxy.scrollTo(lastId, anchor: .bottom)
                }
            }
        }
    }

    private func dateSeparator(_ label: String) -> some View {
        HStack {
            Spacer()
            Text(label)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 10)
                .padding(.vertical, 3)
                .background(Capsule().fill(Color.primary.opacity(0.06)))
            Spacer()
        }
        .padding(.vertical, 4)
    }

    // MARK: - Composer Container (Reply / Edit / Paste Image + Multi-line Input)

    private func composerContainer(for chat: WaChat) -> some View {
        VStack(spacing: 0) {
            if let edit = vm.editingMessage {
                composerContextStrip(
                    icon: "pencil",
                    accent: .orange,
                    title: "Mengedit pesan",
                    subtitle: edit.bodyText
                ) {
                    vm.cancelActiveComposerMode()
                }
            } else if let reply = vm.replyingTo {
                composerContextStrip(
                    icon: "arrowshape.turn.up.left.fill",
                    accent: .accentColor,
                    title: "Membalas \(reply.isFromMe ? "Anda" : reply.senderName)",
                    subtitle: reply.bodyText
                ) {
                    vm.cancelActiveComposerMode()
                }
            }

            if let preview = vm.pastedImagePreview {
                HStack(spacing: 10) {
                    Image(nsImage: preview)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 48, height: 48)
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Gambar dari Clipboard siap dikirim")
                            .font(.system(size: 12, weight: .semibold))
                        Text("Tambahkan keterangan (opsional) lalu tekan Return")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button {
                        vm.pastedImageData = nil
                        vm.pastedImagePreview = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 8)
                .background(Color.accentColor.opacity(0.08))
            }

            if !vm.matchingComposerSnippets.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(vm.matchingComposerSnippets) { s in
                            Button {
                                vm.insertSnippet(s)
                            } label: {
                                HStack(spacing: 4) {
                                    Text("/\(s.shortcut)")
                                        .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(Color.accentColor)
                                    Text(s.title)
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 4)
                                .background(Capsule().fill(Color.accentColor.opacity(0.10)))
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 6)
                }
                .background(Color(nsColor: .controlBackgroundColor))
                Divider()
            }

            HStack(alignment: .bottom, spacing: 10) {
                Button {
                    pickFileAndSend()
                } label: {
                    Image(systemName: "paperclip")
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(.plain)
                .help("Kirim file / gambar")

                Button {
                    vm.isFileConverterPresented = true
                } label: {
                    Image(systemName: "arrow.triangle.2.circlepath.doc.on.clipboard")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(.secondary)
                        .frame(width: 26, height: 28)
                }
                .buttonStyle(.plain)
                .help("Konversi & Kompres File Offline (DOCX → PDF, Gambar)")

                Button {
                    if !vm.pasteImageFromClipboardIfPresent() {
                        vm.infoToast = "Tidak ada gambar di clipboard saat ini."
                    }
                } label: {
                    Image(systemName: "photo.on.rectangle")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(.secondary)
                        .frame(width: 26, height: 28)
                }
                .buttonStyle(.plain)
                .help("Tempel gambar/screenshot dari clipboard (⇧⌘V)")

                TextField(
                    vm.editingMessage != nil
                        ? "Edit pesan..."
                        : (vm.pastedImagePreview != nil ? "Keterangan..." : "Tulis pesan..."),
                    text: $vm.composerText,
                    axis: .vertical
                )
                .textFieldStyle(.plain)
                .lineLimit(1...6)
                .font(.system(size: 13.5))
                .focused($isComposerFocused)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .fill(Color(nsColor: .controlBackgroundColor))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .strokeBorder(
                            isComposerFocused ? Color.accentColor.opacity(0.65) : Color.primary.opacity(0.12),
                            lineWidth: isComposerFocused ? 1.25 : 1
                        )
                        .animation(.easeOut(duration: 0.16), value: isComposerFocused)
                )
                .onSubmit {
                    Task { await vm.submitComposer() }
                }

                let canSend = !vm.composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    || vm.pastedImageData != nil
                Menu {
                    Button("Kirim dalam 5 menit") {
                        Task { await vm.scheduleCurrentComposerMessage(delaySeconds: 300) }
                    }
                    Button("Kirim dalam 1 jam") {
                        Task { await vm.scheduleCurrentComposerMessage(delaySeconds: 3600) }
                    }
                    Button("Kirim dalam 8 jam") {
                        Task { await vm.scheduleCurrentComposerMessage(delaySeconds: 28_800) }
                    }
                    Divider()
                    Button("Lihat Antrean Terjadwal...") {
                        vm.isSettingsSheetPresented = true
                    }
                } label: {
                    Image(systemName: "clock.badge")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .disabled(vm.editingMessage != nil || vm.pastedImageData != nil)
                .help("Jadwalkan kirim pesan otomatis")

                Button {
                    Task { await vm.submitComposer() }
                } label: {
                    Image(systemName: vm.editingMessage != nil ? "checkmark.circle.fill" : "arrow.up.circle.fill")
                        .font(.system(size: 24))
                        .foregroundStyle(canSend ? Color.accentColor : Color.secondary.opacity(0.4))
                        .symbolEffect(.bounce, value: vm.messages.count)
                        .scaleEffect(canSend ? 1.0 : 0.92)
                        .animation(.spring(response: 0.24, dampingFraction: 0.72), value: canSend)
                }
                .buttonStyle(.plain)
                .disabled(!canSend)
                .help("Kirim (Return)")
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(.ultraThinMaterial)
        }
        .animation(.spring(response: 0.25, dampingFraction: 0.84), value: vm.replyingTo?.id)
        .animation(.spring(response: 0.25, dampingFraction: 0.84), value: vm.editingMessage?.id)
        .animation(.spring(response: 0.25, dampingFraction: 0.84), value: vm.pastedImagePreview != nil)
    }

    private func composerContextStrip(
        icon: String,
        accent: Color,
        title: String,
        subtitle: String,
        onDismiss: @escaping () -> Void
    ) -> some View {
        HStack(spacing: 10) {
            Rectangle()
                .fill(accent)
                .frame(width: 3, height: 30)
                .clipShape(Capsule())
            Image(systemName: icon)
                .font(.system(size: 12))
                .foregroundStyle(accent)
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(accent)
                Text(subtitle)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer()
            Button(action: onDismiss) {
                Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .help("Batalkan (Esc)")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 7)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private func pickFileAndSend() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Kirim"
        if panel.runModal() == .OK, let url = panel.url {
            Task { await vm.attachAndSendFile(url: url) }
        }
    }

    private func handleDroppedFiles(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first,
              provider.canLoadObject(ofClass: URL.self) else { return false }
        _ = provider.loadObject(ofClass: URL.self) { url, _ in
            guard let url else { return }
            Task { @MainActor in
                await vm.attachAndSendFile(url: url)
            }
        }
        return true
    }

    private var emptyDetailPlaceholder: some View {
        VStack(spacing: 12) {
            Image(systemName: "bolt.shield")
                .font(.system(size: 40, weight: .light))
                .foregroundStyle(.tertiary)
            Text("Pilih atau Mulai Percakapan WhatsApp")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(.secondary)
            Text("Tekan ⌘N untuk chat baru, ⌘K untuk pencarian offline FTS5, atau ⌘1–9 untuk loncat antar chat.")
                .font(.system(size: 12.5))
                .foregroundStyle(.tertiary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color(nsColor: .windowBackgroundColor))
    }
}

private struct MessageBubbleView: View {
    let message: WaMessage
    let isGroupChat: Bool
    let theme: ChatBubbleTheme
    let thumbnail: NSImage?
    let transcript: String?
    let isTranscribing: Bool
    let riskReport: MessageRiskReport?
    let onPingCircle: () -> Void
    let onTranscribe: () -> Void
    let onOpenImage: () -> Void
    let onPlayVideo: () -> Void
    let onAcceptSnap: () -> Void
    let onApplyTheme: (ChatBubbleTheme) -> Void
    let onDownloadMedia: () -> Void
    let onReact: (String) -> Void

    @Environment(\.colorScheme) private var colorScheme

    private var isBorderlessMedia: Bool {
        guard let kind = message.mediaKind,
              kind == "sticker" || kind == "image" || kind == "video" || kind == "ptv",
              message.deletedOriginalBody == nil,
              message.quotedText == nil else {
            return false
        }
        if kind == "sticker" {
            return true
        }
        let trimmed = message.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty
            || trimmed == "Foto"
            || trimmed == "📷 Foto"
            || trimmed == "Video"
            || trimmed == "🎬 Video"
            || trimmed == "Video Note"
            || trimmed == "Stiker"
            || trimmed == "🏷️ Stiker"
            || trimmed == "Sticker"
    }

    var body: some View {
        HStack(alignment: .bottom, spacing: 8) {
            if message.isFromMe {
                Spacer(minLength: 60)
            }

            VStack(alignment: message.isFromMe ? .trailing : .leading, spacing: 4) {
                if KilatTogetherProtocol.isProtocolMessage(message.bodyText) {
                    KilatTogetherCardView(
                        rawBody: message.bodyText,
                        isFromMe: message.isFromMe,
                        timeText: KilatTheme.formatTimeOfDay(epochMs: message.timestamp),
                        onTapSnapAccept: onAcceptSnap,
                        onApplyTheme: onApplyTheme
                    )
                    .textSelection(.disabled)
                } else {
                VStack(alignment: .leading, spacing: 5) {
                    if isGroupChat && !message.isFromMe && !message.senderName.isEmpty {
                        Text(message.senderName)
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(KilatTheme.avatarTint(for: message.senderName))
                            .lineLimit(1)
                    }

                    if let qText = message.quotedText, !qText.isEmpty {
                        quotedPreview(sender: message.quotedSender ?? "Pesan", text: qText)
                    }

                    if message.mediaKind != nil {
                        mediaCard
                    }

                    if let loc = LocationCardHelper.extract(from: message.bodyText) {
                        LocationCardView(info: loc, isFromMe: message.isFromMe)
                    }

                    if let orig = message.deletedOriginalBody, !orig.isEmpty {
                        VStack(alignment: .leading, spacing: 3) {
                            Label("Dihapus pengirim · Tersimpan di Anti-Delete Vault", systemImage: "shield.lefthalf.filled")
                                .font(.system(size: 10.5, weight: .semibold))
                                .foregroundStyle(message.isFromMe ? Color.yellow : Color.orange)
                            Text(orig)
                                .font(.system(size: 13))
                                .foregroundStyle(message.isFromMe ? Color.white.opacity(0.9) : Color.primary)
                                .textSelection(.enabled)
                        }
                    } else if !isBorderlessMedia {
                        if message.bodyText.trimmingCharacters(in: .whitespacesAndNewlines) == "[KILAT:SNAP_REQ]" {
                            HStack(spacing: 8) {
                                Image(systemName: "camera.fill")
                                    .foregroundStyle(message.isFromMe ? .white : .pink)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(message.isFromMe ? "Permintaan Live Snap terkirim" : "Meminta Live Snap")
                                        .font(.system(size: 12.5, weight: .semibold))
                                        .foregroundStyle(message.isFromMe ? Color.white : Color.primary)
                                    Text(message.isFromMe ? "Menunggu balasan kamera" : "Kamera hanya terbuka jika kamu setuju")
                                        .font(.caption2)
                                        .foregroundStyle(message.isFromMe ? Color.white.opacity(0.8) : Color.secondary)
                                }
                            }
                        } else {
                            Text(message.bodyText)
                                .font(.system(size: 13.5))
                                .lineSpacing(2)
                                .foregroundStyle(message.isFromMe ? theme.outgoingTextColor(for: colorScheme) : Color.primary)
                                .textSelection(.enabled)
                        }
                    }

                    if !message.isFromMe, let riskReport, riskReport.level != "none" {
                        MessageRiskStripView(risk: riskReport, onPingCircle: onPingCircle)
                    }

                    if message.mediaKind == "audio" {
                        if let t = transcript {
                            Text("“\(t)”")
                                .font(.system(size: 12))
                                .italic()
                                .foregroundStyle(message.isFromMe ? Color.white.opacity(0.92) : Color.secondary)
                                .textSelection(.enabled)
                        } else {
                            Button(action: onTranscribe) {
                                HStack(spacing: 4) {
                                    if isTranscribing {
                                        ProgressView().controlSize(.mini)
                                    } else {
                                        Image(systemName: "waveform")
                                    }
                                    Text(isTranscribing ? "Mentranskrip offline..." : "Transkrip Offline (Gratis)")
                                }
                                .font(.system(size: 11, weight: .medium))
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(Capsule().fill(Color.primary.opacity(0.08)))
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    HStack(spacing: 4) {
                        if message.isEdited {
                            Text("diedit")
                                .font(.system(size: 10, weight: .medium))
                                .italic()
                        }
                        Text(KilatTheme.formatTimeOfDay(epochMs: message.timestamp))
                            .font(.system(size: 10.5))
                            .monospacedDigit()
                        if message.isFromMe {
                            deliveryStatusIcon(message.status)
                        }
                    }
                    .foregroundStyle(
                        isBorderlessMedia
                            ? Color.secondary
                            : (message.isFromMe ? theme.outgoingSecondaryTextColor(for: colorScheme) : Color.secondary)
                    )
                    .padding(.horizontal, isBorderlessMedia ? 6 : 0)
                    .padding(.vertical, isBorderlessMedia ? 2 : 0)
                    .background(
                        isBorderlessMedia
                            ? AnyShapeStyle(Color(nsColor: .controlBackgroundColor).opacity(0.85))
                            : AnyShapeStyle(Color.clear),
                        in: Capsule()
                    )
                }
                .padding(.horizontal, isBorderlessMedia ? 0 : 13)
                .padding(.vertical, isBorderlessMedia ? 0 : 9)
                .background {
                    if !isBorderlessMedia {
                        if message.isFromMe {
                            RoundedRectangle(cornerRadius: KilatTheme.Radius.bubble, style: .continuous)
                                .fill(theme.outgoingGradient(for: colorScheme))
                        } else {
                            RoundedRectangle(cornerRadius: KilatTheme.Radius.bubble, style: .continuous)
                                .fill(theme.incomingColor(for: colorScheme))
                        }
                    }
                }
                .overlay {
                    if !isBorderlessMedia {
                        RoundedRectangle(cornerRadius: KilatTheme.Radius.bubble, style: .continuous)
                            .strokeBorder(
                                message.isFromMe
                                    ? theme.outgoingBorderColor(for: colorScheme)
                                    : theme.incomingBorderColor(for: colorScheme),
                                lineWidth: (theme == .doomsday || theme == .cyber) && message.isFromMe ? 1.0 : 0.75
                            )
                    }
                }
                .frame(maxWidth: KilatTheme.Layout.maxBubbleWidth, alignment: message.isFromMe ? .trailing : .leading)
                }

                if !message.reactions.isEmpty {
                    HStack(spacing: 4) {
                        ForEach(message.reactions, id: \.emoji) { r in
                            Button {
                                onReact(r.emoji)
                            } label: {
                                HStack(spacing: 2) {
                                    Text(r.emoji).font(.system(size: 12))
                                    if r.count > 1 {
                                        Text("\(r.count)")
                                            .font(.system(size: 10.5, weight: .semibold))
                                            .monospacedDigit()
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(
                                    Capsule()
                                        .fill(r.fromMe ? Color.accentColor.opacity(0.18) : Color(nsColor: .controlBackgroundColor))
                                )
                                .overlay(
                                    Capsule().strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75)
                                )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }

            if !message.isFromMe {
                Spacer(minLength: 60)
            }
        }
    }

    private func quotedPreview(sender: String, text: String) -> some View {
        HStack(spacing: 8) {
            Rectangle()
                .fill(message.isFromMe ? Color.white.opacity(0.7) : Color.accentColor)
                .frame(width: 3)
                .clipShape(Capsule())
            VStack(alignment: .leading, spacing: 1) {
                Text(sender)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(message.isFromMe ? Color.white.opacity(0.92) : Color.accentColor)
                Text(text)
                    .font(.system(size: 11.5))
                    .foregroundStyle(message.isFromMe ? Color.white.opacity(0.80) : Color.secondary)
                    .lineLimit(2)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 5)
        .fixedSize(horizontal: false, vertical: true)
        .background(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(message.isFromMe ? Color.black.opacity(0.16) : Color.primary.opacity(0.06))
        )
    }

    /// Computes an aspect-ratio-preserving display box tailored to portrait, landscape, square, or sticker media.
    private func adaptiveImageSize(for img: NSImage, isSticker: Bool) -> CGSize {
        let w = max(img.size.width, 1)
        let h = max(img.size.height, 1)
        let ratio = w / h

        let maxW: CGFloat
        let maxH: CGFloat
        if isSticker {
            maxW = 160
            maxH = 160
        } else if ratio > 1.25 {
            // Landscape / wide screenshot
            maxW = 360
            maxH = 260
        } else if ratio < 0.82 {
            // Portrait / mobile screenshot
            maxW = 260
            maxH = 380
        } else {
            // Square / near-square
            maxW = 290
            maxH = 290
        }

        let scale = min(maxW / w, maxH / h, 1.0)
        let fitW = max(isSticker ? 96 : 140, (w * scale).rounded())
        let fitH = max(isSticker ? 96 : 100, (h * scale).rounded())
        return CGSize(width: fitW, height: fitH)
    }

    @ViewBuilder
    private var mediaCard: some View {
        let isSticker = message.mediaKind == "sticker"
        let isVideo = message.mediaKind == "video" || message.mediaKind == "ptv"
        let isVideoNote = message.mediaKind == "ptv"
        let hasInlinePreview = message.mediaKind == "image" || isSticker || isVideo

        VStack(alignment: .leading, spacing: 6) {
            if let img = thumbnail {
                let fitted = adaptiveImageSize(for: img, isSticker: isSticker)
                ZStack {
                    Button(action: isVideo ? onPlayVideo : onOpenImage) {
                        if isSticker {
                            Image(nsImage: img)
                                .resizable()
                                .aspectRatio(contentMode: .fit)
                                .frame(width: fitted.width, height: fitted.height)
                        } else {
                            Image(nsImage: img)
                                .resizable()
                                .aspectRatio(contentMode: isVideoNote ? .fill : .fit)
                                .frame(
                                    width: isVideoNote ? 190 : fitted.width,
                                    height: isVideoNote ? 190 : fitted.height
                                )
                                .clipShape(
                                    isVideoNote
                                        ? AnyShape(Circle())
                                        : AnyShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                )
                        }
                    }
                    .buttonStyle(.plain)
                    .help(isVideo ? "Klik untuk memutar video di dalam Kilat" : "Klik untuk memperbesar gambar")

                    if isVideo {
                        Image(systemName: "play.circle.fill")
                            .font(.system(size: 38))
                            .foregroundStyle(.white.opacity(0.92))
                            .shadow(color: .black.opacity(0.55), radius: 6, y: 2)
                            .allowsHitTesting(false)
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if !isSticker {
                        Button(action: onDownloadMedia) {
                            Image(systemName: "arrow.down.circle.fill")
                                .font(.system(size: 17))
                                .foregroundStyle(.white)
                                .shadow(color: .black.opacity(0.45), radius: 3, y: 1)
                        }
                        .buttonStyle(.plain)
                        .padding(6)
                        .help("Unduh & simpan media")
                    }
                }
            } else if hasInlinePreview {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(isVideo ? "Memuat preview video..." : "Memuat preview...")
                        .font(.system(size: 11.5))
                        .foregroundStyle(message.isFromMe ? .white.opacity(0.85) : .secondary)
                }
                .frame(width: isSticker ? 140 : 220, height: isSticker ? 120 : 140)
                .background(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(message.isFromMe ? Color.white.opacity(0.14) : Color.primary.opacity(0.06))
                )
            }

            if thumbnail == nil || !hasInlinePreview {
                HStack(spacing: 8) {
                    Image(systemName: thumbnail != nil ? "photo.fill" : "doc.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(message.isFromMe ? .white : .accentColor)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(message.mediaFileName ?? "Media WhatsApp")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(message.isFromMe ? .white : .primary)
                            .lineLimit(1)
                        if message.mediaSize > 0 {
                            Text(KilatTheme.formatByteCount(message.mediaSize))
                                .font(.system(size: 10.5))
                                .foregroundStyle(message.isFromMe ? .white.opacity(0.8) : .secondary)
                        }
                    }
                    Spacer(minLength: 6)
                    Button(action: onDownloadMedia) {
                        Image(systemName: "arrow.down.circle.fill")
                            .font(.system(size: 17))
                            .foregroundStyle(message.isFromMe ? .white : .accentColor)
                    }
                    .buttonStyle(.plain)
                    .help("Unduh & simpan media")
                }
                .padding(7)
                .background(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .fill(message.isFromMe ? Color.white.opacity(0.14) : Color.primary.opacity(0.05))
                )
            }
        }
    }

    @ViewBuilder
    private func deliveryStatusIcon(_ status: String) -> some View {
        switch status {
        case "pending", "queued":
            Image(systemName: "clock").font(.system(size: 10))
        case "sent":
            Image(systemName: "checkmark").font(.system(size: 10, weight: .semibold))
        case "delivered":
            Image(systemName: "checkmark.circle").font(.system(size: 10.5, weight: .semibold))
        case "read":
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(message.isFromMe ? Color(red: 0.56, green: 0.90, blue: 1.0) : .accentColor)
        case "failed":
            Image(systemName: "exclamationmark.circle.fill")
                .font(.system(size: 10.5))
                .foregroundStyle(.red)
        default:
            EmptyView()
        }
    }
}
