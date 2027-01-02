import AppKit
import KilatCore
import SwiftUI
import UniformTypeIdentifiers

/// Dedicated, Touch-ID-gated Vault & Cyber Transparency Dossier (`⇧⌘V`).
/// Pure SF Symbols, zero emojis, zero idle RAM overhead.
struct VaultViewerSheet: View {
    @ObservedObject var vm: KilatViewModel

    private let tabs: [(id: String, title: String, icon: String)] = [
        ("deleted", "Dihapus", "trash.slash"),
        ("edited", "Diedit", "pencil.and.outline"),
        ("evidence", "Bukti", "bookmark.fill"),
        ("dossier", "Dossier", "person.text.rectangle")
    ]

    var body: some View {
        VStack(spacing: 0) {
            headerBar
            Divider()

            if !vm.isVaultUnlocked {
                lockedGateView
            } else {
                tabBar
                Divider()
                if vm.vaultActiveTab == "dossier" {
                    dossierTabView
                } else {
                    itemsListView
                }
            }
        }
        .frame(width: 680, height: 520)
        .task {
            if !vm.isVaultUnlocked {
                await vm.authenticateVaultAccess()
            } else {
                await vm.reloadVaultItems()
            }
        }
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            Image(systemName: "lock.shield.fill")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(Color.accentColor)
            VStack(alignment: .leading, spacing: 1) {
                Text("Safe Vault & Cyber Dossier")
                    .font(.system(size: 14, weight: .semibold))
                Text("Terenkripsi SQLCipher AES-256 · 100% Lokal")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            if vm.isVaultUnlocked && vm.vaultActiveTab != "dossier" {
                Button {
                    vm.exportVaultReportToFile()
                } label: {
                    Label("Ekspor (.txt)", systemImage: "square.and.arrow.up")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(vm.vaultItems.isEmpty)
            }
            Button("Tutup") {
                vm.isVaultUnlocked = false
                vm.isVaultSheetPresented = false
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }

    private var lockedGateView: some View {
        VStack(spacing: 14) {
            Spacer()
            Image(systemName: "touchid")
                .font(.system(size: 42))
                .foregroundStyle(Color.accentColor)
            Text("Brankas Terkunci")
                .font(.system(size: 16, weight: .semibold))
            Text("Gunakan Touch ID atau password Mac untuk membuka pesan yang dihapus, riwayat edit, bukti, dan dossier pengirim.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 360)
            Button {
                Task { await vm.authenticateVaultAccess() }
            } label: {
                Label("Buka dengan Touch ID", systemImage: "lock.open.fill")
            }
            .buttonStyle(.borderedProminent)
            Spacer()
        }
        .padding(24)
    }

    private var tabBar: some View {
        HStack(spacing: 8) {
            ForEach(tabs, id: \.id) { tab in
                let active = vm.vaultActiveTab == tab.id
                Button {
                    vm.vaultActiveTab = tab.id
                    if tab.id == "dossier" {
                        Task { await vm.reloadActiveDossier() }
                    } else {
                        Task { await vm.reloadVaultItems() }
                    }
                } label: {
                    Label(tab.title, systemImage: tab.icon)
                        .font(.system(size: 12, weight: active ? .semibold : .regular))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(
                            Capsule().fill(active ? Color.accentColor.opacity(0.16) : Color.clear)
                        )
                        .foregroundStyle(active ? Color.accentColor : Color.secondary)
                }
                .buttonStyle(.plain)
            }
            Spacer()
            if vm.vaultActiveTab != "dossier" {
                TextField("Cari di brankas...", text: $vm.vaultSearchQuery)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 190)
                    .onSubmit { Task { await vm.reloadVaultItems() } }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    private var itemsListView: some View {
        Group {
            if vm.vaultItems.isEmpty {
                VStack(spacing: 8) {
                    Spacer()
                    Image(systemName: "tray")
                        .font(.system(size: 28))
                        .foregroundStyle(.secondary)
                    Text("Belum ada data di tab ini.")
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                    Spacer()
                }
            } else {
                List(vm.vaultItems, id: \.timestamp) { item in
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(spacing: 8) {
                            Text(item.chatTitle)
                                .font(.system(size: 12.5, weight: .semibold))
                            if !item.senderName.isEmpty && item.senderName != item.chatTitle {
                                Text("· \(item.senderName)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(item.tag)
                                .font(.system(size: 10, weight: .semibold))
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(Capsule().fill(tagColor(item.kind).opacity(0.15)))
                                .foregroundStyle(tagColor(item.kind))
                            Text(VaultViewerSheet.formatShortTs(item.timestamp))
                                .font(.system(size: 10.5))
                                .foregroundStyle(.secondary)
                        }

                        if let mk = item.mediaKind {
                            HStack(spacing: 8) {
                                Label(
                                    item.mediaFileName ?? "Media (\(mk))",
                                    systemImage: mk == "image" || mk == "sticker" ? "photo" : (mk == "video" || mk == "ptv" ? "video" : "doc")
                                )
                                .font(.system(size: 11.5, weight: .medium))
                                .foregroundStyle(.secondary)
                                Spacer()
                                Button(mk == "image" || mk == "sticker" ? "Lihat Foto" : (mk == "video" || mk == "ptv" ? "Putar Video" : "Buka File")) {
                                    Task { await vm.openVaultMedia(item) }
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.mini)
                            }
                        }

                        if item.kind == "edited" {
                            Text("Sebelum: \(item.originalText)")
                                .font(.system(size: 12))
                                .foregroundStyle(.orange)
                                .textSelection(.enabled)
                            Text("Sesudah: \(item.currentText)")
                                .font(.system(size: 12))
                                .foregroundStyle(.primary)
                                .textSelection(.enabled)
                        } else {
                            Text(item.originalText.isEmpty ? item.currentText : item.originalText)
                                .font(.system(size: 12.5))
                                .foregroundStyle(.primary)
                                .textSelection(.enabled)
                        }

                        if !item.note.isEmpty {
                            Text("Catatan: \(item.note)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }

                        if item.kind == "evidence" {
                            HStack {
                                Spacer()
                                Button("Hapus dari Bukti", role: .destructive) {
                                    Task { await vm.removeEvidence(item) }
                                }
                                .buttonStyle(.link)
                                .font(.caption2)
                            }
                        }
                    }
                    .padding(.vertical, 4)
                }
            }
        }
    }

    private var dossierTabView: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let chat = vm.selectedChat, let d = vm.activeSenderDossier {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(chat.title)
                                .font(.system(size: 15, weight: .semibold))
                            Text("\(KilatViewModel.formatPhoneOrJid(d.chatJid)) · \(d.countryHint)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .textSelection(.enabled)
                        }
                        Spacer()
                        Button("Segarkan") {
                            Task { await vm.reloadActiveDossier() }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }

                    HStack(spacing: 10) {
                        statCard(title: "Total Pesan", value: "\(d.totalMessages)")
                        statCard(title: "Dihapus", value: "\(d.deletedCount)")
                        statCard(title: "Diedit", value: "\(d.editedCount)")
                        statCard(title: "Tautan", value: "\(d.linkCount)")
                    }

                    if !d.notes.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Label("Catatan Perilaku Lokal", systemImage: "exclamationmark.shield")
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundStyle(.orange)
                            ForEach(d.notes, id: \.self) { n in
                                Text("• \(n)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: 8).fill(Color.orange.opacity(0.08)))
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Label("Grup Bersama (\(d.mutualGroupNames.count))", systemImage: "person.3")
                            .font(.system(size: 12, weight: .semibold))
                        if d.mutualGroupNames.isEmpty {
                            Text("Tidak ada grup bersama yang tercatat.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            Text(d.mutualGroupNames.joined(separator: " • "))
                                .font(.caption)
                                .foregroundStyle(.primary)
                        }
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Label("Riwayat Perubahan Nama (\(d.nameHistory.count))", systemImage: "clock.arrow.circlepath")
                            .font(.system(size: 12, weight: .semibold))
                        if d.nameHistory.isEmpty {
                            Text("Belum ada riwayat perubahan nama.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(d.nameHistory, id: \.recordedAt) { entry in
                                HStack {
                                    Text(entry.name)
                                        .font(.system(size: 12, weight: .medium))
                                    Text("(\(entry.source))")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Text(VaultViewerSheet.formatShortTs(entry.recordedAt))
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                                .padding(.vertical, 2)
                            }
                        }
                    }
                } else {
                    Text("Pilih percakapan di sidebar terlebih dahulu untuk melihat Dossier transparansi pengirim.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .padding(.top, 30)
                }
            }
            .padding(16)
        }
    }

    private func statCard(title: String, value: String) -> some View {
        VStack(spacing: 2) {
            Text(value)
                .font(.system(size: 16, weight: .bold))
            Text(title)
                .font(.caption2)
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 8).fill(Color.primary.opacity(0.05)))
    }

    private func tagColor(_ kind: String) -> Color {
        switch kind {
        case "deleted": return .red
        case "edited": return .orange
        default: return .accentColor
        }
    }

    static func formatShortTs(_ ms: Int64) -> String {
        guard ms > 0 else { return "" }
        let d = Date(timeIntervalSince1970: Double(ms) / 1000.0)
        let f = DateFormatter()
        f.dateFormat = "dd MMM HH:mm"
        return f.string(from: d)
    }
}

/// Safe Link X-Ray sheet (100% offline by default, opt-in 1-click redirect check).
struct LinkXRaySheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Safe Link X-Ray", systemImage: "link.badge.plus")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.activeLinkXRay = nil }
                    .buttonStyle(.borderless)
            }

            if let report = vm.activeLinkXRay {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Tautan:")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(report.rawUrl)
                        .font(.system(size: 11.5, design: .monospaced))
                        .textSelection(.enabled)
                        .lineLimit(3)
                }

                HStack(spacing: 12) {
                    Label(
                        report.isHttps ? "HTTPS Aman" : "HTTP Tidak Aman",
                        systemImage: report.isHttps ? "lock.fill" : "lock.open.fill"
                    )
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(report.isHttps ? .green : .red)

                    Text("Host: \(report.host)")
                        .font(.system(size: 11.5, design: .monospaced))
                        .foregroundStyle(.secondary)
                }

                if let finalUrl = report.finalUrl {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Tujuan Akhir (Redirect):")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(finalUrl)
                            .font(.system(size: 11.5, design: .monospaced))
                            .textSelection(.enabled)
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: 7).fill(Color.blue.opacity(0.08)))
                }

                if report.flags.isEmpty {
                    Label("Tidak ditemukan indikasi mencurigakan secara offline.", systemImage: "checkmark.shield.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                } else {
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(report.flags, id: \.self) { f in
                            Label(f, systemImage: "exclamationmark.triangle.fill")
                                .font(.caption)
                                .foregroundStyle(.orange)
                        }
                    }
                }

                HStack {
                    Button {
                        Task { await vm.checkLinkRedirectOptIn() }
                    } label: {
                        if vm.isCheckingRedirect {
                            ProgressView().controlSize(.mini)
                        } else {
                            Label("Cek Redirect (Opt-In)", systemImage: "arrow.triangle.turn.up.right.diamond")
                        }
                    }
                    .buttonStyle(.bordered)
                    .disabled(vm.isCheckingRedirect)

                    Spacer()

                    Button("Buka di Browser") {
                        if let url = URL(string: report.finalUrl ?? report.rawUrl) {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
        }
        .padding(18)
        .frame(width: 480)
    }
}

/// Offline Attachment X-Ray sheet (SHA-256 fingerprint, magic bytes, double-extension warning).
struct AttachmentXRaySheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Attachment X-Ray (Offline)", systemImage: "doc.viewfinder")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.activeAttachmentXRay = nil }
                    .buttonStyle(.borderless)
            }

            if let report = vm.activeAttachmentXRay {
                Text(report.fileName)
                    .font(.system(size: 13, weight: .semibold))

                HStack(spacing: 16) {
                    Text("Isi Asli: \(report.detectedType)")
                        .font(.caption.weight(.medium))
                    Text("Ukuran: \(KilatTheme.formatByteCount(Int64(report.sizeBytes)))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                VStack(alignment: .leading, spacing: 3) {
                    Text("SHA-256 Fingerprint:")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(report.sha256Hex)
                        .font(.system(size: 10.5, design: .monospaced))
                        .textSelection(.enabled)
                        .lineLimit(2)
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.05)))

                if report.warnings.isEmpty {
                    Label("Header file cocok dengan ekstensinya dan tidak terdeteksi berbahaya.", systemImage: "checkmark.shield.fill")
                        .font(.caption)
                        .foregroundStyle(.green)
                } else {
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(report.warnings, id: \.self) { w in
                            Label(w, systemImage: "exclamationmark.triangle.fill")
                                .font(.caption)
                                .foregroundStyle(.red)
                        }
                    }
                }

                HStack {
                    Button("Salin Hash SHA-256") {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(report.sha256Hex, forType: .string)
                    }
                    .buttonStyle(.bordered)

                    Button("Cek Hash di VirusTotal") {
                        if let url = URL(string: "https://www.virustotal.com/gui/file/\(report.sha256Hex)") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .buttonStyle(.borderedProminent)
                }
                .font(.caption)

                Text("Catatan: Tidak ada isi file yang diunggah — hanya hash SHA-256 yang dibuka manual jika kamu memilih VirusTotal.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(18)
        .frame(width: 480)
    }
}

/// Modal showing previous versions of an edited message.
struct EditHistorySheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Riwayat Edit Pesan", systemImage: "clock.arrow.circlepath")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isEditHistorySheetPresented = false }
                    .buttonStyle(.borderless)
            }

            if vm.activeEditRevisions.isEmpty {
                Text("Belum ada versi sebelumnya yang tercatat untuk pesan ini.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                List(vm.activeEditRevisions, id: \.editedAt) { rev in
                    VStack(alignment: .leading, spacing: 3) {
                        Text(VaultViewerSheet.formatShortTs(rev.editedAt))
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                        Text(rev.oldBody)
                            .font(.system(size: 12.5))
                            .textSelection(.enabled)
                    }
                    .padding(.vertical, 3)
                }
                .frame(height: 220)
            }
        }
        .padding(18)
        .frame(width: 440)
    }
}

/// Modal to bookmark a message into Evidence Vault with a tag and note.
struct SaveEvidenceSheet: View {
    @ObservedObject var vm: KilatViewModel
    private let tags = ["Penting", "Keuangan", "Janji", "Darurat"]

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Simpan ke Brankas Bukti", systemImage: "bookmark.fill")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isSaveEvidenceSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Picker("Label", selection: $vm.draftEvidenceTag) {
                ForEach(tags, id: \.self) { t in
                    Text(t).tag(t)
                }
            }
            .pickerStyle(.segmented)

            TextField("Catatan singkat (opsional)", text: $vm.draftEvidenceNote)
                .textFieldStyle(.roundedBorder)

            HStack {
                Spacer()
                Button("Batal") { vm.isSaveEvidenceSheetPresented = false }
                    .buttonStyle(.bordered)
                Button("Simpan") {
                    Task { await vm.confirmSaveEvidence() }
                }
                .buttonStyle(.borderedProminent)
            }
        }
        .padding(18)
        .frame(width: 420)
    }
}
