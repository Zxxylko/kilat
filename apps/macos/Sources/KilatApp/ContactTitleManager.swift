import Foundation
import SwiftUI

struct ContactTitleTag: Codable, Equatable {
    var title: String
    var colorKey: String   // "rose" | "indigo" | "blue" | "green" | "amber" | "purple" | "gray"
    var iconName: String   // SF Symbol name
}

enum ContactTitlePalette {
    static let colors: [(key: String, label: String, color: Color)] = [
        ("rose", "Rose", .pink),
        ("purple", "Ungu", .purple),
        ("indigo", "Indigo", .indigo),
        ("blue", "Biru", .blue),
        ("green", "Hijau", .green),
        ("amber", "Amber", .orange),
        ("gray", "Abu", .secondary)
    ]

    static let icons: [String] = [
        "heart.fill",
        "briefcase.fill",
        "person.2.fill",
        "house.fill",
        "star.fill",
        "tag.fill",
        "graduationcap.fill",
        "bolt.fill"
    ]

    static let quickPresets: [ContactTitleTag] = [
        ContactTitleTag(title: "Girlfriend", colorKey: "rose", iconName: "heart.fill"),
        ContactTitleTag(title: "Boyfriend", colorKey: "indigo", iconName: "heart.fill"),
        ContactTitleTag(title: "Boss", colorKey: "amber", iconName: "briefcase.fill"),
        ContactTitleTag(title: "Friend", colorKey: "blue", iconName: "person.2.fill"),
        ContactTitleTag(title: "Family", colorKey: "green", iconName: "house.fill"),
        ContactTitleTag(title: "VIP", colorKey: "purple", iconName: "star.fill")
    ]

    static func color(for key: String) -> Color {
        colors.first(where: { $0.key == key })?.color ?? .accentColor
    }
}

enum ContactTitleStore {
    private static let key = "kilat.contact_titles.v1"

    static func load() -> [String: ContactTitleTag] {
        guard let data = UserDefaults.standard.data(forKey: key),
              let decoded = try? JSONDecoder().decode([String: ContactTitleTag].self, from: data) else {
            return [:]
        }
        return decoded
    }

    static func save(_ map: [String: ContactTitleTag]) {
        if let data = try? JSONEncoder().encode(map) {
            UserDefaults.standard.set(data, forKey: key)
        }
    }
}

/// Sleek, compact tinted capsule badge for a contact's custom title.
struct ContactTitleBadgeView: View {
    let tag: ContactTitleTag
    var compact: Bool = true

    var body: some View {
        let tint = ContactTitlePalette.color(for: tag.colorKey)
        HStack(spacing: compact ? 3 : 4) {
            Image(systemName: tag.iconName)
                .font(.system(size: compact ? 8.5 : 10, weight: .semibold))
            Text(tag.title)
                .font(.system(size: compact ? 9.5 : 10.5, weight: .semibold))
                .lineLimit(1)
        }
        .foregroundStyle(tint)
        .padding(.horizontal, compact ? 5.5 : 7)
        .padding(.vertical, compact ? 1.5 : 2.5)
        .background(Capsule().fill(tint.opacity(0.14)))
        .overlay(Capsule().strokeBorder(tint.opacity(0.28), lineWidth: 0.6))
        .fixedSize(horizontal: true, vertical: false)
    }
}

/// Sheet to assign, customize, or remove a contact's Title tag.
struct ContactTitleEditorSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Atur Title Kontak", systemImage: "tag.fill")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isTitleEditorPresented = false }
                    .buttonStyle(.borderless)
            }

            if !vm.titleTargetName.isEmpty {
                Text("Untuk: \(vm.titleTargetName)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            // Live preview
            if !vm.draftContactTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                HStack(spacing: 8) {
                    Text("Preview:")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    ContactTitleBadgeView(
                        tag: ContactTitleTag(
                            title: vm.draftContactTitle.trimmingCharacters(in: .whitespacesAndNewlines),
                            colorKey: vm.draftTitleColorKey,
                            iconName: vm.draftTitleIconName
                        ),
                        compact: false
                    )
                    Spacer()
                }
            }

            // Quick 1-click presets
            VStack(alignment: .leading, spacing: 6) {
                Text("Preset Cepat:")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                HStack(spacing: 6) {
                    ForEach(ContactTitlePalette.quickPresets, id: \.title) { preset in
                        Button {
                            vm.draftContactTitle = preset.title
                            vm.draftTitleColorKey = preset.colorKey
                            vm.draftTitleIconName = preset.iconName
                        } label: {
                            ContactTitleBadgeView(tag: preset, compact: true)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }

            TextField("Atau ketik title bebas (mis. Partner, Dosen, Klien)", text: $vm.draftContactTitle)
                .textFieldStyle(.roundedBorder)

            // Color selector
            HStack(spacing: 10) {
                Text("Warna:")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                ForEach(ContactTitlePalette.colors, id: \.key) { item in
                    Button {
                        vm.draftTitleColorKey = item.key
                    } label: {
                        Circle()
                            .fill(item.color)
                            .frame(width: 18, height: 18)
                            .overlay(
                                Circle()
                                    .strokeBorder(Color.primary.opacity(vm.draftTitleColorKey == item.key ? 0.85 : 0.0), lineWidth: 2)
                                    .padding(-2)
                            )
                    }
                    .buttonStyle(.plain)
                    .help(item.label)
                }
            }

            // Icon selector
            HStack(spacing: 10) {
                Text("Ikon:")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                ForEach(ContactTitlePalette.icons, id: \.self) { icon in
                    let selected = vm.draftTitleIconName == icon
                    Button {
                        vm.draftTitleIconName = icon
                    } label: {
                        Image(systemName: icon)
                            .font(.system(size: 13))
                            .frame(width: 24, height: 24)
                            .foregroundStyle(selected ? ContactTitlePalette.color(for: vm.draftTitleColorKey) : .secondary)
                            .background(
                                RoundedRectangle(cornerRadius: 6)
                                    .fill(selected ? ContactTitlePalette.color(for: vm.draftTitleColorKey).opacity(0.16) : Color.clear)
                            )
                    }
                    .buttonStyle(.plain)
                }
            }

            HStack {
                if vm.contactTitles[vm.titleTargetJid] != nil {
                    Button("Hapus Title", role: .destructive) {
                        vm.removeContactTitle()
                    }
                    .buttonStyle(.bordered)
                }
                Spacer()
                Button("Batal") { vm.isTitleEditorPresented = false }
                    .buttonStyle(.bordered)
                Button("Simpan") {
                    vm.saveContactTitle()
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.draftContactTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .frame(width: 470)
    }
}
