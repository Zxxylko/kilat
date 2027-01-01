import KilatCore
import SwiftUI

/// Color & SF Symbol helpers for Kilat Cyber Shield (zero emojis, pure Apple HIG).
enum CyberShieldStyle {
    static func color(for level: String) -> Color {
        switch level {
        case "trusted": return .green
        case "danger", "scam_high": return .red
        case "caution", "urgent_verify": return .orange
        default: return .secondary
        }
    }

    static func icon(for level: String) -> String {
        switch level {
        case "trusted": return "checkmark.shield.fill"
        case "danger", "scam_high": return "exclamationmark.shield.fill"
        case "caution", "urgent_verify": return "shield.lefthalf.filled"
        default: return "shield"
        }
    }

    static func label(for report: CallerTrustReport) -> String {
        if report.isWatchlisted { return "Waspada (\(report.score))" }
        if report.isInnerCircle { return "Lingkaran Dalam (\(report.score))" }
        switch report.level {
        case "trusted": return "Dikenal (\(report.score))"
        case "danger": return "Risiko Tinggi (\(report.score))"
        default: return "Verifikasi Dulu (\(report.score))"
        }
    }
}

/// Compact inline trust pill shown in call banners and inspector headers.
struct CallerTrustBadgeView: View {
    let report: CallerTrustReport

    var body: some View {
        let tint = CyberShieldStyle.color(for: report.level)
        HStack(spacing: 4) {
            Image(systemName: CyberShieldStyle.icon(for: report.level))
                .font(.system(size: 10.5, weight: .semibold))
            Text(CyberShieldStyle.label(for: report))
                .font(.system(size: 10.5, weight: .semibold))
        }
        .foregroundStyle(tint)
        .padding(.horizontal, 7)
        .padding(.vertical, 2.5)
        .background(Capsule().fill(tint.opacity(0.14)))
    }
}

/// Inline warning strip inside a message bubble when Cyber Shield flags urgent/scam signals.
struct MessageRiskStripView: View {
    let risk: MessageRiskReport
    let onPingCircle: () -> Void

    var body: some View {
        let isScam = risk.level == "scam_high"
        let tint: Color = isScam ? .red : .orange

        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 5) {
                Image(systemName: isScam ? "exclamationmark.triangle.fill" : "shield.lefthalf.filled")
                    .font(.system(size: 10.5, weight: .semibold))
                Text(risk.label)
                    .font(.system(size: 10.5, weight: .semibold))
                Spacer(minLength: 4)
                Button(action: onPingCircle) {
                    Text("Cek Lingkaran")
                        .font(.system(size: 10, weight: .semibold))
                }
                .buttonStyle(.link)
            }
            .foregroundStyle(tint)

            if !risk.triggers.isEmpty {
                Text(risk.triggers.joined(separator: " • "))
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .fill(tint.opacity(0.10))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 7, style: .continuous)
                .strokeBorder(tint.opacity(0.28), lineWidth: 0.75)
        )
    }
}

/// Inspector card showing full explainable trust score & quick actions.
struct CyberShieldInspectorSection: View {
    @ObservedObject var vm: KilatViewModel
    let chat: WaChat

    var body: some View {
        let report = vm.trustReportsByChat[chat.jid]
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label("Cyber Shield", systemImage: "shield.checkered")
                    .font(.system(size: 12.5, weight: .semibold))
                Spacer()
                if let report {
                    CallerTrustBadgeView(report: report)
                }
            }

            if let report {
                if !report.reasons.isEmpty {
                    VStack(alignment: .leading, spacing: 3) {
                        ForEach(report.reasons.prefix(4), id: \.self) { reason in
                            HStack(alignment: .top, spacing: 6) {
                                Image(systemName: "circle.fill")
                                    .font(.system(size: 4))
                                    .foregroundStyle(.secondary)
                                    .padding(.top, 5)
                                Text(reason)
                                    .font(.system(size: 11))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }

                Text(report.verificationPrompt)
                    .font(.system(size: 11))
                    .foregroundStyle(.primary)
                    .padding(7)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 7, style: .continuous)
                            .fill(CyberShieldStyle.color(for: report.level).opacity(0.08))
                    )
            } else {
                Text("Skor keamanan dihitung offline dari riwayat lokal dan grup bersama.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack(spacing: 8) {
                Button {
                    vm.openInnerCircleSheet(for: chat)
                } label: {
                    Label(
                        report?.isInnerCircle == true ? "Edit Lingkaran" : "Lingkaran Dalam",
                        systemImage: report?.isInnerCircle == true ? "person.badge.shield.checkmark.fill" : "person.badge.shield.checkmark"
                    )
                    .font(.system(size: 11))
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Button {
                    if report?.isWatchlisted == true {
                        Task { await vm.removeFromWatchlist(chatJid: chat.jid) }
                    } else {
                        vm.openWatchlistSheet(for: chat)
                    }
                } label: {
                    Label(
                        report?.isWatchlisted == true ? "Hapus Waspada" : "Tandai Waspada",
                        systemImage: report?.isWatchlisted == true ? "checkmark.circle" : "exclamationmark.octagon"
                    )
                    .font(.system(size: 11))
                    .frame(maxWidth: .infinity)
                }
                .buttonStyle(.bordered)
                .tint(report?.isWatchlisted == true ? .secondary : .red)
                .controlSize(.small)
            }
        }
    }
}

/// Sheet to register a close friend/family member in Inner Circle ("Lingkaran Dalam").
struct InnerCircleConfigSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Lingkaran Dalam", systemImage: "person.badge.shield.checkmark.fill")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isInnerCircleSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Kontak di Lingkaran Dalam mendapat prioritas kepercayaan tinggi dan petunjuk verifikasi saat ada panggilan darurat.")
                .font(.caption)
                .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 4) {
                Text("Petunjuk Safe-Word / Pertanyaan Rahasia (Lokal & Terenkripsi)")
                    .font(.system(size: 12, weight: .medium))
                TextField("Contoh: Nama panggilan waktu SMA", text: $vm.draftSafeWordHint)
                    .textFieldStyle(.roundedBorder)
            }

            VStack(alignment: .leading, spacing: 4) {
                Text("Kontak Cadangan / Saksi (Opsional)")
                    .font(.system(size: 12, weight: .medium))
                Picker("Kontak Cadangan", selection: $vm.draftBackupJid) {
                    Text("Tidak ada").tag("")
                    ForEach(vm.chats.filter { !$0.isGroup && $0.jid != vm.shieldTargetJid }.prefix(40), id: \.jid) { c in
                        Text(c.title).tag(c.jid)
                    }
                }
                .labelsHidden()
            }

            HStack {
                if vm.trustReportsByChat[vm.shieldTargetJid]?.isInnerCircle == true {
                    Button("Hapus dari Lingkaran", role: .destructive) {
                        Task { await vm.removeInnerCircleEntry() }
                    }
                    .buttonStyle(.bordered)
                }
                Spacer()
                Button("Batal") { vm.isInnerCircleSheetPresented = false }
                    .buttonStyle(.bordered)
                Button("Simpan") {
                    Task { await vm.saveInnerCircleEntry() }
                }
                .buttonStyle(.borderedProminent)
            }
        }
        .padding(18)
        .frame(width: 420)
    }
}

/// Sheet to flag a suspicious number/chat on the local Watchlist ("Waspada").
struct WatchlistFlagSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Tandai Nomor Waspada", systemImage: "exclamationmark.shield.fill")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(.red)
                Spacer()
                Button("Tutup") { vm.isWatchlistSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Nomor ini akan selalu ditandai merah saat menelepon atau mengirim pesan. Data hanya disimpan di perangkat kamu.")
                .font(.caption)
                .foregroundStyle(.secondary)

            TextField("Catatan singkat (mis. mengaku teman minta transfer)", text: $vm.draftWatchlistNote)
                .textFieldStyle(.roundedBorder)

            HStack {
                Spacer()
                Button("Batal") { vm.isWatchlistSheetPresented = false }
                    .buttonStyle(.bordered)
                Button("Simpan ke Waspada") {
                    Task { await vm.confirmFlagWatchlist() }
                }
                .buttonStyle(.borderedProminent)
                .tint(.red)
            }
        }
        .padding(18)
        .frame(width: 400)
    }
}

/// Option A: Manual 1-click picker to quickly ping a trusted contact for verification.
struct PingCircleSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Verifikasi ke Lingkaran Dalam", systemImage: "arrow.triangle.branch")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isPingCircleSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Pilih kontak tepercaya untuk mengirim pesan konfirmasi cepat secara manual:")
                .font(.caption)
                .foregroundStyle(.secondary)

            TextField("Pesan konfirmasi", text: $vm.draftPingText, axis: .vertical)
                .lineLimit(2...4)
                .textFieldStyle(.roundedBorder)

            List(vm.chats.filter { !$0.isGroup }.prefix(25), id: \.jid) { c in
                HStack(spacing: 10) {
                    Image(systemName: vm.trustReportsByChat[c.jid]?.isInnerCircle == true
                          ? "person.badge.shield.checkmark.fill"
                          : "person.circle")
                        .foregroundStyle(vm.trustReportsByChat[c.jid]?.isInnerCircle == true ? Color.green : Color.secondary)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(c.title)
                            .font(.system(size: 13, weight: .medium))
                        if vm.trustReportsByChat[c.jid]?.isInnerCircle == true {
                            Text("Lingkaran Dalam")
                                .font(.caption2)
                                .foregroundStyle(.green)
                        }
                    }
                    Spacer()
                    Button("Kirim") {
                        Task { await vm.sendVerificationPing(to: c) }
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
            }
            .frame(height: 220)
        }
        .padding(18)
        .frame(width: 440)
    }
}
