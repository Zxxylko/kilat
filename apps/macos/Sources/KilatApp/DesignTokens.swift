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
