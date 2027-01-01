import AppKit
import SwiftUI

/// Screen S01: Pure, lightweight WhatsApp Linked-Devices QR & Phone Pairing screen.
struct OnboardingView: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        ZStack {
            Color(nsColor: .windowBackgroundColor).ignoresSafeArea()

            ScrollView {
                VStack(spacing: 20) {
                    headerSection
                    whatsappLinkingCard

                    if let err = vm.errorBanner ?? vm.waSnapshot.errorMessage {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.octagon.fill")
                                .foregroundStyle(.red)
                            Text(err)
                                .font(.system(size: 12))
                                .foregroundStyle(.primary)
                                .textSelection(.enabled)
                            Spacer()
                            Button {
                                vm.errorBanner = nil
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 10))
                            }
                            .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                        .background(RoundedRectangle(cornerRadius: 10).fill(Color.red.opacity(0.12)))
                        .frame(maxWidth: 660)
                    }

                    HStack(spacing: 18) {
                        securityPill(icon: "lock.fill", text: "Signal E2EE")
                        securityPill(icon: "key.icloud", text: "macOS Keychain")
                        securityPill(icon: "externaldrive.fill.badge.checkmark", text: "SQLCipher AES-256")
                        securityPill(icon: "cpu", text: "100% Native SwiftUI + Rust")
                    }
                }
                .padding(.horizontal, 28)
                .padding(.vertical, 26)
                .frame(maxWidth: .infinity)
            }
        }
    }

    private var headerSection: some View {
        VStack(spacing: 8) {
            ZStack {
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .fill(
                        LinearGradient(
                            colors: [
                                Color(red: 0.07, green: 0.58, blue: 0.42),
                                Color(red: 0.04, green: 0.38, blue: 0.32)
                            ],
                            startPoint: .topLeading,
                            endPoint: .bottomTrailing
                        )
                    )
                    .frame(width: 58, height: 58)
                    .shadow(color: .black.opacity(0.14), radius: 8, y: 3)

                Image(systemName: "bolt.fill")
                    .font(.system(size: 27, weight: .semibold))
                    .foregroundStyle(.white)
            }

            Text("Tautkan WhatsApp ke Kilat")
                .font(.system(size: 22, weight: .semibold))

            Text("Pindai kode QR langsung dari WhatsApp di HP Anda — ultra-ringan, 100% native macOS, dan terenkripsi SQLCipher.")
                .font(.system(size: 13))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 500)
        }
    }

    private var whatsappLinkingCard: some View {
        VStack(spacing: 18) {
            HStack(spacing: 8) {
                pairingTabButton(title: "Scan Kode QR dari HP", icon: "qrcode", active: !vm.usePhonePairCode) {
                    vm.usePhonePairCode = false
                }
                pairingTabButton(title: "Tautkan dengan Nomor HP", icon: "iphone.gen3", active: vm.usePhonePairCode) {
                    vm.usePhonePairCode = true
                }
            }
            .padding(4)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color.primary.opacity(0.06)))

            if vm.waSnapshot.phase == "syncing" {
                syncingProgressView
            } else if vm.usePhonePairCode {
                phonePairCodeContent
            } else {
                qrCodeScanContent
            }
        }
        .padding(24)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.primary.opacity(0.09), lineWidth: 1))
        .frame(width: 660)
    }

    private var qrCodeScanContent: some View {
        HStack(alignment: .center, spacing: 28) {
            VStack(alignment: .leading, spacing: 14) {
                Text("Cara Menautkan Perangkat")
                    .font(.system(size: 15, weight: .semibold))

                stepRow(number: "1", text: "Buka **WhatsApp** di HP Anda")
                stepRow(number: "2", text: "Ketuk **Pengaturan** (iPhone) atau menu **⋮** (Android) → **Perangkat Tertaut**")
                stepRow(number: "3", text: "Ketuk **Tautkan Perangkat**, lalu arahkan kamera HP ke kode QR di samping")

                Divider().padding(.vertical, 2)
                statusBadgeView

                Button {
                    vm.usePhonePairCode = true
                } label: {
                    Label("Tautkan dengan nomor telepon saja", systemImage: "number.square")
                        .font(.system(size: 12, weight: .medium))
                }
                .buttonStyle(.link)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            ZStack {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(Color.white)
                    .frame(width: 248, height: 248)
                    .shadow(color: .black.opacity(0.10), radius: 10, y: 3)

                if let qrPayload = vm.waSnapshot.qrCode,
                   !qrPayload.isEmpty,
                   let qrImg = SafetyQrGenerator.makeQrImage(payload: qrPayload, dimension: 216) {
                    Image(nsImage: qrImg)
                        .interpolation(.none)
                        .resizable()
                        .frame(width: 216, height: 216)
                        .accessibilityLabel("Kode QR WhatsApp")
                } else if ["qr_expired", "error", "logged_out"].contains(vm.waSnapshot.phase) {
                    VStack(spacing: 12) {
                        Image(systemName: "arrow.clockwise.circle.fill")
                            .font(.system(size: 38))
                            .foregroundStyle(Color(red: 0.07, green: 0.52, blue: 0.38))
                        Text("Kode QR Kedaluwarsa")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.black.opacity(0.82))
                        Button("Muat Ulang QR") {
                            Task { await vm.restartWhatsAppQr() }
                        }
                        .buttonStyle(.borderedProminent)
                    }
                    .padding(16)
                } else {
                    VStack(spacing: 12) {
                        ProgressView()
                        Text("Menyiapkan Kode QR\nWhatsApp...")
                            .font(.system(size: 12.5, weight: .medium))
                            .foregroundStyle(.black.opacity(0.7))
                            .multilineTextAlignment(.center)
                    }
                }
            }
        }
    }

    private var phonePairCodeContent: some View {
        VStack(spacing: 16) {
            Text("Masukkan nomor WhatsApp Anda (mis. `08123456789` atau `628123456789`), lalu masukkan kode 8 karakter di HP Anda.")
                .font(.system(size: 12.5))
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 500)

            HStack(spacing: 10) {
                HStack(spacing: 8) {
                    Image(systemName: "phone.fill").foregroundStyle(.secondary)
                    TextField("Nomor WhatsApp (mis. 081234567890)", text: $vm.waPairPhoneNumber)
                        .textFieldStyle(.plain)
                        .font(.system(size: 13.5))
                        .onSubmit { Task { await vm.requestWhatsAppPairCode() } }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
                .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.primary.opacity(0.14), lineWidth: 1))
                .frame(width: 280)

                Button {
                    Task { await vm.requestWhatsAppPairCode() }
                } label: {
                    HStack(spacing: 6) {
                        if vm.isBusy { ProgressView().controlSize(.small) }
                        Text("Buat Kode Tautan").font(.system(size: 13, weight: .semibold))
                    }
                    .padding(.horizontal, 10)
                    .frame(height: 30)
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.isBusy || vm.waPairPhoneNumber.trimmingCharacters(in: .whitespacesAndNewlines).count < 7)
            }

            if let code = vm.waSnapshot.pairCode, !code.isEmpty {
                VStack(spacing: 10) {
                    Text(code)
                        .font(.system(size: 30, weight: .bold, design: .monospaced))
                        .kerning(3)
                        .padding(.horizontal, 24)
                        .padding(.vertical, 12)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.accentColor.opacity(0.12)))
                        .textSelection(.enabled)

                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(code, forType: .string)
                    } label: {
                        Label("Salin Kode", systemImage: "doc.on.doc").font(.system(size: 12))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }
        }
        .padding(.vertical, 8)
    }

    private var syncingProgressView: some View {
        VStack(spacing: 14) {
            ProgressView(value: Double(max(5, vm.waSnapshot.syncProgress)), total: 100.0)
                .frame(width: 360)
            HStack(spacing: 8) {
                Image(systemName: "checkmark.seal.fill").foregroundStyle(.green)
                Text("Tertaut! Menyinkronkan & mengenkripsi riwayat chat (\(vm.waSnapshot.syncedChats) percakapan)...")
                    .font(.system(size: 13, weight: .medium))
            }
        }
        .padding(.vertical, 28)
    }

    private var statusBadgeView: some View {
        HStack(spacing: 7) {
            switch vm.waSnapshot.phase {
            case "qr_ready":
                Circle().fill(Color.green).frame(width: 8, height: 8)
                Text("Kode QR aktif · Siap dipindai dari HP").font(.system(size: 12, weight: .medium))
            case "connecting":
                ProgressView().controlSize(.mini)
                Text("Menghubungkan ke WhatsApp...").font(.system(size: 12)).foregroundStyle(.secondary)
            case "qr_expired":
                Circle().fill(Color.orange).frame(width: 8, height: 8)
                Text("Kode QR kedaluwarsa").font(.system(size: 12)).foregroundStyle(.orange)
            default:
                Circle().fill(Color.secondary).frame(width: 8, height: 8)
                Text("Status: \(vm.waSnapshot.phase)").font(.system(size: 12)).foregroundStyle(.secondary)
            }
            Spacer()
            Button {
                Task { await vm.restartWhatsAppQr() }
            } label: {
                Image(systemName: "arrow.clockwise").font(.system(size: 11.5))
            }
            .buttonStyle(.borderless)
            .help("Muat ulang kode QR")
        }
    }

    private func pairingTabButton(title: String, icon: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: icon)
                .font(.system(size: 12.5, weight: active ? .semibold : .regular))
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(active ? Color(nsColor: .windowBackgroundColor) : Color.clear))
                .foregroundStyle(active ? Color.primary : Color.secondary)
        }
        .buttonStyle(.plain)
    }

    private func stepRow(number: String, text: LocalizedStringKey) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Text(number)
                .font(.system(size: 11.5, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 20, height: 20)
                .background(Circle().fill(Color(red: 0.07, green: 0.52, blue: 0.38)))
            Text(text)
                .font(.system(size: 12.5))
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func securityPill(icon: String, text: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: icon).font(.system(size: 11))
            Text(text).font(.system(size: 11, weight: .medium))
        }
        .foregroundStyle(.secondary)
    }
}
