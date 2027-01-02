import AppKit
import SwiftUI

enum KilatTheme {
    enum Spacing {
        static let xxs: CGFloat = 4
        static let xs: CGFloat = 8
        static let sm: CGFloat = 12
        static let md: CGFloat = 16
        static let lg: CGFloat = 20
        static let xl: CGFloat = 24
    }

    enum Radius {
        static let small: CGFloat = 8
        static let card: CGFloat = 12
        static let bubble: CGFloat = 15
        static let pill: CGFloat = 999
    }

    enum Layout {
        static let sidebarMinWidth: CGFloat = 260
        static let sidebarIdealWidth: CGFloat = 295
        static let sidebarMaxWidth: CGFloat = 340
        static let maxBubbleWidth: CGFloat = 540
        static let inspectorWidth: CGFloat = 290
    }

    // WCAG AA verified brand blue (#0A5CC0 light = 6.4:1 with white; #1C64C9 dark = 5.8:1 with white)
    static func outgoingBubbleColor(for scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(red: 0.11, green: 0.39, blue: 0.79)
            : Color(red: 0.04, green: 0.36, blue: 0.75)
    }

    static func incomingBubbleColor(for scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(red: 0.16, green: 0.18, blue: 0.21)
            : Color(red: 0.94, green: 0.95, blue: 0.97)
    }

    static func verifiedGreen(for scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(red: 0.20, green: 0.78, blue: 0.35)
            : Color(red: 0.07, green: 0.45, blue: 0.20)
    }

    static func warningAmber(for scheme: ColorScheme) -> Color {
        scheme == .dark
            ? Color(red: 1.00, green: 0.70, blue: 0.25)
            : Color(red: 0.69, green: 0.38, blue: 0.00)
    }

    /// Deterministic soft avatar tint per conversation/contact title.
    static func avatarTint(for seed: String) -> Color {
        let palette: [Color] = [
            Color(red: 0.08, green: 0.45, blue: 0.85),
            Color(red: 0.11, green: 0.58, blue: 0.45),
            Color(red: 0.47, green: 0.32, blue: 0.78),
            Color(red: 0.78, green: 0.35, blue: 0.22),
            Color(red: 0.16, green: 0.53, blue: 0.68),
            Color(red: 0.64, green: 0.28, blue: 0.52),
        ]
        let hash = seed.unicodeScalars.reduce(0) { ($0 &* 31) &+ Int($1.value) }
        return palette[abs(hash) % palette.count]
    }

    static func initials(from title: String) -> String {
        let cleaned = title.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "@", with: "")
        let parts = cleaned.split(separator: " ").filter { !$0.isEmpty }
        if parts.count >= 2 {
            let a = parts[0].prefix(1)
            let b = parts[1].prefix(1)
            return "\(a)\(b)".uppercased()
        }
        return String(cleaned.prefix(2)).uppercased()
    }

    static func formatRelativeTimestamp(epochMs: Int64?) -> String {
        guard let ms = epochMs, ms > 0 else { return "" }
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0)
        let cal = Calendar.current
        let fmt = DateFormatter()
        if cal.isDateInToday(date) {
            fmt.dateFormat = "HH:mm"
        } else if cal.isDateInYesterday(date) {
            return "Kemarin"
        } else {
            fmt.dateFormat = "dd/MM/yy"
        }
        return fmt.string(from: date)
    }

    static func formatTimeOfDay(epochMs: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(epochMs) / 1000.0)
        let fmt = DateFormatter()
        fmt.dateFormat = "HH:mm"
        return fmt.string(from: date)
    }

    static func formatDayBucket(epochMs: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(epochMs) / 1000.0)
        let cal = Calendar.current
        if cal.isDateInToday(date) {
            return "Hari Ini"
        } else if cal.isDateInYesterday(date) {
            return "Kemarin"
        }
        let fmt = DateFormatter()
        fmt.dateStyle = .medium
        fmt.timeStyle = .none
        return fmt.string(from: date)
    }

    static func formatByteCount(_ bytes: Int64) -> String {
        let bcf = ByteCountFormatter()
        bcf.allowedUnits = [.useKB, .useMB]
        bcf.countStyle = .file
        return bcf.string(fromByteCount: bytes)
    }
}

enum AppearancePreference: String, CaseIterable, Identifiable {
    case system = "System"
    case light = "Light"
    case dark = "Dark"

    var id: String { rawValue }

    var colorScheme: ColorScheme? {
        switch self {
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}

/// Lightweight GPU-gradient per-chat bubble themes (0 KB raster assets, 0% idle CPU).
enum ChatBubbleTheme: String, CaseIterable, Identifiable, Codable {
    case classic
    case doomsday
    case cyber
    case rose
    case aurora
    case mono

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .classic: return "Kilat Classic"
        case .doomsday: return "Doomsday"
        case .cyber: return "Cyber Neon"
        case .rose: return "Midnight Rose"
        case .aurora: return "Aurora Glass"
        case .mono: return "Monochrome Ink"
        }
    }

    var subtitle: String {
        switch self {
        case .classic: return "Biru Apple HIG bersih"
        case .doomsday: return "Bara crimson & obsidian"
        case .cyber: return "Neon cyan & deep indigo"
        case .rose: return "Velvet rose & plum hangat"
        case .aurora: return "Emerald & teal transparan"
        case .mono: return "Minimalis kontras tinggi"
        }
    }

    var sfSymbol: String {
        switch self {
        case .classic: return "bolt.fill"
        case .doomsday: return "flame.fill"
        case .cyber: return "cpu.fill"
        case .rose: return "heart.fill"
        case .aurora: return "sparkles"
        case .mono: return "circle.lefthalf.filled"
        }
    }

    var accentSwatch: Color {
        switch self {
        case .classic: return Color(red: 0.12, green: 0.45, blue: 0.90)
        case .doomsday: return Color(red: 0.86, green: 0.20, blue: 0.16)
        case .cyber: return Color(red: 0.06, green: 0.65, blue: 0.94)
        case .rose: return Color(red: 0.86, green: 0.18, blue: 0.48)
        case .aurora: return Color(red: 0.06, green: 0.66, blue: 0.48)
        case .mono: return Color(red: 0.45, green: 0.45, blue: 0.48)
        }
    }

    func outgoingGradient(for scheme: ColorScheme) -> LinearGradient {
        let colors: [Color]
        switch self {
        case .classic:
            colors = scheme == .dark
                ? [Color(red: 0.12, green: 0.45, blue: 0.90), Color(red: 0.09, green: 0.37, blue: 0.78)]
                : [Color(red: 0.05, green: 0.42, blue: 0.85), Color(red: 0.04, green: 0.33, blue: 0.72)]
        case .doomsday:
            colors = [Color(red: 0.76, green: 0.12, blue: 0.12), Color(red: 0.48, green: 0.16, blue: 0.07)]
        case .cyber:
            colors = [Color(red: 0.02, green: 0.52, blue: 0.78), Color(red: 0.31, green: 0.27, blue: 0.88)]
        case .rose:
            colors = [Color(red: 0.84, green: 0.16, blue: 0.46), Color(red: 0.49, green: 0.14, blue: 0.76)]
        case .aurora:
            colors = [Color(red: 0.04, green: 0.58, blue: 0.42), Color(red: 0.06, green: 0.45, blue: 0.44)]
        case .mono:
            colors = scheme == .dark
                ? [Color(red: 0.94, green: 0.94, blue: 0.96), Color(red: 0.86, green: 0.86, blue: 0.89)]
                : [Color(red: 0.13, green: 0.13, blue: 0.15), Color(red: 0.08, green: 0.08, blue: 0.10)]
        }
        return LinearGradient(colors: colors, startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    func incomingColor(for scheme: ColorScheme) -> Color {
        switch self {
        case .classic:
            return KilatTheme.incomingBubbleColor(for: scheme)
        case .doomsday:
            return scheme == .dark
                ? Color(red: 0.15, green: 0.11, blue: 0.12)
                : Color(red: 0.96, green: 0.92, blue: 0.91)
        case .cyber:
            return scheme == .dark
                ? Color(red: 0.11, green: 0.14, blue: 0.20)
                : Color(red: 0.91, green: 0.95, blue: 0.98)
        case .rose:
            return scheme == .dark
                ? Color(red: 0.17, green: 0.12, blue: 0.17)
                : Color(red: 0.98, green: 0.93, blue: 0.96)
        case .aurora:
            return scheme == .dark
                ? Color(red: 0.11, green: 0.17, blue: 0.16)
                : Color(red: 0.91, green: 0.96, blue: 0.95)
        case .mono:
            return scheme == .dark
                ? Color(red: 0.16, green: 0.16, blue: 0.18)
                : Color(red: 0.93, green: 0.93, blue: 0.95)
        }
    }

    func outgoingBorderColor(for scheme: ColorScheme) -> Color {
        switch self {
        case .classic: return Color.white.opacity(0.08)
        case .doomsday: return Color(red: 1.0, green: 0.36, blue: 0.20).opacity(0.55)
        case .cyber: return Color(red: 0.22, green: 0.78, blue: 1.0).opacity(0.50)
        case .rose: return Color(red: 0.96, green: 0.45, blue: 0.71).opacity(0.45)
        case .aurora: return Color(red: 0.20, green: 0.83, blue: 0.60).opacity(0.45)
        case .mono: return scheme == .dark ? Color.white.opacity(0.25) : Color.black.opacity(0.2)
        }
    }

    func incomingBorderColor(for scheme: ColorScheme) -> Color {
        switch self {
        case .classic: return Color.primary.opacity(scheme == .dark ? 0.06 : 0.05)
        case .doomsday: return Color(red: 0.98, green: 0.45, blue: 0.18).opacity(scheme == .dark ? 0.22 : 0.16)
        case .cyber: return Color(red: 0.22, green: 0.74, blue: 0.97).opacity(scheme == .dark ? 0.22 : 0.16)
        case .rose: return Color(red: 0.96, green: 0.45, blue: 0.71).opacity(scheme == .dark ? 0.22 : 0.16)
        case .aurora: return Color(red: 0.20, green: 0.83, blue: 0.60).opacity(scheme == .dark ? 0.22 : 0.16)
        case .mono: return Color.primary.opacity(scheme == .dark ? 0.12 : 0.08)
        }
    }

    func outgoingTextColor(for scheme: ColorScheme) -> Color {
        if self == .mono && scheme == .dark {
            return Color(red: 0.08, green: 0.08, blue: 0.10)
        }
        return .white
    }

    func outgoingSecondaryTextColor(for scheme: ColorScheme) -> Color {
        if self == .mono && scheme == .dark {
            return Color(red: 0.08, green: 0.08, blue: 0.10).opacity(0.62)
        }
        return Color.white.opacity(0.78)
    }

    func timelineTint(for scheme: ColorScheme) -> LinearGradient? {
        let alpha: Double = scheme == .dark ? 0.11 : 0.07
        switch self {
        case .classic, .mono:
            return nil
        case .doomsday:
            return LinearGradient(
                colors: [Color(red: 0.75, green: 0.12, blue: 0.10).opacity(alpha), .clear, Color(red: 0.60, green: 0.22, blue: 0.06).opacity(alpha * 0.85)],
                startPoint: .topTrailing,
                endPoint: .bottomLeading
            )
        case .cyber:
            return LinearGradient(
                colors: [Color(red: 0.04, green: 0.58, blue: 0.90).opacity(alpha), .clear, Color(red: 0.35, green: 0.26, blue: 0.92).opacity(alpha * 0.85)],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )
        case .rose:
            return LinearGradient(
                colors: [Color(red: 0.86, green: 0.16, blue: 0.48).opacity(alpha), .clear, Color(red: 0.52, green: 0.14, blue: 0.74).opacity(alpha * 0.8)],
                startPoint: .topTrailing,
                endPoint: .bottomLeading
            )
        case .aurora:
            return LinearGradient(
                colors: [Color(red: 0.06, green: 0.72, blue: 0.50).opacity(alpha), .clear, Color(red: 0.05, green: 0.46, blue: 0.56).opacity(alpha * 0.85)],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )
        }
    }
}

final class ChatThemePickerState: ObservableObject {
    @Published var selected: ChatBubbleTheme
    @Published var syncToPeer: Bool

    init(selected: ChatBubbleTheme, syncToPeer: Bool) {
        self.selected = selected
        self.syncToPeer = syncToPeer
    }
}

struct ChatThemePickerSheetView: View {
    let chatTitle: String
    @ObservedObject var state: ChatThemePickerState
    let onApply: (ChatBubbleTheme, Bool) -> Void
    let onCancel: () -> Void
    @Environment(\.colorScheme) private var colorScheme

    private let cols = [
        GridItem(.flexible(), spacing: 10),
        GridItem(.flexible(), spacing: 10)
    ]

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Tema Bubble Chat")
                        .font(.system(size: 15, weight: .semibold))
                    Text("Untuk \(chatTitle) · 100% GPU gradient (0% CPU idle)")
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer()
                Button("Tutup", action: onCancel)
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)

            Divider()

            ScrollView {
                LazyVGrid(columns: cols, spacing: 10) {
                    ForEach(ChatBubbleTheme.allCases) { item in
                        let isSel = state.selected == item
                        Button {
                            withAnimation(.spring(response: 0.24, dampingFraction: 0.82)) {
                                state.selected = item
                            }
                        } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                // Mini Live Bubble Preview
                                VStack(spacing: 5) {
                                    HStack {
                                        Text("Halo!")
                                            .font(.system(size: 10.5))
                                            .foregroundStyle(.primary)
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 4)
                                            .background(item.incomingColor(for: colorScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                                            .overlay(
                                                RoundedRectangle(cornerRadius: 9, style: .continuous)
                                                    .strokeBorder(item.incomingBorderColor(for: colorScheme), lineWidth: 0.75)
                                            )
                                        Spacer()
                                    }
                                    HStack {
                                        Spacer()
                                        Text("Keren nih 🔥")
                                            .font(.system(size: 10.5, weight: .medium))
                                            .foregroundStyle(item.outgoingTextColor(for: colorScheme))
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 4)
                                            .background(item.outgoingGradient(for: colorScheme), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                                            .overlay(
                                                RoundedRectangle(cornerRadius: 9, style: .continuous)
                                                    .strokeBorder(item.outgoingBorderColor(for: colorScheme), lineWidth: 0.85)
                                            )
                                    }
                                }
                                .padding(8)
                                .background(
                                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                                        .fill(Color(nsColor: .windowBackgroundColor))
                                )
                                .overlay {
                                    if let tint = item.timelineTint(for: colorScheme) {
                                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                                            .fill(tint)
                                    }
                                }

                                HStack(spacing: 6) {
                                    Image(systemName: item.sfSymbol)
                                        .font(.system(size: 11, weight: .semibold))
                                        .foregroundStyle(item.accentSwatch)
                                    VStack(alignment: .leading, spacing: 1) {
                                        Text(item.displayName)
                                            .font(.system(size: 12, weight: .semibold))
                                            .foregroundStyle(.primary)
                                        Text(item.subtitle)
                                            .font(.system(size: 10))
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                    Spacer()
                                    if isSel {
                                        Image(systemName: "checkmark.circle.fill")
                                            .font(.system(size: 14))
                                            .foregroundStyle(Color.accentColor)
                                    }
                                }
                            }
                            .padding(9)
                            .background(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .fill(Color.primary.opacity(isSel ? 0.08 : 0.04))
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(isSel ? Color.accentColor : Color.primary.opacity(0.08), lineWidth: isSel ? 1.6 : 0.75)
                            )
                            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(14)
            }

            Divider()

            HStack {
                Toggle("Sinkronkan ke lawan bicara (sesama Kilat)", isOn: $state.syncToPeer)
                    .toggleStyle(.checkbox)
                    .font(.system(size: 12))
                Spacer()
                Button("Terapkan Tema") {
                    onApply(state.selected, state.syncToPeer)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.regular)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
        }
        .frame(width: 520, height: 470)
    }

    @MainActor
    static func makeWindow(
        chatTitle: String,
        initial: ChatBubbleTheme,
        onApply: @escaping (ChatBubbleTheme, Bool) -> Void,
        onCancel: @escaping () -> Void
    ) -> NSWindow {
        let pickerState = ChatThemePickerState(selected: initial, syncToPeer: true)
        let sheetWin = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 520, height: 470),
            styleMask: [.titled, .closable],
            backing: .buffered,
            defer: false
        )
        let rootView = ChatThemePickerSheetView(
            chatTitle: chatTitle,
            state: pickerState,
            onApply: onApply,
            onCancel: onCancel
        )
        sheetWin.contentView = NSHostingView(rootView: rootView)
        return sheetWin
    }
}
