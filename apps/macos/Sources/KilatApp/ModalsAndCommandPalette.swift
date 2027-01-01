import KilatCore
import SwiftUI

// MARK: - Command Palette (`Cmd+K`) with Instant Offline SQLCipher FTS5 Search

struct CommandPaletteSheet: View {
    @ObservedObject var vm: KilatViewModel
    @ObservedObject var lockManager: AppLockManager

    @FocusState private var isSearchFocused: Bool

    private var matchingChats: [WaChat] {
        let q = vm.paletteQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return Array(vm.filteredChats.prefix(5)) }
        return vm.chats.filter {
            $0.title.lowercased().contains(q) || $0.jid.lowercased().contains(q)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(.secondary)

                TextField("Loncat ke kontak, perintah cepat, atau cari pesan FTS5...", text: $vm.paletteQuery)
                    .textFieldStyle(.plain)
                    .font(.system(size: 14))
                    .focused($isSearchFocused)
                    .onChange(of: vm.paletteQuery) { _, newValue in
                        Task { await vm.runGlobalFtsSearch(newValue) }
                    }

                Button("Esc") {
                    vm.isCommandPalettePresented = false
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            .padding(14)

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if !matchingChats.isEmpty {
                        sectionHeader("Percakapan")
                        ForEach(matchingChats.prefix(8), id: \.jid) { chat in
                            Button {
                                vm.selectedChatJid = chat.jid
                                vm.isCommandPalettePresented = false
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: chat.isGroup ? "person.3.fill" : "person.circle.fill")
                                        .foregroundStyle(Color.accentColor)
                                    Text(chat.title)
                                        .font(.system(size: 13, weight: .medium))
                                    if !chat.isGroup {
                                        Text(KilatViewModel.formatPhoneOrJid(chat.jid))
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Text("Buka").font(.caption).foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    if !vm.globalSearchHits.isEmpty {
                        sectionHeader("Hasil Pencarian Offline (SQLCipher FTS5)")
                        ForEach(vm.globalSearchHits, id: \.messageId) { hit in
                            Button {
                                vm.selectedChatJid = hit.chatJid
                                vm.isCommandPalettePresented = false
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(hit.chatTitle) · \(hit.senderName)")
                                        .font(.system(size: 11.5, weight: .semibold))
                                        .foregroundStyle(.secondary)
                                    Text(hit.bodyText)
                                        .font(.system(size: 12.5))
                                        .lineLimit(1)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.04)))
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    sectionHeader("Tindakan Cepat")
                    paletteAction(icon: "plus.bubble", title: "Chat WhatsApp Baru (Nomor HP)", shortcut: "⌘N") {
                        vm.isCommandPalettePresented = false
                        vm.isNewChatSheetPresented = true
                    }
                    paletteAction(icon: "sidebar.right", title: "Toggle Panel Info & Media", shortcut: "⌘I") {
                        vm.isInspectorPresented.toggle()
                        vm.isCommandPalettePresented = false
                    }
                    paletteAction(icon: "circle.lefthalf.filled", title: "Ganti Tema (System / Light / Dark)", shortcut: "") {
                        let all = AppearancePreference.allCases
                        if let idx = all.firstIndex(of: vm.appearance) {
                            vm.appearance = all[(idx + 1) % all.count]
                        }
                        vm.isCommandPalettePresented = false
                    }
                    paletteAction(icon: "rectangle.portrait.and.arrow.right", title: "Putuskan Tautan WhatsApp (Logout)", shortcut: "") {
                        vm.isCommandPalettePresented = false
                        Task { await vm.logoutWhatsApp() }
                    }
                    paletteAction(icon: "lock.fill", title: "Kunci Aplikasi Sekarang", shortcut: "⇧⌘L") {
                        vm.isCommandPalettePresented = false
                        lockManager.lockNow()
                    }
                }
                .padding(14)
            }
            .frame(maxHeight: 360)
        }
        .frame(width: 520)
        .background(.regularMaterial)
        .onAppear { isSearchFocused = true }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text.uppercased())
            .font(.system(size: 10.5, weight: .semibold))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 6)
    }

    private func paletteAction(icon: String, title: String, shortcut: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: icon).frame(width: 18).foregroundStyle(.secondary)
                Text(title).font(.system(size: 13))
                Spacer()
                if !shortcut.isEmpty {
                    Text(shortcut)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - New WhatsApp Chat Sheet (`Cmd+N`)

struct NewDirectChatSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label("Mulai Chat WhatsApp Baru", systemImage: "lock.bubble.fill")
                .font(.system(size: 15, weight: .semibold))

            VStack(alignment: .leading, spacing: 4) {
                Text("Nomor WhatsApp Tujuan")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                TextField("contoh: 081234567890 atau +6281234567890", text: $vm.newChatPhone)
                    .textFieldStyle(.roundedBorder)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text("Pesan Pertama (opsional)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                TextField("Tulis pesan...", text: $vm.newChatMessage)
                    .textFieldStyle(.roundedBorder)
            }

            HStack {
                Spacer()
                Button("Batal") { vm.isNewChatSheetPresented = false }
                Button("Buka Chat") {
                    Task {
                        if await vm.startNewDirectChat(phone: vm.newChatPhone, firstMessage: vm.newChatMessage) {
                            vm.newChatPhone = ""
                            vm.newChatMessage = ""
                            vm.isNewChatSheetPresented = false
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.isBusy || vm.newChatPhone.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 430)
    }
}

// MARK: - Touch ID / Password App Lock Overlay (`Cmd+Shift+L`)

struct AppLockOverlayView: View {
    @ObservedObject var lockManager: AppLockManager

    var body: some View {
        ZStack {
            Rectangle().fill(.ultraThickMaterial).ignoresSafeArea()

            VStack(spacing: 14) {
                Image(systemName: "lock.laptopcomputer")
                    .font(.system(size: 42, weight: .medium))
                    .foregroundStyle(Color.accentColor)

                Text("Kilat Terkunci")
                    .font(.system(size: 20, weight: .semibold))

                Text("Gunakan Touch ID atau kata sandi macOS untuk mengakses pesan terenkripsi Anda.")
                    .font(.system(size: 12.5))
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 320)

                if let err = lockManager.authError {
                    Text(err).font(.caption).foregroundStyle(.red)
                }

                Button {
                    Task { await lockManager.unlockWithBiometricsOrPassword() }
                } label: {
                    Label("Buka dengan Touch ID / Password", systemImage: "touchid")
                        .font(.system(size: 13, weight: .semibold))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 4)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .keyboardShortcut(.defaultAction)
            }
            .padding(28)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Color(nsColor: .windowBackgroundColor).opacity(0.85)))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.primary.opacity(0.1), lineWidth: 1))
        }
    }
}
