import AppKit
import KilatCore
import SwiftUI

/// Right-hand Contact & Media Inspector (`Cmd+I`).
struct ContactInspectorView: View {
    @ObservedObject var vm: KilatViewModel

    private var sharedMediaMessages: [WaMessage] {
        vm.messages.filter { $0.mediaKind != nil }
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
        VStack(alignment: .leading, spacing: 8) {
            Label("Media & Dokumen (\(sharedMediaMessages.count))", systemImage: "doc.on.doc")
                .font(.system(size: 12.5, weight: .semibold))

            if sharedMediaMessages.isEmpty {
                Text("Belum ada media di percakapan ini.")
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
            } else {
                ForEach(sharedMediaMessages.prefix(20), id: \.id) { msg in
                    HStack(spacing: 8) {
                        Image(systemName: msg.mediaKind == "image" ? "photo.fill" : "doc.fill")
                            .foregroundStyle(Color.accentColor)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(msg.mediaFileName ?? "Media")
                                .font(.system(size: 12, weight: .medium))
                                .lineLimit(1)
                            if msg.mediaSize > 0 {
                                Text(KilatTheme.formatByteCount(msg.mediaSize))
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        Button {
                            Task { await vm.saveMediaToDisk(message: msg) }
                        } label: {
                            Image(systemName: "arrow.down.circle")
                        }
                        .buttonStyle(.borderless)
                    }
                    .padding(6)
                    .background(RoundedRectangle(cornerRadius: 8).fill(Color.primary.opacity(0.04)))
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
