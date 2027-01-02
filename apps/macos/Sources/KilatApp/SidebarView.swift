import KilatCore
import SwiftUI

/// Translucent Apple HIG Sidebar with filter pills, lazy avatars, typing indicators, and right-click actions.
struct SidebarView: View {
    @ObservedObject var vm: KilatViewModel
    @ObservedObject var lockManager: AppLockManager
    @Namespace private var filterPillNS
    @State private var syncBounceCount = 0

    var body: some View {
        VStack(spacing: 0) {
            VStack(spacing: 10) {
                HStack(spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                        TextField("Cari chat (⌘K untuk FTS5)", text: $vm.sidebarSearchText)
                            .textFieldStyle(.plain)
                            .font(.system(size: 12.5))
                        if !vm.sidebarSearchText.isEmpty {
                            Button {
                                vm.sidebarSearchText = ""
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .font(.system(size: 12))
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("Bersihkan pencarian")
                        }
                    }
                    .padding(.horizontal, 8)
                    .padding(.vertical, 6)
                    .background(
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .fill(Color.primary.opacity(0.06))
                    )

                    Menu {
                        Button {
                            vm.isNewChatSheetPresented = true
                        } label: {
                            Label("Chat WhatsApp Baru (Nomor HP)", systemImage: "bubble.left.and.bubble.right")
                        }
                        Button {
                            vm.isCommandPalettePresented = true
                        } label: {
                            Label("Command Palette & FTS5 (⌘K)", systemImage: "command")
                        }
                        Divider()
                        Button(role: .destructive) {
                            Task { await vm.logoutWhatsApp() }
                        } label: {
                            Label("Putuskan Tautan WhatsApp...", systemImage: "rectangle.portrait.and.arrow.right")
                        }
                    } label: {
                        Image(systemName: "square.and.pencil")
                            .font(.system(size: 13.5, weight: .medium))
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    .help("Buat chat baru atau kelola sesi (⌘N)")
                    .accessibilityLabel("Menu percakapan baru")
                }

                // Filter Pills: Semua / Belum Dibaca / Grup / Arsip (sliding spring pill)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(SidebarFilter.allCases) { pill in
                            let isSelected = vm.sidebarFilter == pill
                            Button {
                                withAnimation(.spring(response: 0.28, dampingFraction: 0.82)) {
                                    vm.sidebarFilter = pill
                                }
                            } label: {
                                Text(pill.label)
                                    .font(.system(size: 11.5, weight: isSelected ? .semibold : .regular))
                                    .padding(.horizontal, 9)
                                    .padding(.vertical, 4)
                                    .background {
                                        if isSelected {
                                            Capsule()
                                                .fill(Color.accentColor.opacity(0.18))
                                                .matchedGeometryEffect(id: "activeFilterPill", in: filterPillNS)
                                        } else {
                                            Capsule()
                                                .fill(Color.primary.opacity(0.05))
                                        }
                                    }
                                    .foregroundStyle(isSelected ? Color.accentColor : Color.secondary)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 10)
            .padding(.bottom, 8)

            Divider()

            if vm.isOffline {
                HStack(spacing: 6) {
                    Image(systemName: "wifi.slash")
                        .font(.system(size: 11, weight: .semibold))
                    Text("Menghubungkan ulang WhatsApp...")
                        .font(.system(size: 11, weight: .medium))
                    Spacer()
                    Button("Coba") {
                        Task { await vm.syncNow() }
                    }
                    .buttonStyle(.link)
                    .font(.system(size: 11))
                }
                .foregroundStyle(.orange)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(Color.orange.opacity(0.10))
            }

            if vm.filteredChats.isEmpty {
                VStack(spacing: 10) {
                    Spacer()
                    Image(systemName: vm.sidebarFilter == .archived ? "archivebox" : "lock.bubble")
                        .font(.system(size: 28))
                        .foregroundStyle(.tertiary)
                    Text(vm.chats.isEmpty ? "Menyinkronkan percakapan..." : "Tidak ada chat di filter ini")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(.secondary)
                    if vm.chats.isEmpty {
                        Button("Mulai Chat Baru (⌘N)") {
                            vm.isNewChatSheetPresented = true
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                    Spacer()
                }
                .frame(maxWidth: .infinity)
                .padding()
            } else {
                List(selection: $vm.selectedChatJid) {
                    ForEach(vm.filteredChats, id: \.jid) { chat in
                        ChatRowView(
                            chat: chat,
                            avatar: chat.locked ? nil : vm.avatarImages[chat.jid],
                            typingLabel: chat.locked ? nil : vm.typingByChat[chat.jid],
                            streak: chat.locked ? nil : vm.streaksByChat[chat.jid],
                            titleTag: vm.contactTitles[chat.jid]
                        )
                        .tag(chat.jid)
                        .onAppear {
                            if !chat.locked {
                                vm.requestLazyAvatar(for: chat.jid)
                            }
                        }
                        .contextMenu {
                            Button {
                                vm.openTitleEditor(for: chat)
                            } label: {
                                Label("Atur Title Kontak...", systemImage: "tag")
                            }
                            Divider()
                            Button {
                                Task { await vm.togglePin(chat) }
                            } label: {
                                Label(chat.pinned ? "Lepas Sematan" : "Sematkan Chat", systemImage: chat.pinned ? "pin.slash" : "pin")
                            }

                            Button {
                                Task { await vm.toggleChatLock(chat) }
                            } label: {
                                Label(chat.locked ? "Buka Kunci Touch ID Chat" : "Kunci Chat dengan Touch ID", systemImage: chat.locked ? "lock.open" : "lock.fill")
                            }

                            Button {
                                Task { await vm.toggleUnread(chat) }
                            } label: {
                                Label(chat.unreadCount > 0 ? "Tandai Sudah Dibaca" : "Tandai Belum Dibaca", systemImage: "envelope.badge")
                            }

                            Button {
                                Task { await vm.toggleMute(chat) }
                            } label: {
                                Label(chat.muted ? "Bunyikan Notifikasi" : "Bisukan Chat", systemImage: chat.muted ? "bell" : "bell.slash")
                            }

                            Divider()

                            Button {
                                Task { await vm.toggleArchive(chat) }
                            } label: {
                                Label(chat.archived ? "Keluarkan dari Arsip" : "Arsipkan Chat", systemImage: "archivebox")
                            }
                        }
                    }
                }
                .listStyle(.sidebar)
            }

            Divider()

            HStack(spacing: 8) {
                Circle()
                    .fill(vm.isOffline ? Color.orange : (vm.waSnapshot.phase == "connected" ? Color.green : Color.yellow))
                    .frame(width: 7, height: 7)
                Text(vm.activeAccountLabel)
                    .font(.system(size: 12, weight: .medium))
                    .lineLimit(1)
                if vm.waSnapshot.phase == "syncing" {
                    ProgressView().controlSize(.mini)
                }
                Spacer()
                Button {
                    vm.openVault(tab: "deleted")
                } label: {
                    Image(systemName: "lock.shield")
                        .font(.system(size: 12))
                        .foregroundStyle(Color.secondary)
                }
                .buttonStyle(.plain)
                .help("Safe Vault & Cyber Dossier (⇧⌘E)")

                Button {
                    vm.isPromisesSheetPresented = true
                } label: {
                    Image(systemName: "scope")
                        .font(.system(size: 12))
                        .foregroundStyle(vm.promises.contains(where: { !$0.done }) ? Color.orange : Color.secondary)
                }
                .buttonStyle(.plain)
                .help("Radar Janji & Pengingat Offline")

                Button {
                    vm.isSettingsSheetPresented = true
                } label: {
                    Image(systemName: "gearshape")
                        .font(.system(size: 12))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("Pengaturan Fitur Unik, API & Webhook (⌘,)")

                Button {
                    syncBounceCount += 1
                    Task { await vm.syncNow() }
                } label: {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .font(.system(size: 12))
                        .symbolEffect(.bounce, value: syncBounceCount)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("Sinkronkan Sekarang (⌘R)")

                Button {
                    lockManager.lockNow()
                } label: {
                    Image(systemName: "lock.fill")
                        .font(.system(size: 12))
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                .help("Kunci Aplikasi (⇧⌘L)")
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(.ultraThinMaterial)
        }
    }
}

private struct ChatRowView: View {
    let chat: WaChat
    let avatar: NSImage?
    let typingLabel: String?
    let streak: WaStreakInfo?
    let titleTag: ContactTitleTag?

    var body: some View {
        HStack(spacing: 10) {
            ZStack {
                if let avatar {
                    Image(nsImage: avatar)
                        .resizable()
                        .scaledToFill()
                        .frame(width: 36, height: 36)
                        .clipShape(Circle())
                } else {
                    Circle()
                        .fill(KilatTheme.avatarTint(for: chat.title))
                        .frame(width: 36, height: 36)
                    if chat.isGroup {
                        Image(systemName: "person.3.fill")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.white)
                    } else {
                        Text(KilatTheme.initials(from: chat.title))
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.white)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Text(chat.title)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)

                    if let titleTag {
                        ContactTitleBadgeView(tag: titleTag, compact: true)
                    }

                    if let st = streak, st.currentDays > 0 {
                        HStack(spacing: 2) {
                            Image(systemName: st.atRisk ? "hourglass" : "flame.fill")
                                .font(.system(size: 8.5, weight: .bold))
                            Text("\(st.currentDays)")
                                .font(.system(size: 9.5, weight: .bold))
                                .monospacedDigit()
                        }
                        .foregroundStyle(st.atRisk ? Color.orange : Color(red: 1.0, green: 0.38, blue: 0.08))
                        .padding(.horizontal, 4.5)
                        .padding(.vertical, 1)
                        .background(Capsule().fill(Color.orange.opacity(0.14)))
                        .help(st.atRisk ? "Balas hari ini" : "Streak \(st.currentDays) hr")
                    }

                    Spacer()

                    Text(KilatTheme.formatRelativeTimestamp(epochMs: chat.lastMessageAt > 0 ? chat.lastMessageAt : nil))
                        .font(.system(size: 11))
                        .monospacedDigit()
                        .foregroundStyle(chat.unreadCount > 0 ? Color.accentColor : Color.secondary)
                }

                HStack(spacing: 5) {
                    if let typing = typingLabel {
                        Text(typing)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Color.green)
                            .lineLimit(1)
                    } else if chat.locked {
                        Label("Chat terkunci Touch ID", systemImage: "lock.fill")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                    } else {
                        let previewText: String = {
                            guard let p = chat.lastPreview, !p.isEmpty else {
                                return "Percakapan terenkripsi E2EE"
                            }
                            let clean = KilatTogetherProtocol.friendlyPreview(for: p)
                            return chat.lastFromMe ? "Anda: \(clean)" : clean
                        }()
                        Text(previewText)
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }

                    Spacer()

                    if chat.muted {
                        Image(systemName: "bell.slash.fill")
                            .font(.system(size: 9.5))
                            .foregroundStyle(.tertiary)
                    }
                    if chat.pinned {
                        Image(systemName: "pin.fill")
                            .font(.system(size: 9.5))
                            .foregroundStyle(.secondary)
                    }
                    if chat.unreadCount > 0 {
                        Text("\(chat.unreadCount)")
                            .font(.system(size: 10.5, weight: .bold))
                            .monospacedDigit()
                            .foregroundStyle(.white)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1.5)
                            .background(Capsule().fill(chat.muted ? Color.secondary : Color.accentColor))
                            .transition(.scale.combined(with: .opacity))
                    }
                }
            }
        }
        .padding(.vertical, 3)
    }
}
