import AppKit
import SwiftUI

struct ParsedLocationInfo: Equatable {
    let latitude: Double
    let longitude: Double
    let label: String

    var coordinateText: String {
        String(format: "%.5f, %.5f", latitude, longitude)
    }

    var appleMapsURL: URL? {
        URL(string: "http://maps.apple.com/?ll=\(latitude),\(longitude)&q=\(label.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? "Lokasi")")
    }
}

/// Offline extractor for voluntarily shared locations (Google Maps / Apple Maps / `geo:` links).
enum LocationCardHelper {
    static func extract(from text: String) -> ParsedLocationInfo? {
        let lower = text.lowercased()
        guard lower.contains("maps.google.")
                || lower.contains("google.com/maps")
                || lower.contains("maps.apple.com")
                || lower.contains("geo:") else {
            return nil
        }

        // Match standard `lat,lng` pair like `-6.20876,106.84560`
        let pattern = #"(-?\d{1,2}\.\d{3,8})\s*,\s*(-?\d{1,3}\.\d{3,8})"#
        guard let regex = try? NSRegularExpression(pattern: pattern),
              let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let latRange = Range(match.range(at: 1), in: text),
              let lonRange = Range(match.range(at: 2), in: text),
              let lat = Double(text[latRange]),
              let lon = Double(text[lonRange]),
              (-90...90).contains(lat),
              (-180...180).contains(lon) else {
            return nil
        }
        return ParsedLocationInfo(latitude: lat, longitude: lon, label: "Lokasi Dibagikan")
    }
}

/// Native Apple HIG card rendered inside chat bubbles for voluntarily shared locations.
struct LocationCardView: View {
    let info: ParsedLocationInfo
    let isFromMe: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                ZStack {
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .fill(isFromMe ? Color.white.opacity(0.22) : Color.red.opacity(0.14))
                        .frame(width: 30, height: 30)
                    Image(systemName: "mappin.and.ellipse")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(isFromMe ? .white : .red)
                }
                VStack(alignment: .leading, spacing: 1) {
                    Text(info.label)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(isFromMe ? .white : .primary)
                    Text(info.coordinateText)
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(isFromMe ? .white.opacity(0.85) : .secondary)
                }
                Spacer(minLength: 4)
            }

            HStack(spacing: 8) {
                Button {
                    if let url = info.appleMapsURL {
                        NSWorkspace.shared.open(url)
                    }
                } label: {
                    Label("Buka di Maps", systemImage: "map")
                        .font(.system(size: 11, weight: .medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(info.coordinateText, forType: .string)
                } label: {
                    Label("Salin", systemImage: "doc.on.doc")
                        .font(.system(size: 11))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }
        }
        .padding(8)
        .background(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(isFromMe ? Color.white.opacity(0.14) : Color.primary.opacity(0.05))
        )
    }
}
