import Foundation
import KilatCore
import SwiftUI

struct OcrIndexEntry: Identifiable, Codable, Equatable {
    var id: String { "\(chatJid)|\(messageId)" }
    let chatJid: String
    let chatTitle: String
    let messageId: String
    let text: String
    let indexedAt: Int64
}

/// Lightweight offline OCR text index backed by a capped JSON file (max 400 entries).
/// Lets users search text inside received screenshots/receipts/images instantly via Apple Vision.
final class OcrSearchIndex {
    private let fileURL: URL
    private var entries: [OcrIndexEntry] = []
    private let maxEntries = 400

    init(dataDirectoryPath: String) {
        self.fileURL = URL(fileURLWithPath: dataDirectoryPath, isDirectory: true)
            .appendingPathComponent("ocr_index.json")
        load()
    }

    private func load() {
        guard let data = try? Data(contentsOf: fileURL),
              let decoded = try? JSONDecoder().decode([OcrIndexEntry].self, from: data) else {
            return
        }
        entries = decoded
    }

    private func persist() {
        if entries.count > maxEntries {
            entries = Array(entries.suffix(maxEntries))
        }
        guard let data = try? JSONEncoder().encode(entries) else { return }
        try? data.write(to: fileURL, options: .atomic)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: fileURL.path)
    }

    func contains(chatJid: String, messageId: String) -> Bool {
        entries.contains { $0.chatJid == chatJid && $0.messageId == messageId }
    }

    func record(chatJid: String, chatTitle: String, messageId: String, text: String) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return }
        entries.removeAll { $0.chatJid == chatJid && $0.messageId == messageId }
        entries.append(
            OcrIndexEntry(
                chatJid: chatJid,
                chatTitle: chatTitle,
                messageId: messageId,
                text: String(clean.prefix(1200)),
                indexedAt: Int64(Date().timeIntervalSince1970 * 1000)
            )
        )
        persist()
    }

    func search(_ query: String) -> [OcrIndexEntry] {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty {
            return entries.reversed()
        }
        return entries.reversed().filter {
            $0.text.lowercased().contains(q) || $0.chatTitle.lowercased().contains(q)
        }
    }
}

struct OcrPhotoSearchSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Cari Teks di Dalam Foto (Offline OCR)", systemImage: "text.viewfinder")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isOcrSearchSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            HStack(spacing: 8) {
                TextField("Cari nomor resi, nominal struk, atau teks screenshot...", text: $vm.ocrSearchQuery)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { vm.runOcrSearch() }
                Button("Cari") { vm.runOcrSearch() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }

            if vm.ocrSearchResults.isEmpty {
                VStack(spacing: 6) {
                    Spacer()
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 26))
                        .foregroundStyle(.secondary)
                    Text("Belum ada hasil OCR. Gambar otomatis diindeks saat kamu membuka chat atau memindai OCR di Lightbox.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 380)
                    Spacer()
                }
                .frame(maxWidth: .infinity)
                .frame(height: 220)
            } else {
                List(vm.ocrSearchResults) { entry in
                    VStack(alignment: .leading, spacing: 3) {
                        HStack {
                            Text(entry.chatTitle)
                                .font(.system(size: 12.5, weight: .semibold))
                            Spacer()
                            Button("Buka Chat") {
                                vm.selectedChatJid = entry.chatJid
                                vm.isOcrSearchSheetPresented = false
                            }
                            .buttonStyle(.link)
                            .font(.caption)
                        }
                        Text(entry.text)
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .lineLimit(3)
                            .textSelection(.enabled)
                    }
                    .padding(.vertical, 3)
                }
                .frame(height: 240)
            }
        }
        .padding(18)
        .frame(width: 520)
        .onAppear {
            vm.runOcrSearch()
        }
    }
}
