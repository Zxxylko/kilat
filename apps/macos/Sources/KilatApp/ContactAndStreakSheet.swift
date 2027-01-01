import KilatCore
import SwiftUI

// MARK: - 12-Week (84-Day) Api Streak Activity Heatmap

struct StreakHeatmapView: View {
    let counts: [UInt32]

    private let columns = 12
    private let rows = 7

    var body: some View {
        let padded: [UInt32] = {
            if counts.count >= 84 { return Array(counts.suffix(84)) }
            return Array(repeating: 0, count: 84 - counts.count) + counts
        }()

        HStack(spacing: 3) {
            ForEach(0..<columns, id: \.self) { col in
                VStack(spacing: 3) {
                    ForEach(0..<rows, id: \.self) { row in
                        let idx = col * rows + row
                        let val = padded[idx]
                        RoundedRectangle(cornerRadius: 2.5, style: .continuous)
                            .fill(colorForCount(val))
                            .frame(width: 12, height: 12)
                            .help("\(val) pesan")
                    }
                }
            }
        }
        .accessibilityLabel("Heatmap aktivitas chat 12 minggu terakhir")
    }

    private func colorForCount(_ count: UInt32) -> Color {
        switch count {
        case 0: return Color.primary.opacity(0.07)
        case 1...3: return Color.orange.opacity(0.32)
        case 4...10: return Color.orange.opacity(0.58)
        case 11...25: return Color.orange.opacity(0.80)
        default: return Color(red: 1.0, green: 0.36, blue: 0.08)
        }
    }
}

// MARK: - Save Contact (Sync to Phone) + Private Memory Card Sheet

struct SaveContactSheet: View {
    @ObservedObject var vm: KilatViewModel
    let chat: WaChat
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(chat.isGroup ? "Edit Info Grup & Catatan Memori" : "Simpan Kontak ke HP & Catatan", systemImage: "person.crop.circle.badge.plus")
                .font(.system(size: 15, weight: .semibold))

            Text(chat.isGroup ? "Nama & catatan memori disimpan eksklusif & terenkripsi di Mac ini." : "Nama langsung disimpan lokal di Mac (SQLCipher) dan disinkronkan ke kontak WhatsApp di HP Anda.")
                .font(.caption)
                .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 4) {
                Text(chat.isGroup ? "Nama Grup Lokal" : "Nama Lengkap (Sync ke HP)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                TextField("Contoh: Budi Santoso", text: $vm.editContactName)
                    .textFieldStyle(.roundedBorder)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text("Catatan Memori Rahasia (Opsional)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                TextField("Contoh: Suka kopi susu · Ultah 12 Mei", text: $vm.editMemoryNote, axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(2...4)
            }

            Toggle("Sematkan catatan sebagai banner tipis di header chat", isOn: $vm.editMemoryPinBanner)
                .font(.system(size: 12.5))

            HStack {
                Spacer()
                Button("Batal") { dismiss() }
                Button("Simpan & Sinkronkan") {
                    Task {
                        if await vm.saveContactAndMemory(for: chat) {
                            dismiss()
                        }
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.isBusy || vm.editContactName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 430)
    }
}

// MARK: - Promise & Task Auto-Radar Sheet

struct PromisesRadarSheet: View {
    @ObservedObject var vm: KilatViewModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Label("Radar Janji & Pengingat (Offline)", systemImage: "scope")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }
            .padding(16)

            Divider()

            if vm.promises.isEmpty {
                VStack(spacing: 10) {
                    Spacer()
                    Image(systemName: "checkmark.seal")
                        .font(.system(size: 32))
                        .foregroundStyle(.tertiary)
                    Text("Belum ada janji terdeteksi.")
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    Text("Kilat otomatis mendeteksi kalimat seperti \"besok\", \"deadline\", \"transfer\", atau Anda bisa klik kanan pesan → Simpan ke Radar Janji.")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 340)
                    Spacer()
                }
                .padding()
            } else {
                ScrollView {
                    VStack(spacing: 8) {
                        ForEach(vm.promises, id: \.id) { item in
                            HStack(alignment: .top, spacing: 10) {
                                Button {
                                    Task { await vm.togglePromiseDone(item) }
                                } label: {
                                    Image(systemName: item.done ? "checkmark.circle.fill" : "circle")
                                        .font(.system(size: 16))
                                        .foregroundStyle(item.done ? .green : .secondary)
                                }
                                .buttonStyle(.plain)

                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 6) {
                                        Text(item.chatTitle)
                                            .font(.system(size: 12, weight: .semibold))
                                        if !item.dueHint.isEmpty {
                                            Text(item.dueHint)
                                                .font(.system(size: 10, weight: .semibold))
                                                .padding(.horizontal, 6)
                                                .padding(.vertical, 1.5)
                                                .background(Capsule().fill(Color.orange.opacity(0.16)))
                                                .foregroundStyle(.orange)
                                        }
                                        Spacer()
                                        Button {
                                            vm.selectedChatJid = item.chatJid
                                            dismiss()
                                        } label: {
                                            Text("Buka Chat")
                                                .font(.caption)
                                        }
                                        .buttonStyle(.link)

                                        Button {
                                            Task { await vm.deletePromise(id: item.id) }
                                        } label: {
                                            Image(systemName: "trash")
                                                .font(.system(size: 11))
                                                .foregroundStyle(.secondary)
                                        }
                                        .buttonStyle(.plain)
                                    }

                                    Text(item.summary)
                                        .font(.system(size: 12.5))
                                        .strikethrough(item.done)
                                        .foregroundStyle(item.done ? .secondary : .primary)
                                }
                            }
                            .padding(10)
                            .background(RoundedRectangle(cornerRadius: 10).fill(Color(nsColor: .controlBackgroundColor)))
                        }
                    }
                    .padding(14)
                }
            }
        }
        .frame(width: 500, height: 420)
        .onAppear {
            Task { await vm.refreshPromises() }
        }
    }
}

// MARK: - Kilas Balik Hari Ini ("On This Day")

struct OnThisDaySheet: View {
    @ObservedObject var vm: KilatViewModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Label("Kilas Balik Obrolan", systemImage: "clock.arrow.circlepath")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }
            .padding(16)

            Divider()

            if vm.onThisDayMessages.isEmpty {
                VStack(spacing: 10) {
                    Spacer()
                    Image(systemName: "sparkles")
                        .font(.system(size: 30))
                        .foregroundStyle(.tertiary)
                    Text("Belum ada kenangan dari 1 bulan, 6 bulan, atau 1 tahun lalu.")
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                    Spacer()
                }
                .padding()
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(vm.onThisDayMessages, id: \.id) { msg in
                            VStack(alignment: .leading, spacing: 4) {
                                HStack {
                                    Text(msg.isFromMe ? "Anda" : msg.senderName)
                                        .font(.system(size: 11.5, weight: .semibold))
                                        .foregroundStyle(Color.accentColor)
                                    Spacer()
                                    Text(KilatTheme.formatDayBucket(epochMs: msg.timestamp))
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                Text(msg.bodyText)
                                    .font(.system(size: 13))
                                    .textSelection(.enabled)
                            }
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(RoundedRectangle(cornerRadius: 10).fill(Color(nsColor: .controlBackgroundColor)))
                        }
                    }
                    .padding(14)
                }
            }
        }
        .frame(width: 440, height: 380)
    }
}
