import AppKit
import CommonCrypto
import CryptoKit
import Foundation
import SwiftUI
import UniformTypeIdentifiers

/// Portable password-encrypted backup (`.kilatbackup`) using Apple `CommonCrypto`
/// PBKDF2-HMAC-SHA256 (120,000 rounds) + `CryptoKit.AES.GCM`. Zero external dependencies.
enum KilatBackupCrypto {
    private static let magic = Data("KLTBKP1\0".utf8) // 8 bytes
    private static let saltLen = 16
    private static let iterations: UInt32 = 120_000

    static func encrypt(payload: Data, password: String) throws -> Data {
        guard password.count >= 6 else {
            throw NSError(domain: "KilatBackup", code: 1, userInfo: [NSLocalizedDescriptionKey: "Password minimal 6 karakter."])
        }
        var salt = Data(count: saltLen)
        let st = salt.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, saltLen, $0.baseAddress!) }
        guard st == errSecSuccess else {
            throw NSError(domain: "KilatBackup", code: 2, userInfo: [NSLocalizedDescriptionKey: "Gagal membuat salt acak."])
        }
        let key = try deriveKey(password: password, salt: salt)
        let sealed = try AES.GCM.seal(payload, using: key)
        guard let combined = sealed.combined else {
            throw NSError(domain: "KilatBackup", code: 3, userInfo: [NSLocalizedDescriptionKey: "Enkripsi gagal."])
        }
        var out = Data()
        out.append(magic)
        out.append(salt)
        out.append(combined)
        return out
    }

    static func decrypt(archive: Data, password: String) throws -> Data {
        guard archive.count > magic.count + saltLen + 28,
              archive.prefix(magic.count) == magic else {
            throw NSError(domain: "KilatBackup", code: 4, userInfo: [NSLocalizedDescriptionKey: "File bukan format .kilatbackup yang valid."])
        }
        let saltStart = magic.count
        let saltEnd = saltStart + saltLen
        let salt = archive[saltStart..<saltEnd]
        let combined = archive[saltEnd...]
        let key = try deriveKey(password: password, salt: Data(salt))
        let box = try AES.GCM.SealedBox(combined: combined)
        return try AES.GCM.open(box, using: key)
    }

    private static func deriveKey(password: String, salt: Data) throws -> SymmetricKey {
        let pwData = Data(password.utf8)
        var derived = Data(count: 32)
        let status = derived.withUnsafeMutableBytes { dkPtr in
            salt.withUnsafeBytes { saltPtr in
                pwData.withUnsafeBytes { pwPtr in
                    CCKeyDerivationPBKDF(
                        CCPBKDFAlgorithm(kCCPBKDF2),
                        pwPtr.bindMemory(to: Int8.self).baseAddress,
                        pwData.count,
                        saltPtr.bindMemory(to: UInt8.self).baseAddress,
                        salt.count,
                        CCPseudoRandomAlgorithm(kCCPRFHmacAlgSHA256),
                        iterations,
                        dkPtr.bindMemory(to: UInt8.self).baseAddress,
                        32
                    )
                }
            }
        }
        guard status == kCCSuccess else {
            throw NSError(domain: "KilatBackup", code: 5, userInfo: [NSLocalizedDescriptionKey: "Derivasi kunci PBKDF2 gagal."])
        }
        return SymmetricKey(data: derived)
    }
}

struct BackupPayload: Codable {
    let createdAtMs: Int64
    let files: [String: Data]
}

struct BackupSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Backup Terenkripsi (.kilatbackup)", systemImage: "externaldrive.badge.checkmark")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isBackupSheetPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Ekspor database chat, Api Streak, catatan memori, Lingkaran Dalam, dan Brankas Bukti secara terenkripsi AES-256-GCM ke Google Drive pribadi atau file lokal — 100% gratis (Rp 0).")
                .font(.caption)
                .foregroundStyle(.secondary)

            Divider()

            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Label("Google Drive (OAuth2 E2EE)", systemImage: "icloud.and.arrow.up")
                        .font(.system(size: 13, weight: .semibold))
                    Spacer()
                    Text(vm.gdriveStatus.connected ? (vm.gdriveStatus.accountEmail.isEmpty ? "Terhubung" : vm.gdriveStatus.accountEmail) : "Belum terhubung")
                        .font(.caption)
                        .foregroundStyle(vm.gdriveStatus.connected ? .green : .secondary)
                }

                if !vm.gdriveStatus.connected {
                    TextField("Google OAuth Client ID (Desktop App)", text: $vm.gdriveClientIdDraft)
                        .textFieldStyle(.roundedBorder)
                    SecureField("Google OAuth Client Secret (opsional)", text: $vm.gdriveClientSecretDraft)
                        .textFieldStyle(.roundedBorder)
                    Button {
                        Task { await vm.connectGDrive() }
                    } label: {
                        Label(vm.isGDriveBusy ? "Menunggu login..." : "Hubungkan Google Drive", systemImage: "person.badge.key")
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(vm.isGDriveBusy || vm.gdriveClientIdDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                } else {
                    if vm.gdriveStatus.lastBackupAtMs > 0 {
                        Text("Backup terakhir: \(KilatTheme.formatRelativeTimestamp(epochMs: vm.gdriveStatus.lastBackupAtMs)) · \(KilatTheme.formatByteCount(Int64(vm.gdriveStatus.lastBackupSize)))")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    SecureField("Password backup (min. 6 karakter)", text: $vm.backupPassword)
                        .textFieldStyle(.roundedBorder)
                    HStack(spacing: 8) {
                        Button {
                            Task { await vm.backupToGDrive() }
                        } label: {
                            Label("Backup ke Drive", systemImage: "arrow.up.circle.fill")
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(vm.isGDriveBusy || vm.backupPassword.count < 6)

                        Button {
                            Task { await vm.restoreFromGDrive() }
                        } label: {
                            Label("Pulihkan Drive", systemImage: "arrow.down.circle")
                        }
                        .buttonStyle(.bordered)
                        .disabled(vm.isGDriveBusy || vm.backupPassword.count < 6)

                        Spacer()

                        Button("Putuskan", role: .destructive) {
                            Task { await vm.disconnectGDrive() }
                        }
                        .buttonStyle(.borderless)
                        .font(.caption)
                    }
                }
            }

            Divider()

            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Media Cache Terenkripsi Lokal")
                        .font(.system(size: 12, weight: .semibold))
                    Text("\(vm.mediaCacheStats.fileCount) file tersimpan permanen (\(KilatTheme.formatByteCount(Int64(vm.mediaCacheStats.totalBytes))))")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Bersihkan") {
                    Task { await vm.clearEncryptedMediaCache() }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }

            Divider()

            HStack(spacing: 10) {
                Button {
                    vm.exportEncryptedBackup()
                } label: {
                    Label("Ekspor File Lokal...", systemImage: "arrow.up.doc")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(vm.backupPassword.count < 6)

                Button {
                    vm.restoreEncryptedBackup()
                } label: {
                    Label("Pulihkan File Lokal...", systemImage: "arrow.down.doc")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(vm.backupPassword.count < 6)
            }

            if let msg = vm.backupStatusMessage {
                Text(msg)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(18)
        .frame(width: 490)
        .task {
            await vm.refreshGDriveAndCacheStatus()
        }
    }
}
