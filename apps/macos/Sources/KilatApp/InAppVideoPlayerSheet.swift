import AVFoundation
import AVKit
import SwiftUI

/// Lightweight native macOS in-app video & video-note player (`AVKit.VideoPlayer`).
/// Hardware-accelerated on Apple Silicon, zero extra dependencies.
struct InAppVideoPlayerSheet: View {
    @ObservedObject var vm: KilatViewModel
    let videoURL: URL

    @StateObject private var holder = PlayerHolder()

    @MainActor
    final class PlayerHolder: ObservableObject {
        @Published var player: AVPlayer?
        @Published var loadError: String?
        private var statusObs: NSKeyValueObservation?

        func start(url: URL) {
            guard player == nil else { return }
            let item = AVPlayerItem(url: url)
            let p = AVPlayer(playerItem: item)
            statusObs = item.observe(\.status, options: [.new]) { [weak self] it, _ in
                Task { @MainActor in
                    if it.status == .failed {
                        self?.loadError = it.error?.localizedDescription ?? "Format video tidak dapat diputar oleh AVKit."
                    } else if it.status == .readyToPlay {
                        p.play()
                    }
                }
            }
            self.player = p
            p.play()
        }

        func stop() {
            statusObs?.invalidate()
            statusObs = nil
            player?.pause()
            player = nil
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "play.rectangle.fill")
                    .foregroundStyle(Color.accentColor)
                Text(vm.activeVideoPlayerTitle)
                    .font(.system(size: 13.5, weight: .semibold))
                    .lineLimit(1)
                Spacer()
                if let msg = vm.activeVideoPlayerMessage {
                    Button {
                        Task { await vm.saveMediaToDisk(message: msg) }
                    } label: {
                        Label("Simpan...", systemImage: "arrow.down.circle")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                Button("Buka di QuickTime") {
                    NSWorkspace.shared.open(videoURL)
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                Button("Tutup") {
                    holder.stop()
                    vm.closeInAppVideoPlayer()
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
            .padding(12)

            Divider()

            if let err = holder.loadError {
                VStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 28))
                        .foregroundStyle(.orange)
                    Text("Gagal memutar video di dalam app")
                        .font(.system(size: 13.5, weight: .semibold))
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 380)
                    Button("Putar di QuickTime Player") {
                        NSWorkspace.shared.open(videoURL)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
                .frame(width: 520, height: 340)
            } else if let player = holder.player {
                NativeAVPlayerView(player: player)
                    .frame(minWidth: 520, minHeight: 360)
                    .background(Color.black)
            } else {
                ProgressView("Memuat video...")
                    .frame(width: 520, height: 360)
            }
        }
        .frame(minWidth: 560, minHeight: 420)
        .onAppear {
            holder.start(url: videoURL)
        }
        .onDisappear {
            holder.stop()
        }
    }
}

/// Crash-proof AppKit `AVPlayerView` wrapper for macOS 27 (avoids SwiftUI `VideoPlayer`
/// generic metadata initialization bug on CLT SDKs).
private struct NativeAVPlayerView: NSViewRepresentable {
    let player: AVPlayer

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.controlsStyle = .inline
        view.showsFullScreenToggleButton = true
        view.player = player
        return view
    }

    func updateNSView(_ nsView: AVPlayerView, context: Context) {
        if nsView.player !== player {
            nsView.player = player
        }
    }
}
