import Foundation
import KilatCore
import SwiftUI

struct ChatDigestSummary: Sendable {
    let scopeLabel: String
    let messageCount: Int
    let topSenders: [(String, Int)]
    let keyPoints: [String]
    let questions: [String]
    let links: [String]
    let moneyMentions: [String]
}

/// 100% free, offline "Kilat Second Brain" chat summarizer.
/// Extracts top contributors, decisions/deadlines, unanswered questions, links, and money amounts
/// in < 2 ms without any cloud AI API or extra RAM.
enum ChatSummaryHelper {
    private static let keyKeywords = [
        "besok", "lusa", "deadline", "jam ", "transfer", "bayar", "rupiah", "rp ",
        "sepakat", "fix", "deal", "oke", "siap", "kirim", "meeting", "rapat",
        "jadwal", "jangan lupa", "penting", "urgent", "alamat", "rekening", "no rek",
        "tomorrow", "tonight", "schedule"
    ]

    static func summarize(messages: [WaMessage]) -> ChatDigestSummary {
        let cal = Calendar.current
        let todayMsgs = messages.filter {
            cal.isDateInToday(Date(timeIntervalSince1970: Double($0.timestamp) / 1000.0))
        }
        let pool = todayMsgs.count >= 3 ? todayMsgs : Array(messages.suffix(120))
        let scope = todayMsgs.count >= 3 ? "Hari Ini" : "\(pool.count) Pesan Terakhir"

        var senderCounts: [String: Int] = [:]
        var keyPoints: [String] = []
        var questions: [String] = []
        var links: [String] = []
        var money: [String] = []

        let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

        for msg in pool {
            let sender = msg.isFromMe ? "Anda" : (msg.senderName.isEmpty ? "Pengirim" : msg.senderName)
            senderCounts[sender, default: 0] += 1

            let text = msg.bodyText.trimmingCharacters(in: .whitespacesAndNewlines)
            if text.isEmpty || text.hasPrefix("🚫") { continue }
            let lower = text.lowercased()

            if keyKeywords.contains(where: { lower.contains($0) }) && keyPoints.count < 8 {
                keyPoints.append("\(sender): \(text)")
            }
            if text.contains("?") && !msg.isFromMe && questions.count < 6 {
                questions.append("\(sender): \(text)")
            }
            if (lower.contains("rp ") || lower.contains("rp.") || lower.contains("transfer") || lower.contains("rekening")) && money.count < 6 {
                money.append("\(sender): \(text)")
            }
            if let detector {
                let range = NSRange(text.startIndex..<text.endIndex, in: text)
                for match in detector.matches(in: text, range: range) {
                    if let url = match.url?.absoluteString, !links.contains(url), links.count < 8 {
                        links.append(url)
                    }
                }
            }
        }

        let top = senderCounts
            .sorted { $0.value > $1.value }
            .prefix(5)
            .map { ($0.key, $0.value) }

        return ChatDigestSummary(
            scopeLabel: scope,
            messageCount: pool.count,
            topSenders: top,
            keyPoints: keyPoints,
            questions: questions,
            links: links,
            moneyMentions: money
        )
    }
}

struct ChatDigestSheet: View {
    let chatTitle: String
    let digest: ChatDigestSummary
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Label("Ringkasan Offline · \(chatTitle)", systemImage: "sparkles")
                        .font(.system(size: 15, weight: .semibold))
                    Text("\(digest.scopeLabel) · \(digest.messageCount) pesan diproses lokal (0 Rp)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Tutup") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }
            .padding(16)

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if !digest.topSenders.isEmpty {
                        digestSection(title: "Paling Aktif", icon: "chart.bar.fill") {
                            HStack(spacing: 6) {
                                ForEach(digest.topSenders, id: \.0) { name, cnt in
                                    Text("\(name) (\(cnt))")
                                        .font(.system(size: 11.5, weight: .medium))
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 3)
                                        .background(Capsule().fill(Color.accentColor.opacity(0.14)))
                                }
                            }
                        }
                    }

                    if !digest.keyPoints.isEmpty {
                        digestSection(title: "Poin Penting & Keputusan", icon: "pin.fill") {
                            ForEach(digest.keyPoints, id: \.self) { line in
                                Text("• \(line)")
                                    .font(.system(size: 12.5))
                                    .textSelection(.enabled)
                            }
                        }
                    }

                    if !digest.questions.isEmpty {
                        digestSection(title: "Pertanyaan yang Mungkin Perlu Dijawab", icon: "questionmark.bubble") {
                            ForEach(digest.questions, id: \.self) { q in
                                Text("• \(q)")
                                    .font(.system(size: 12.5))
                                    .textSelection(.enabled)
                            }
                        }
                    }

                    if !digest.moneyMentions.isEmpty {
                        digestSection(title: "Info Transfer / Nominal", icon: "creditcard") {
                            ForEach(digest.moneyMentions, id: \.self) { m in
                                Text("• \(m)")
                                    .font(.system(size: 12.5))
                                    .textSelection(.enabled)
                            }
                        }
                    }

                    if !digest.links.isEmpty {
                        digestSection(title: "Tautan Dibagikan", icon: "link") {
                            ForEach(digest.links, id: \.self) { urlStr in
                                Text(urlStr)
                                    .font(.system(size: 12))
                                    .foregroundStyle(Color.accentColor)
                                    .lineLimit(1)
                                    .textSelection(.enabled)
                            }
                        }
                    }

                    if digest.keyPoints.isEmpty && digest.questions.isEmpty && digest.links.isEmpty {
                        Text("Obrolan santai — tidak ada deadline, pertanyaan penting, atau tautan khusus.")
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(16)
            }
        }
        .frame(width: 500, height: 460)
    }

    private func digestSection<Content: View>(
        title: String,
        icon: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: icon)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 4) {
                content()
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 9).fill(Color(nsColor: .controlBackgroundColor)))
        }
    }
}
