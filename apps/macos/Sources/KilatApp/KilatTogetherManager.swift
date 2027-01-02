import Foundation
import SwiftUI

struct KilatMood: Codable, Equatable {
    var iconName: String
    var text: String
    var expiresAtMs: Int64

    var isExpired: Bool {
        Int64(Date().timeIntervalSince1970 * 1000) > expiresAtMs
    }
}

struct KilatCountdownEvent: Identifiable, Codable, Equatable {
    var id: String = UUID().uuidString
    var title: String
    var dateString: String // yyyy-MM-dd

    var daysRemaining: Int? {
        let fmt = DateFormatter()
        fmt.dateFormat = "yyyy-MM-dd"
        guard let target = fmt.date(from: dateString) else { return nil }
        let cal = Calendar.current
        let startToday = cal.startOfDay(for: Date())
        let startTarget = cal.startOfDay(for: target)
        return cal.dateComponents([.day], from: startToday, to: startTarget).day
    }

    var badgeText: String {
        guard let d = daysRemaining else { return dateString }
        if d == 0 { return "Hari ini" }
        if d > 0 { return "H-\(d)" }
        return "\(abs(d)) hr lalu"
    }
}

struct KilatBucketItem: Identifiable, Codable, Equatable {
    var id: String = String(UUID().uuidString.prefix(8))
    var text: String
    var done: Bool
}

struct KilatTogetherData: Codable, Equatable {
    var mood: KilatMood?
    var events: [KilatCountdownEvent] = []
    var bucketList: [KilatBucketItem] = []
}

enum KilatTogetherStore {
    private static let key = "kilat.together.v1"

    static func load() -> [String: KilatTogetherData] {
        guard let data = UserDefaults.standard.data(forKey: key),
              let decoded = try? JSONDecoder().decode([String: KilatTogetherData].self, from: data) else {
            return [:]
        }
        return decoded
    }

    static func save(_ map: [String: KilatTogetherData]) {
        if let data = try? JSONEncoder().encode(map) {
            UserDefaults.standard.set(data, forKey: key)
        }
    }
}

/// Lightweight, human-readable `[KILAT:...]` message sync tokens so two Kilat users
/// stay synchronized over WhatsApp's existing E2EE channel with zero extra servers.
enum KilatTogetherProtocol {
    static let moodPresets: [(icon: String, label: String)] = [
        ("briefcase.fill", "Lagi kerja"),
        ("fork.knife", "Lagi makan"),
        ("moon.zzz.fill", "Istirahat"),
        ("car.fill", "Di jalan"),
        ("music.note", "Denger musik"),
        ("heart.fill", "Kangen")
    ]

    static func encodeMood(icon: String, text: String, hours: Int) -> String {
        let exp = Int64(Date().timeIntervalSince1970 * 1000) + Int64(hours) * 3_600_000
        let safeText = text.replacingOccurrences(of: "|", with: " ")
        return "[KILAT:MOOD|\(icon)|\(safeText)|\(exp)]"
    }

    static func encodeEvent(title: String, dateString: String) -> String {
        let safe = title.replacingOccurrences(of: "|", with: " ")
        return "[KILAT:EVENT|\(safe)|\(dateString)]"
    }

    static func encodeBucketAdd(id: String, text: String) -> String {
        let safe = text.replacingOccurrences(of: "|", with: " ")
        return "[KILAT:BUCKET|ADD|\(id)|\(safe)]"
    }

    static func encodeBucketToggle(id: String, done: Bool) -> String {
        "[KILAT:BUCKET|DONE|\(id)|\(done ? "1" : "0")]"
    }

    static func encodePing() -> String {
        "[KILAT:PING]"
    }

    static func encodeSnapRequest() -> String {
        "[KILAT:SNAP_REQ]"
    }

    static func encodeTheme(_ theme: ChatBubbleTheme) -> String {
        "[KILAT:THEME|\(theme.rawValue)]"
    }

    static func encodeNobarLoad(videoId: String, title: String) -> String {
        let safeTitle = title.replacingOccurrences(of: "|", with: " ")
        return "[KILAT:NOBAR|LOAD|\(videoId)|\(safeTitle)]"
    }

    static func encodeNobarPlay(seconds: Int) -> String {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        return "[KILAT:NOBAR|PLAY|\(max(0, seconds))|\(nowMs)]"
    }

    static func encodeNobarPause(seconds: Int) -> String {
        "[KILAT:NOBAR|PAUSE|\(max(0, seconds))]"
    }

    static func encodeNobarSeek(seconds: Int) -> String {
        "[KILAT:NOBAR|SEEK|\(max(0, seconds))]"
    }

    static func extractYouTubeId(from raw: String) -> String? {
        let s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return nil }
        let idChars = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-")
        if s.count == 11, s.unicodeScalars.allSatisfy({ idChars.contains($0) }) {
            return s
        }
        guard let url = URL(string: s.contains("://") ? s : "https://\(s)"),
              let comps = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            return nil
        }
        let host = (comps.host ?? "").lowercased()
        if host.contains("youtu.be") {
            let candidate = comps.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")).split(separator: "/").first.map(String.init) ?? ""
            return candidate.count == 11 ? candidate : nil
        }
        if let v = comps.queryItems?.first(where: { $0.name == "v" })?.value, v.count == 11 {
            return v
        }
        let segs = comps.path.split(separator: "/").map(String.init)
        if let idx = segs.firstIndex(where: { $0 == "shorts" || $0 == "embed" || $0 == "live" }), idx + 1 < segs.count {
            let candidate = segs[idx + 1]
            return candidate.count == 11 ? candidate : nil
        }
        return nil
    }

    static func isProtocolMessage(_ body: String) -> Bool {
        let t = body.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.hasPrefix("[KILAT:") && t.hasSuffix("]")
    }

    static func friendlyPreview(for body: String) -> String {
        let trimmed = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("[KILAT:") && trimmed.hasSuffix("]") else { return body }
        let inner = String(trimmed.dropFirst(7).dropLast(1))
        let parts = inner.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
        switch parts.first ?? "" {
        case "MOOD":
            return parts.count > 2 ? "Mood: \(parts[2])" : "Status mood"
        case "EVENT":
            return parts.count > 1 ? "Tanggal: \(parts[1])" : "Tanggal penting"
        case "BUCKET":
            return parts.count > 3 && parts[1] == "ADD" ? "Bucket List: \(parts[3])" : "Bucket List diperbarui"
        case "PING":
            return "Thinking of you"
        case "SNAP_REQ":
            return "Permintaan Live Snap"
        case "THEME":
            let t = parts.count > 1 ? (ChatBubbleTheme(rawValue: parts[1])?.displayName ?? parts[1]) : "Tema baru"
            return "Tema chat: \(t)"
        case "NOBAR":
            let act = parts.count > 1 ? parts[1] : ""
            if act == "LOAD" { return "Mode Nobar: Video baru" }
            if act == "PLAY" { return "Mode Nobar: Putar bareng" }
            if act == "PAUSE" { return "Mode Nobar: Dijeda" }
            if act == "SEEK" { return "Mode Nobar: Sinkron posisi" }
            return "Mode Nobar"
        default:
            return "Kilat Sync"
        }
    }
}

/// Sleek, lightweight, borderless special card rendered for `[KILAT:...]` messages
/// so raw protocol strings never appear in the chat timeline.
struct KilatTogetherCardView: View {
    let rawBody: String
    let isFromMe: Bool
    let timeText: String
    let onTapSnapAccept: () -> Void
    var onApplyTheme: ((ChatBubbleTheme) -> Void)? = nil

    private var parsedParts: [String] {
        let trimmed = rawBody.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.hasPrefix("[KILAT:") && trimmed.hasSuffix("]") else { return [] }
        let inner = String(trimmed.dropFirst(7).dropLast(1))
        return inner.split(separator: "|", omittingEmptySubsequences: false).map(String.init)
    }

    var body: some View {
        let parts = parsedParts
        let kind = parts.first ?? ""
        switch kind {
        case "MOOD":
            let icon = parts.count > 1 ? parts[1] : "sparkles"
            let text = parts.count > 2 ? parts[2] : "Mood"
            cardPill(icon: icon, tint: .purple, title: text, subtitle: "Status mood")
        case "EVENT":
            let title = parts.count > 1 ? parts[1] : "Tanggal penting"
            let dateStr = parts.count > 2 ? parts[2] : ""
            let ev = KilatCountdownEvent(title: title, dateString: dateStr)
            cardPill(icon: "calendar", tint: .orange, title: title, subtitle: "\(dateStr) · \(ev.badgeText)")
        case "BUCKET":
            let op = parts.count > 1 ? parts[1] : ""
            let text = parts.count > 3 ? parts[3] : ""
            if op == "DONE" {
                let done = text == "1"
                cardPill(
                    icon: done ? "checkmark.circle.fill" : "circle",
                    tint: done ? .green : .secondary,
                    title: done ? "Bucket list selesai" : "Bucket list dibuka kembali",
                    subtitle: nil
                )
            } else {
                cardPill(icon: "checklist", tint: .teal, title: text, subtitle: "Bucket List")
            }
        case "PING":
            HStack(spacing: 6) {
                Image(systemName: "heart.fill")
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(.pink)
                Text(isFromMe ? "Ping terkirim" : "Thinking of you")
                    .font(.system(size: 12, weight: .semibold))
                Text(timeText)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(Capsule().fill(Color.pink.opacity(0.14)))
            .overlay(Capsule().strokeBorder(Color.pink.opacity(0.30), lineWidth: 0.75))
        case "SNAP_REQ":
            HStack(spacing: 10) {
                ZStack {
                    Circle()
                        .fill(Color.pink.opacity(0.16))
                        .frame(width: 30, height: 30)
                    Image(systemName: "camera.fill")
                        .font(.system(size: 13))
                        .foregroundStyle(.pink)
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(isFromMe ? "Permintaan Live Snap" : "Meminta Live Snap")
                        .font(.system(size: 12.5, weight: .semibold))
                    Text(isFromMe ? "Menunggu balasan · \(timeText)" : "Kamera hanya terbuka jika setuju")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                if !isFromMe {
                    Button("Jepret", action: onTapSnapAccept)
                        .buttonStyle(.borderedProminent)
                        .tint(.pink)
                        .controlSize(.mini)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.pink.opacity(0.10)))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.pink.opacity(0.28), lineWidth: 0.75))
        case "NOBAR":
            let act = parts.count > 1 ? parts[1] : ""
            if act == "REACT", parts.count > 2 {
                HStack(spacing: 6) {
                    Text(parts[2])
                        .font(.system(size: 16))
                    Text("Reaksi Nobar")
                        .font(.system(size: 11.5, weight: .medium))
                    Text(timeText)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(Capsule().fill(Color.accentColor.opacity(0.12)))
            } else {
                cardPill(icon: "tv.fill", tint: .accentColor, title: "Mode Nobar", subtitle: timeText)
            }
        case "THEME":
            let theme = parts.count > 1 ? (ChatBubbleTheme(rawValue: parts[1]) ?? .classic) : .classic
            HStack(spacing: 10) {
                ZStack {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(theme.accentSwatch.opacity(0.18))
                        .frame(width: 28, height: 28)
                    Image(systemName: theme.sfSymbol)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(theme.accentSwatch)
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(isFromMe ? "Tema diubah ke \(theme.displayName)" : "Mengajak pakai tema \(theme.displayName)")
                        .font(.system(size: 12.5, weight: .semibold))
                        .lineLimit(1)
                    Text(isFromMe ? "Terkirim ke lawan bicara · \(timeText)" : "Klik Ikuti Tema untuk menyamakan · \(timeText)")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                if !isFromMe, let onApplyTheme {
                    Button("Ikuti Tema") {
                        onApplyTheme(theme)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(theme.accentSwatch)
                    .controlSize(.mini)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(theme.accentSwatch.opacity(0.10)))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(theme.accentSwatch.opacity(0.28), lineWidth: 0.75))
        default:
            cardPill(icon: "bolt.fill", tint: .accentColor, title: "Kilat Sync", subtitle: nil)
        }
    }

    private func cardPill(icon: String, tint: Color, title: String, subtitle: String?) -> some View {
        HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(tint.opacity(0.16))
                    .frame(width: 28, height: 28)
                Image(systemName: icon)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(tint)
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                    .font(.system(size: 12.5, weight: .semibold))
                    .lineLimit(1)
                if let sub = subtitle, !sub.isEmpty {
                    Text("\(sub) · \(timeText)")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                } else {
                    Text(timeText)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(tint.opacity(0.10)))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(tint.opacity(0.28), lineWidth: 0.75))
    }
}

/// Clean, emoji-free Apple HIG hub for Mood, Countdown, Bucket List, Gentle Ping & Live Snap.
struct KilatTogetherSheet: View {
    @ObservedObject var vm: KilatViewModel

    private let tabs: [(id: String, title: String, icon: String)] = [
        ("mood", "Mood", "sparkles"),
        ("countdown", "Tanggal", "calendar"),
        ("bucket", "Bucket List", "checklist"),
        ("ping", "Ping & Snap", "heart.fill")
    ]

    var body: some View {
        let chatJid = vm.selectedChatJid ?? ""
        let data = vm.togetherDataByChat[chatJid] ?? KilatTogetherData()

        VStack(spacing: 0) {
            HStack {
                Label("Kilat Together", systemImage: "heart.circle.fill")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Color.pink)
                Spacer()
                Button("Tutup") { vm.isTogetherSheetPresented = false }
                    .buttonStyle(.borderless)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)

            Divider()

            HStack(spacing: 6) {
                ForEach(tabs, id: \.id) { tab in
                    let active = vm.togetherActiveTab == tab.id
                    Button {
                        vm.togetherActiveTab = tab.id
                    } label: {
                        Label(tab.title, systemImage: tab.icon)
                            .font(.system(size: 11.5, weight: active ? .semibold : .regular))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(Capsule().fill(active ? Color.pink.opacity(0.15) : Color.clear))
                            .foregroundStyle(active ? Color.pink : Color.secondary)
                    }
                    .buttonStyle(.plain)
                }
                Spacer()
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)

            Divider()

            Group {
                switch vm.togetherActiveTab {
                case "mood":
                    moodTab(data: data)
                case "countdown":
                    countdownTab(data: data)
                case "bucket":
                    bucketTab(data: data)
                default:
                    pingAndSnapTab
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
        .frame(width: 480, height: 380)
    }

    private func moodTab(data: KilatTogetherData) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            if let mood = data.mood, !mood.isExpired {
                HStack(spacing: 6) {
                    Image(systemName: mood.iconName).foregroundStyle(.pink)
                    Text("Mood aktif: \(mood.text)")
                        .font(.system(size: 12.5, weight: .medium))
                }
                .padding(8)
                .background(RoundedRectangle(cornerRadius: 8).fill(Color.pink.opacity(0.10)))
            }

            Text("Pilih Status Mini:")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)

            LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                ForEach(KilatTogetherProtocol.moodPresets, id: \.label) { preset in
                    Button {
                        Task { await vm.sendMoodUpdate(icon: preset.icon, text: preset.label, hours: 6) }
                    } label: {
                        Label(preset.label, systemImage: preset.icon)
                            .font(.system(size: 11.5))
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }

            HStack(spacing: 8) {
                TextField("Tulis mood singkat...", text: $vm.draftMoodText)
                    .textFieldStyle(.roundedBorder)
                Button("Kirim") {
                    let clean = vm.draftMoodText.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !clean.isEmpty else { return }
                    Task {
                        await vm.sendMoodUpdate(icon: "sparkles", text: clean, hours: 12)
                        vm.draftMoodText = ""
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(.pink)
                .disabled(vm.draftMoodText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            Spacer()
        }
        .padding(16)
    }

    private func countdownTab(data: KilatTogetherData) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                TextField("Nama momen (mis. Anniversary)", text: $vm.draftEventTitle)
                    .textFieldStyle(.roundedBorder)
                DatePicker("", selection: $vm.draftEventDate, displayedComponents: .date)
                    .labelsHidden()
                    .frame(width: 118)
                Button("Tambah") {
                    Task { await vm.addCountdownEvent() }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(vm.draftEventTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if data.events.isEmpty {
                Text("Belum ada tanggal penting.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 20)
            } else {
                List(data.events) { ev in
                    HStack {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(ev.title).font(.system(size: 13, weight: .medium))
                            Text(ev.dateString).font(.caption2).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(ev.badgeText)
                            .font(.system(size: 11, weight: .bold))
                            .foregroundStyle(.pink)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(Capsule().fill(Color.pink.opacity(0.14)))
                    }
                }
            }
        }
        .padding(16)
    }

    private func bucketTab(data: KilatTogetherData) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                TextField("Tambah impian / tempat / film...", text: $vm.draftBucketText)
                    .textFieldStyle(.roundedBorder)
                Button("Tambah") {
                    Task { await vm.addBucketItem() }
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(vm.draftBucketText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }

            if data.bucketList.isEmpty {
                Text("Belum ada item di Bucket List bersama.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .padding(.top, 20)
            } else {
                List(data.bucketList) { item in
                    HStack(spacing: 8) {
                        Button {
                            Task { await vm.toggleBucketItem(item) }
                        } label: {
                            Image(systemName: item.done ? "checkmark.circle.fill" : "circle")
                                .foregroundStyle(item.done ? Color.green : Color.secondary)
                        }
                        .buttonStyle(.plain)
                        Text(item.text)
                            .font(.system(size: 12.5))
                            .strikethrough(item.done)
                            .foregroundStyle(item.done ? .secondary : .primary)
                        Spacer()
                    }
                }
            }
        }
        .padding(16)
    }

    private var pingAndSnapTab: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 6) {
                Label("Gentle Ping", systemImage: "heart.fill")
                    .font(.system(size: 13, weight: .semibold))
                Text("Kirim sapaan lembut & animasi singkat di layar Kilat pasangan.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Button {
                    Task { await vm.sendGentlePing() }
                } label: {
                    Label("Kirim Ping Sekarang", systemImage: "paperplane.fill")
                }
                .buttonStyle(.borderedProminent)
                .tint(.pink)
            }

            Divider()

            VStack(alignment: .leading, spacing: 6) {
                Label("Kilat Live Snap (Berbasis Izin)", systemImage: "camera.fill")
                    .font(.system(size: 13, weight: .semibold))
                Text("Jepret foto instan dari kameramu sendiri, atau kirim permintaan sopan agar pasangan memilih sendiri untuk membalas.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Button {
                        vm.isTogetherSheetPresented = false
                        vm.isLiveSnapSheetPresented = true
                    } label: {
                        Label("Buka Kamera Saya", systemImage: "camera")
                    }
                    .buttonStyle(.bordered)

                    Button {
                        Task { await vm.sendSnapRequest() }
                    } label: {
                        Label("Minta Snap", systemImage: "arrow.up.right.circle")
                    }
                    .buttonStyle(.bordered)
                }
            }
            Spacer()
        }
        .padding(16)
    }
}
