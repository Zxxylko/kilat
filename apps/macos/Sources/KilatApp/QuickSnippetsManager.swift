import Foundation
import SwiftUI

struct QuickSnippet: Identifiable, Codable, Equatable {
    var id: UUID = UUID()
    var shortcut: String // e.g. "rek", "alamat", "ok" (without leading '/')
    var title: String
    var body: String
}

/// Lightweight local Quick Snippets store persisted in UserDefaults (0 MB extra RAM).
enum QuickSnippetsStore {
    private static let key = "kilat.quick_snippets.v1"

    static let defaults: [QuickSnippet] = [
        QuickSnippet(shortcut: "halo", title: "Sapaan Cepat", body: "Halo, ada yang bisa saya bantu?"),
        QuickSnippet(shortcut: "otw", title: "Sedang Di Jalan", body: "Siap, saya sedang menuju lokasi."),
        QuickSnippet(shortcut: "ok", title: "Konfirmasi", body: "Oke, sudah saya terima. Terima kasih.")
    ]

    static func load() -> [QuickSnippet] {
        guard let data = UserDefaults.standard.data(forKey: key),
              let decoded = try? JSONDecoder().decode([QuickSnippet].self, from: data),
              !decoded.isEmpty else {
            return defaults
        }
        return decoded
    }

    static func save(_ items: [QuickSnippet]) {
        if let data = try? JSONEncoder().encode(items) {
            UserDefaults.standard.set(data, forKey: key)
        }
    }
}

struct SnippetsManagerSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Quick Snippets (/)", systemImage: "text.badge.plus")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isSnippetsSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Ketik `/` diikuti shortcut di kotak pesan (contoh: `/halo`) lalu tekan Enter atau pilih dari daftar untuk mengganti jadi teks lengkap.")
                .font(.caption)
                .foregroundStyle(.secondary)

            List {
                ForEach(vm.quickSnippets) { s in
                    HStack(alignment: .top, spacing: 10) {
                        Text("/\(s.shortcut)")
                            .font(.system(size: 12, weight: .semibold, design: .monospaced))
                            .foregroundStyle(Color.accentColor)
                            .frame(width: 82, alignment: .leading)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(s.title)
                                .font(.system(size: 12.5, weight: .medium))
                            Text(s.body)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                        }
                        Spacer()
                        Button {
                            vm.insertSnippet(s)
                            vm.isSnippetsSheetPresented = false
                        } label: {
                            Text("Pakai")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                        Button(role: .destructive) {
                            vm.deleteSnippet(s)
                        } label: {
                            Image(systemName: "trash")
                        }
                        .buttonStyle(.borderless)
                    }
                    .padding(.vertical, 3)
                }
            }
            .frame(height: 180)

            Divider()

            Text("Tambah Snippet Baru")
                .font(.system(size: 12, weight: .semibold))

            HStack(spacing: 8) {
                TextField("shortcut (tanpa /)", text: $vm.newSnippetShortcut)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 140)
                TextField("Judul singkat", text: $vm.newSnippetTitle)
                    .textFieldStyle(.roundedBorder)
            }

            TextField("Isi teks lengkap...", text: $vm.newSnippetBody, axis: .vertical)
                .lineLimit(2...4)
                .textFieldStyle(.roundedBorder)

            HStack {
                Spacer()
                Button("Tambah") {
                    vm.addSnippet()
                }
                .buttonStyle(.borderedProminent)
                .disabled(
                    vm.newSnippetShortcut.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    || vm.newSnippetBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
        }
        .padding(18)
        .frame(width: 500)
    }
}
