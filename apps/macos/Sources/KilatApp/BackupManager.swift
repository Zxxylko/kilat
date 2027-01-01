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

            Text("Ekspor database chat, Api Streak, catatan memori, Lingkaran Dalam, dan Brankas Bukti ke 1 file terenkripsi AES-256-GCM. Simpan di iCloud Drive atau flashdisk — 100% gratis (Rp 0).")
                .font(.caption)
                .foregroundStyle(.secondary)

            SecureField("Password backup (min. 6 karakter)", text: $vm.backupPassword)
                .textFieldStyle(.roundedBorder)

            HStack(spacing: 10) {
                Button {
                    vm.exportEncryptedBackup()
                } label: {
                    Label("Ekspor Backup...", systemImage: "arrow.up.doc.fill")
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.backupPassword.count < 6)

                Button {
                    vm.restoreEncryptedBackup()
                } label: {
                    Label("Pulihkan dari File...", systemImage: "arrow.down.doc")
                }
                .buttonStyle(.bordered)
                .disabled(vm.backupPassword.count < 6)
            }

            if let msg = vm.backupStatusMessage {
                Text(msg)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(18)
        .frame(width: 460)
    }
}
