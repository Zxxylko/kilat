import AppKit
import KilatCore
import SwiftUI

/// Settings sheet for Unique Features (Ghost Mode, Anti-Delete Vault, Scheduled Messages)
/// and the 100% Free Local REST/WebSocket API + HMAC Webhook (`127.0.0.1` + Cloudflare Tunnel guide).
struct SettingsAndApiSheet: View {
    @ObservedObject var vm: KilatViewModel
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Label("Pengaturan Kilat, Fitur Unik & API", systemImage: "slider.horizontal.3")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Selesai") { dismiss() }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
            }
            .padding(16)

            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    // 1. Unique Privacy Features
                    sectionBox(title: "Fitur Privasi & Unik (100% Lokal & Gratis)", icon: "sparkles") {
                        Toggle(isOn: $vm.draftSettings.ghostMode) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Ghost Mode (Mode Siluman)")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Baca pesan tanpa mengirim centang biru (read receipt) ke pengirim.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }

                        Divider()

                        Toggle(isOn: $vm.draftSettings.antiDeleteEnabled) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Anti-Delete Vault")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Simpan salinan teks asli di SQLCipher saat pengirim menekan Hapus untuk Semua Orang.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }

                        Divider()

                        HStack(spacing: 10) {
                            Text("Retensi Brankas (Auto-Prune):")
                                .font(.system(size: 12.5))
                                .foregroundStyle(.secondary)
                            Picker("Retensi", selection: $vm.vaultRetentionDays) {
                                Text("30 hari").tag(30)
                                Text("90 hari").tag(90)
                                Text("1 tahun").tag(365)
                                Text("Selamanya").tag(0)
                            }
                            .labelsHidden()
                            .frame(width: 110)
                            Spacer()
                            Button("Bersihkan") {
                                Task { await vm.runVaultPruneNow() }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }

                    // 1b. Focus Shield (VIP Lingkaran Dalam Bypass) & Portable Encrypted Backup
                    sectionBox(title: "Focus Shield & Backup Terenkripsi", icon: "moon.stars") {
                        Toggle(isOn: $vm.focusModeEnabled) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Aktifkan Focus Shield (Jadwal Hening)")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Redam notifikasi biasa di luar jam aktif tanpa membisukan Lingkaran Dalam.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }

                        if vm.focusModeEnabled {
                            HStack(spacing: 12) {
                                Text("Jam Aktif:")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                Picker("Mulai", selection: $vm.focusStartHour) {
                                    ForEach(0..<24, id: \.self) { h in
                                        Text(String(format: "%02d:00", h)).tag(h)
                                    }
                                }
                                .frame(width: 82)
                                Text("s/d")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                Picker("Selesai", selection: $vm.focusEndHour) {
                                    ForEach(0..<24, id: \.self) { h in
                                        Text(String(format: "%02d:00", h)).tag(h)
                                    }
                                }
                                .frame(width: 82)
                                Spacer()
                            }
                            Toggle("Izinkan Lingkaran Dalam (VIP Bypass)", isOn: $vm.focusVipBypass)
                                .font(.system(size: 12.5))
                        }

                        Divider()

                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Portable Backup (.kilatbackup)")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Ekspor/pulihkan seluruh database terenkripsi AES-256-GCM dengan passwordmu sendiri.")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Kelola Backup...") {
                                vm.isSettingsSheetPresented = false
                                vm.isBackupSheetPresented = true
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }

                    // 2. Local REST + WebSocket API
                    sectionBox(title: "Local REST & WebSocket API (127.0.0.1)", icon: "network") {
                        Toggle(isOn: $vm.draftSettings.apiEnabled) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("Aktifkan Server API Lokal")
                                    .font(.system(size: 13, weight: .medium))
                                Text("Bind khusus ke 127.0.0.1 (aman, tidak terbuka ke Wi-Fi publik).")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }

                        HStack(spacing: 10) {
                            Text("Port API:")
                                .font(.system(size: 12.5))
                                .foregroundStyle(.secondary)
                            TextField("8787", value: $vm.draftSettings.apiPort, format: .number)
                                .textFieldStyle(.roundedBorder)
                                .frame(width: 90)
                            Spacer()
                            Button("Salin URL") {
                                let url = "http://127.0.0.1:\(vm.draftSettings.apiPort)"
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(url, forType: .string)
                                vm.infoToast = "URL API disalin: \(url)"
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }

                        HStack(spacing: 8) {
                            Text("Bearer Token (macOS Keychain):")
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                            Spacer()
                            Button {
                                Task { await vm.copyApiToken() }
                            } label: {
                                Label("Salin Token", systemImage: "doc.on.doc")
                                    .font(.system(size: 11.5))
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)

                            Button {
                                Task { await vm.rotateApiToken() }
                            } label: {
                                Label("Acak Ulang", systemImage: "arrow.triangle.2.circlepath")
                                    .font(.system(size: 11.5))
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }

                        VStack(alignment: .leading, spacing: 4) {
                            Text("Akses dari Server Lain (100% Gratis via Cloudflare Tunnel):")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            HStack {
                                Text("cloudflared tunnel --url http://127.0.0.1:\(vm.draftSettings.apiPort)")
                                    .font(.system(size: 11, design: .monospaced))
                                    .textSelection(.enabled)
                                    .lineLimit(1)
                                Spacer()
                                Button("Salin") {
                                    NSPasteboard.general.clearContents()
                                    NSPasteboard.general.setString(
                                        "cloudflared tunnel --url http://127.0.0.1:\(vm.draftSettings.apiPort)",
                                        forType: .string
                                    )
                                    vm.infoToast = "Perintah Cloudflare Tunnel disalin."
                                }
                                .buttonStyle(.borderless)
                                .font(.caption)
                            }
                            .padding(8)
                            .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.05)))
                        }
                    }

                    // 3. Outbound HMAC Webhook
                    sectionBox(title: "Webhook Keluar (HMAC-SHA256, 0 Rupiah)", icon: "paperplane.circle") {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("URL Tujuan (wajib https:// atau http://127.0.0.1)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            TextField("https://worker-kamu.workers.dev/kilat-hook", text: $vm.draftSettings.webhookUrl)
                                .textFieldStyle(.roundedBorder)
                        }

                        VStack(alignment: .leading, spacing: 4) {
                            Text("Webhook Secret (X-Kilat-Signature)")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            SecureField("Opsional — rahasia HMAC-SHA256", text: $vm.draftSettings.webhookSecret)
                                .textFieldStyle(.roundedBorder)
                        }

                        HStack {
                            Button("Tes Webhook") {
                                Task { await vm.sendTestWebhook() }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .disabled(vm.draftSettings.webhookUrl.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                            Spacer()

                            Button("Simpan Pengaturan") {
                                Task { await vm.saveFeatureSettings() }
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                    }

                    // 4. Scheduled Messages Queue
                    sectionBox(title: "Antrean Pesan Terjadwal (\(vm.scheduledMessages.count))", icon: "calendar.badge.clock") {
                        if vm.scheduledMessages.isEmpty {
                            Text("Belum ada pesan terjadwal. Klik ikon jam di samping tombol kirim untuk menjadwalkan pesan.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(vm.scheduledMessages, id: \.id) { item in
                                HStack {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text("\(item.chatTitle) · \(KilatTheme.formatRelativeTimestamp(epochMs: item.sendAtMs))")
                                            .font(.system(size: 11.5, weight: .semibold))
                                        Text(item.bodyText)
                                            .font(.system(size: 12))
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                    Spacer()
                                    Button("Batalkan") {
                                        Task { await vm.cancelScheduledMessage(id: item.id) }
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.mini)
                                }
                                .padding(6)
                                .background(RoundedRectangle(cornerRadius: 7).fill(Color.primary.opacity(0.04)))
                            }
                        }
                    }
                }
                .padding(16)
            }
        }
        .frame(width: 560, height: 610)
        .onAppear {
            Task { await vm.refreshSettingsAndScheduled() }
        }
    }

    private func sectionBox<Content: View>(
        title: String,
        icon: String,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(title, systemImage: icon)
                .font(.system(size: 12.5, weight: .semibold))
                .foregroundStyle(.primary)
            VStack(alignment: .leading, spacing: 10) {
                content()
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color(nsColor: .controlBackgroundColor)))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        }
    }
}
