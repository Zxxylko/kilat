import AppKit
import KilatCore
import SwiftUI

/// Right-hand Contact & Media Inspector (`Cmd+I`).
struct ContactInspectorView: View {
    @ObservedObject var vm: KilatViewModel

    private var sharedMediaMessages: [WaMessage] {
        KilatViewModel.deduplicateMessages(vm.messages.filter { $0.mediaKind != nil }.reversed())
    }

    private var visualMediaMessages: [WaMessage] {
        sharedMediaMessages.filter {
            let k = $0.mediaKind ?? ""
            return k == "image" || k == "video" || k == "ptv" || k == "sticker"
        }
    }

    private var documentMediaMessages: [WaMessage] {
        sharedMediaMessages.filter {
            let k = $0.mediaKind ?? ""
            return !k.isEmpty && k != "image" && k != "video" && k != "ptv" && k != "sticker"
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let chat = vm.selectedChat {
                    profileHeader(chat)
                    Divider()
                    streakCardSection(chat)
                    Divider()
                    memoryCardSection(chat)
                    Divider()
                    CyberShieldInspectorSection(vm: vm, chat: chat)
                    Button {
                        vm.openVault(tab: "dossier")
                    } label: {
                        Label("Buka Dossier & Brankas", systemImage: "lock.shield")
                            .font(.system(size: 11.5))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    Divider()
                    quickChatControls(chat)
                    Divider()
                    encryptionSection
                    Divider()
                    sharedFilesSection
                    Divider()
                    whatsappDeviceSection
                } else {
                    Text("Pilih percakapan untuk melihat detail.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(16)
        }
        .frame(width: KilatTheme.Layout.inspectorWidth)
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private func profileHeader(_ chat: WaChat) -> some View {
        VStack(spacing: 8) {
            ZStack {
                if let avatar = vm.avatarImages[chat.jid] {
                    Image(nsImage: avatar)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 60, height: 60)
                        .clipShape(Circle())
                } else {
                    Circle()
                        .fill(KilatTheme.avatarTint(for: chat.title))
                        .frame(width: 60, height: 60)
                    if chat.isGroup {
                        Image(systemName: "person.3.fill")
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(.white)
                    } else {
                        Text(KilatTheme.initials(from: chat.title))
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                }
            }

            Text(chat.title)
                .font(.system(size: 15, weight: .semibold))
                .multilineTextAlignment(.center)

            if let tag = vm.contactTitles[chat.jid] {
                Button {
                    vm.openTitleEditor(for: chat)
                } label: {
                    ContactTitleBadgeView(tag: tag, compact: false)
                }
                .buttonStyle(.plain)
            } else {
                Button {
                    vm.openTitleEditor(for: chat)
                } label: {
                    Label("Tambah Title", systemImage: "tag")
                        .font(.caption)
                }
                .buttonStyle(.link)
            }

            Text(chat.isGroup ? "Grup WhatsApp Multi-Device" : KilatViewModel.formatPhoneOrJid(chat.jid))
                .font(.system(size: 12))
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
        }
        .frame(maxWidth: .infinity)
    }

    private func streakCardSection(_ chat: WaChat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            let st = vm.streaksByChat[chat.jid]
            HStack {
                Label("Api Streak (2 Arah)", systemImage: "flame.fill")
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundStyle(.orange)
                Spacer()
                if let st, st.currentDays > 0 {
                    HStack(spacing: 3) {
                        Image(systemName: st.atRisk ? "hourglass" : "flame.fill")
                            .font(.system(size: 10.5, weight: .bold))
                        Text("\(st.currentDays)")
                            .font(.system(size: 12, weight: .bold))
                    }
                    .foregroundStyle(st.atRisk ? Color.orange : Color(red: 1.0, green: 0.38, blue: 0.08))
                }
            }

            HStack(spacing: 12) {
                statMini(title: "Saat Ini", value: "\(st?.currentDays ?? 0) hr")
                statMini(title: "Rekor", value: "\(st?.bestDays ?? 0) hr")
                statMini(title: "Total", value: "\(st?.totalDays ?? 0) hr")
            }

            if let st {
                StreakHeatmapView(counts: st.heatmapCounts)
            }

            if st?.atRisk == true {
                Text("Balas 1 pesan hari ini agar streak berlanjut.")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }

            Button {
                Task { await vm.openOnThisDay(for: chat) }
            } label: {
                Label("Kilas Balik Hari Ini", systemImage: "clock.arrow.circlepath")
                    .font(.system(size: 11.5))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
    }

    private func statMini(title: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.system(size: 13, weight: .bold))
            Text(title)
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 5)
        .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.05)))
    }

    private func memoryCardSection(_ chat: WaChat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label("Catatan Memori", systemImage: "note.text")
                    .font(.system(size: 12.5, weight: .semibold))
                Spacer()
                Button("Simpan / Edit") {
                    Task { await vm.openSaveContactSheet(for: chat) }
                }
                .buttonStyle(.link)
                .font(.caption)
            }

            if let note = vm.activeMemoryCard?.privateNote, !note.isEmpty {
                Text(note)
                    .font(.system(size: 12))
                    .foregroundStyle(.primary)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 8).fill(Color.purple.opacity(0.10)))
            } else {
                Text("Belum ada catatan pribadi.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func quickChatControls(_ chat: WaChat) -> some View {
        HStack(spacing: 8) {
            Button {
                Task { await vm.togglePin(chat) }
            } label: {
                Label(chat.pinned ? "Lepas" : "Sematkan", systemImage: chat.pinned ? "pin.slash" : "pin")
                    .font(.system(size: 11.5))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Button {
                Task { await vm.toggleMute(chat) }
            } label: {
                Label(chat.muted ? "Bunyikan" : "Bisukan", systemImage: chat.muted ? "bell" : "bell.slash")
                    .font(.system(size: 11.5))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
    }

    private var encryptionSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("Keamanan End-to-End", systemImage: "lock.shield")
                .font(.system(size: 12.5, weight: .semibold))

            Text("Enkripsi E2EE Signal + SQLCipher AES-256 + Keychain.")
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
        }
    }

    private var sharedFilesSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Label("Media & File (\(sharedMediaMessages.count))", systemImage: "photo.on.rectangle.angled")
                    .font(.system(size: 12.5, weight: .semibold))
                Spacer()
                if let chat = vm.selectedChat {
                    Button {
                        vm.openSharedMediaGallery(for: chat)
                    } label: {
                        Text("Lihat Semua")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }
            .zIndex(5)

            if sharedMediaMessages.isEmpty {
                Text("Belum ada media atau file di percakapan ini.")
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
            } else {
                if !visualMediaMessages.isEmpty {
                    let cols = Array(repeating: GridItem(.flexible(), spacing: 5), count: 3)
                    LazyVGrid(columns: cols, spacing: 5) {
                        ForEach(visualMediaMessages.prefix(6), id: \.id) { msg in
                            SharedMediaThumbnailTile(vm: vm, msg: msg, size: 78)
                        }
                    }
                }

                if !documentMediaMessages.isEmpty {
                    VStack(spacing: 5) {
                        ForEach(documentMediaMessages.prefix(4), id: \.id) { msg in
                            SharedFileCompactRow(vm: vm, msg: msg)
                        }
                    }
                }
            }
        }
    }

    private var whatsappDeviceSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("Perangkat Tertaut", systemImage: "iphone.and.arrow.forward")
                .font(.system(size: 12.5, weight: .semibold))

            if let sub = vm.activeAccountSubtitle {
                Text("Tertaut sebagai \(vm.activeAccountLabel) (\(sub))")
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
            }

            Button(role: .destructive) {
                Task { await vm.logoutWhatsApp() }
            } label: {
                Label("Putuskan Tautan WhatsApp", systemImage: "rectangle.portrait.and.arrow.right")
                    .font(.system(size: 12, weight: .medium))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
        }
    }
}

// MARK: - Shared Media, Files & Links Components (Native Apple HIG)

struct SharedMediaThumbnailTile: View {
    @ObservedObject var vm: KilatViewModel
    let msg: WaMessage
    var size: CGFloat = 112

    private var isVideo: Bool {
        msg.mediaKind == "video" || msg.mediaKind == "ptv"
    }

    private var isSticker: Bool {
        msg.mediaKind == "sticker"
    }

    var body: some View {
        Button {
            Task { await vm.openSharedMediaItem(msg) }
        } label: {
            (isSticker ? Color.clear : Color.primary.opacity(0.07))
                .frame(width: size, height: size)
                .overlay {
                    if let img = vm.galleryThumbnails[msg.id] ?? vm.imageThumbnails[msg.id] {
                        if isSticker {
                            Image(nsImage: img)
                                .resizable()
                                .scaledToFit()
                                .padding(4)
                                .allowsHitTesting(false)
                        } else {
                            Image(nsImage: img)
                                .resizable()
                                .scaledToFill()
                                .allowsHitTesting(false)
                        }
                    } else {
                        Image(systemName: isVideo ? "video.fill" : (isSticker ? "face.smiling" : "photo"))
                            .font(.system(size: size * 0.24))
                            .foregroundStyle(.secondary)
                            .allowsHitTesting(false)
                    }
                }
                .overlay {
                    if isVideo {
                        Circle()
                            .fill(Color.black.opacity(0.55))
                            .frame(width: 28, height: 28)
                            .overlay(
                                Image(systemName: "play.fill")
                                    .font(.system(size: 11, weight: .bold))
                                    .foregroundStyle(.white)
                                    .offset(x: 1)
                            )
                            .allowsHitTesting(false)
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: isSticker ? 0 : 8, style: .continuous))
                .overlay {
                    if !isSticker {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5)
                            .allowsHitTesting(false)
                    }
                }
                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .frame(width: size, height: size)
        .clipped()
        .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .task(id: msg.id) {
            await vm.loadGalleryThumbnailIfNeeded(for: msg, maxPixelSize: size <= 90 ? 180 : 240)
        }
        .onDisappear {
            vm.releaseGalleryThumbnail(for: msg.id)
        }
        .contextMenu {
            Button {
                Task { await vm.openSharedMediaItem(msg) }
            } label: {
                Label(isVideo ? "Putar Video" : "Lihat Ukuran Penuh", systemImage: isVideo ? "play.circle" : "arrow.up.left.and.arrow.down.right")
            }
            if !isVideo {
                Button {
                    Task { await vm.copyImageToClipboard(for: msg) }
                } label: {
                    Label("Salin Gambar", systemImage: "doc.on.doc")
                }
            }
            Button {
                vm.openForwardPicker(for: msg)
            } label: {
                Label("Teruskan...", systemImage: "arrowshape.turn.up.right")
            }
            Button {
                Task { await vm.saveMediaToDisk(message: msg) }
            } label: {
                Label("Simpan ke Mac...", systemImage: "arrow.down.circle")
            }
        }
    }
}

struct SharedFileCompactRow: View {
    @ObservedObject var vm: KilatViewModel
    let msg: WaMessage

    private var iconName: String {
        let k = (msg.mediaKind ?? "").lowercased()
        let name = (msg.mediaFileName ?? "").lowercased()
        if k == "audio" || k == "ptt" { return "waveform" }
        if name.hasSuffix(".pdf") { return "doc.richtext.fill" }
        if name.hasSuffix(".zip") || name.hasSuffix(".rar") || name.hasSuffix(".7z") { return "doc.zipper" }
        if name.hasSuffix(".xls") || name.hasSuffix(".xlsx") || name.hasSuffix(".csv") { return "tablecells.fill" }
        if name.hasSuffix(".ppt") || name.hasSuffix(".pptx") { return "rectangle.on.rectangle.angled" }
        return "doc.fill"
    }

    var body: some View {
        HStack(spacing: 8) {
            ZStack {
                RoundedRectangle(cornerRadius: 7, style: .continuous)
                    .fill(Color.accentColor.opacity(0.14))
                    .frame(width: 28, height: 28)
                Image(systemName: iconName)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(msg.mediaFileName ?? ((msg.mediaKind == "audio" || msg.mediaKind == "ptt") ? "Pesan Suara" : "Dokumen"))
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                HStack(spacing: 4) {
                    if msg.mediaSize > 0 {
                        Text(KilatTheme.formatByteCount(msg.mediaSize))
                    }
                    Text(KilatTheme.formatRelativeTimestamp(epochMs: msg.timestamp))
                }
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                Task { await vm.openMediaInDefaultApp(message: msg) }
            } label: {
                Image(systemName: "arrow.up.right.square")
                    .font(.system(size: 12))
            }
            .buttonStyle(.borderless)
            .help("Buka file")

            Button {
                Task { await vm.saveMediaToDisk(message: msg) }
            } label: {
                Image(systemName: "arrow.down.circle")
                    .font(.system(size: 12.5))
            }
            .buttonStyle(.borderless)
            .help("Simpan ke Mac")
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.primary.opacity(0.04)))
    }
}

struct SharedLinkEntry: Identifiable, Sendable {
    let id: String
    let urlString: String
    let host: String
    let senderName: String
    let timestamp: Int64
}

struct SharedMediaGallerySheet: View {
    @ObservedObject var vm: KilatViewModel

    private var filteredMedia: [WaMessage] {
        let q = vm.sharedMediaQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return vm.sharedMediaVisuals }
        return vm.sharedMediaVisuals.filter { msg in
            (msg.mediaFileName ?? "").lowercased().contains(q)
                || msg.bodyText.lowercased().contains(q)
        }
    }

    private var filteredFiles: [WaMessage] {
        let q = vm.sharedMediaQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return vm.sharedMediaDocs }
        return vm.sharedMediaDocs.filter { msg in
            (msg.mediaFileName ?? "").lowercased().contains(q)
                || msg.bodyText.lowercased().contains(q)
        }
    }

    private var filteredLinks: [SharedLinkEntry] {
        let q = vm.sharedMediaQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return vm.sharedMediaLinks }
        return vm.sharedMediaLinks.filter { $0.urlString.lowercased().contains(q) || $0.host.lowercased().contains(q) }
    }

    var body: some View {
        ZStack {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Label("Media, File & Tautan", systemImage: "photo.on.rectangle.angled")
                        .font(.system(size: 15, weight: .semibold))
                    if let title = vm.selectedChat?.title {
                        Text("· \(title)")
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    Spacer()
                    if vm.isLoadingSharedMedia {
                        ProgressView()
                            .controlSize(.small)
                    }
                    Button("Tutup") {
                        vm.closeSharedMediaGallery()
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)

                if let err = vm.galleryErrorText, !err.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundStyle(.red)
                        Text(err)
                            .font(.caption)
                            .lineLimit(2)
                        Spacer()
                        Button {
                            vm.galleryErrorText = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption2)
                        }
                        .buttonStyle(.borderless)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(Color.red.opacity(0.12))
                }

                Divider()

            HStack(spacing: 10) {
                Picker("", selection: $vm.sharedMediaTab) {
                    Text("Media (\(filteredMedia.count))").tag("media")
                    Text("File (\(filteredFiles.count))").tag("files")
                    Text("Tautan (\(filteredLinks.count))").tag("links")
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: 340)

                Spacer()

                HStack(spacing: 6) {
                    Image(systemName: "magnifyingglass")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                    TextField("Filter nama atau tautan...", text: $vm.sharedMediaQuery)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12))
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.06)))
                .frame(width: 200)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)

            Divider()

            ScrollView {
                if vm.sharedMediaTab == "media" {
                    if filteredMedia.isEmpty {
                        emptyState(icon: "photo.on.rectangle", text: "Belum ada foto atau video yang dibagikan.")
                    } else {
                        let cols = Array(repeating: GridItem(.flexible(), spacing: 8), count: 4)
                        LazyVGrid(columns: cols, spacing: 8) {
                            ForEach(filteredMedia, id: \.id) { msg in
                                SharedMediaThumbnailTile(vm: vm, msg: msg, size: 128)
                            }
                        }
                        .padding(16)
                    }
                } else if vm.sharedMediaTab == "files" {
                    if filteredFiles.isEmpty {
                        emptyState(icon: "doc.on.doc", text: "Belum ada dokumen atau pesan suara.")
                    } else {
                        LazyVStack(spacing: 6) {
                            ForEach(filteredFiles, id: \.id) { msg in
                                SharedFileCompactRow(vm: vm, msg: msg)
                            }
                        }
                        .padding(16)
                    }
                } else {
                    if filteredLinks.isEmpty {
                        emptyState(icon: "link", text: "Belum ada tautan yang dibagikan.")
                    } else {
                        LazyVStack(spacing: 6) {
                            ForEach(filteredLinks) { item in
                                HStack(spacing: 10) {
                                    ZStack {
                                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                                            .fill(Color.accentColor.opacity(0.14))
                                            .frame(width: 30, height: 30)
                                        Image(systemName: "link")
                                            .font(.system(size: 12.5, weight: .semibold))
                                            .foregroundStyle(Color.accentColor)
                                    }
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.host)
                                            .font(.system(size: 12.5, weight: .semibold))
                                            .lineLimit(1)
                                        Text(item.urlString)
                                            .font(.system(size: 11))
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                        Text("\(item.senderName) · \(KilatTheme.formatRelativeTimestamp(epochMs: item.timestamp))")
                                            .font(.system(size: 10))
                                            .foregroundStyle(.tertiary)
                                    }
                                    Spacer()
                                    Button("Salin") {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(item.urlString, forType: .string)
                                        vm.infoToast = "Tautan disalin"
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.mini)

                                    Button("Buka") {
                                        if let url = URL(string: item.urlString) {
                                            NSWorkspace.shared.open(url)
                                        }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.mini)
                                }
                                .padding(8)
                                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.primary.opacity(0.04)))
                            }
                        }
                        .padding(16)
                    }
                }
            }
            }

            if let previewMsg = vm.galleryPreviewMessage {
                ZStack {
                    Color.black.opacity(0.86)
                        .ignoresSafeArea()
                        .onTapGesture {
                            vm.galleryPreviewMessage = nil
                            vm.galleryPreviewImage = nil
                        }

                    VStack(spacing: 12) {
                        HStack {
                            Text(previewMsg.mediaFileName ?? "Pratinjau Media")
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundStyle(.white)
                                .lineLimit(1)
                            Spacer()
                            Button {
                                Task { await vm.saveMediaToDisk(message: previewMsg) }
                            } label: {
                                Label("Simpan", systemImage: "arrow.down.circle")
                                    .font(.caption)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)

                            Button("Tutup") {
                                vm.galleryPreviewMessage = nil
                                vm.galleryPreviewImage = nil
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                        .padding(.horizontal, 16)
                        .padding(.top, 12)

                        Spacer()
                        if let img = vm.galleryPreviewImage {
                            Image(nsImage: img)
                                .resizable()
                                .scaledToFit()
                                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .padding(.horizontal, 16)
                        } else if vm.galleryPreviewLoading {
                            ProgressView("Memuat gambar...")
                                .foregroundStyle(.white)
                        } else {
                            Text("Gambar tidak tersedia.")
                                .foregroundStyle(.white.opacity(0.8))
                        }
                        Spacer()
                    }
                }
                .zIndex(100)
            }
        }
        .frame(width: 680, height: 520)
    }

    private func emptyState(icon: String, text: String) -> some View {
        VStack(spacing: 8) {
            Image(systemName: icon)
                .font(.system(size: 28))
                .foregroundStyle(.tertiary)
            Text(text)
                .font(.system(size: 12.5))
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 80)
    }
}

/// Pure AppKit native sheet presenter for Shared Media, Files & Links.
/// Attaches directly to Kilat's active NSWindow via `beginSheet` (immune to SwiftUI `.sheet` chain bugs and `NavigationSplitView` layer issues).
@MainActor
final class SharedMediaSheetController {
    static let shared = SharedMediaSheetController()
    private var sheetWindow: NSWindow?
    private weak var parentWindow: NSWindow?

    func present(vm: KilatViewModel, title: String) {
        dismissIfPresented()

        let host = NSHostingController(rootView: SharedMediaGallerySheet(vm: vm))
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 680, height: 520),
            styleMask: [.titled, .closable, .resizable],
            backing: .buffered,
            defer: false
        )
        win.title = "Media, File & Tautan · \(title)"
        win.isReleasedWhenClosed = false
        win.contentViewController = host
        win.setContentSize(NSSize(width: 680, height: 520))
        sheetWindow = win

        let hostWin = NSApp.keyWindow
            ?? NSApp.mainWindow
            ?? NSApp.windows.first(where: { $0.isVisible && $0.canBecomeMain })

        if let hostWin {
            parentWindow = hostWin
            hostWin.beginSheet(win) { [weak self, weak vm] _ in
                self?.sheetWindow = nil
                self?.parentWindow = nil
                if let vm, vm.isSharedMediaSheetPresented {
                    vm.closeSharedMediaGallery()
                }
            }
        } else {
            win.center()
            win.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
    }

    func dismissIfPresented() {
        guard let win = sheetWindow else { return }
        if let parent = parentWindow, parent.sheets.contains(win) {
            parent.endSheet(win)
        } else {
            win.orderOut(nil)
        }
        sheetWindow = nil
        parentWindow = nil
    }
}

/// Native AppKit `beginSheet` picker for forwarding messages & media to another chat.
struct ForwardMessagePickerView: View {
    @ObservedObject var vm: KilatViewModel
    let message: WaMessage

    private var filteredChats: [WaChat] {
        let q = vm.forwardSearchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let base = vm.chats.filter { !$0.archived }
        if q.isEmpty { return Array(base.prefix(40)) }
        return base.filter { $0.title.lowercased().contains(q) || $0.jid.lowercased().contains(q) }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Label("Teruskan Pesan", systemImage: "arrowshape.turn.up.right.fill")
                    .font(.system(size: 14, weight: .semibold))
                Spacer()
                Button("Batal") {
                    ForwardMessageSheetController.shared.dismissIfPresented()
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)

            Divider()

            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                    .font(.system(size: 12))
                TextField("Cari kontak atau grup...", text: $vm.forwardSearchQuery)
                    .textFieldStyle(.plain)
                    .font(.system(size: 12.5))
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(RoundedRectangle(cornerRadius: 8).fill(Color.primary.opacity(0.06)))
            .padding(12)

            ScrollView {
                LazyVStack(spacing: 4) {
                    ForEach(filteredChats, id: \.jid) { chat in
                        Button {
                            Task { await vm.forwardMessage(message, to: chat) }
                        } label: {
                            HStack(spacing: 10) {
                                Circle()
                                    .fill(KilatTheme.avatarTint(for: chat.title))
                                    .frame(width: 30, height: 30)
                                    .overlay(
                                        Text(KilatTheme.initials(from: chat.title))
                                            .font(.system(size: 11, weight: .semibold))
                                            .foregroundStyle(.white)
                                    )
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(chat.title)
                                        .font(.system(size: 12.5, weight: .medium))
                                        .foregroundStyle(.primary)
                                        .lineLimit(1)
                                    Text(chat.isGroup ? "Grup" : "Kontak")
                                        .font(.system(size: 10.5))
                                        .foregroundStyle(.secondary)
                                }
                                Spacer()
                                Text("Kirim")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(Color.accentColor)
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(RoundedRectangle(cornerRadius: 8).fill(Color.primary.opacity(0.04)))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 12)
            }
        }
        .frame(width: 380, height: 440)
    }
}

@MainActor
final class ForwardMessageSheetController {
    static let shared = ForwardMessageSheetController()
    private var sheetWindow: NSWindow?
    private weak var parentWindow: NSWindow?

    func present(vm: KilatViewModel, message: WaMessage) {
        dismissIfPresented()
        let win = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 380, height: 440),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        win.title = "Teruskan Pesan"
        win.isReleasedWhenClosed = false
        win.contentViewController = NSHostingController(rootView: ForwardMessagePickerView(vm: vm, message: message))
        win.setContentSize(NSSize(width: 380, height: 440))
        sheetWindow = win

        let hostWin = NSApp.keyWindow
            ?? NSApp.mainWindow
            ?? NSApp.windows.first(where: { $0.isVisible && $0.canBecomeMain })
        if let hostWin {
            parentWindow = hostWin
            hostWin.beginSheet(win) { [weak self] _ in
                self?.sheetWindow = nil
                self?.parentWindow = nil
            }
        } else {
            win.center()
            win.makeKeyAndOrderFront(nil)
        }
    }

    func dismissIfPresented() {
        guard let win = sheetWindow else { return }
        if let parent = parentWindow, parent.sheets.contains(win) {
            parent.endSheet(win)
        } else {
            win.orderOut(nil)
        }
        sheetWindow = nil
        parentWindow = nil
    }
}
