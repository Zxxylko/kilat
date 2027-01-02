import AVFoundation
import KilatCore
import SwiftUI

/// Native macOS Call & Video Call Banner/Window backed by `AVAudioEngine`
/// with Apple Voice Processing echo cancellation (0 MB extra binary overhead).
struct FloatingReactionBubble: Identifiable {
    let id = UUID()
    let emoji: String
    let offsetX: CGFloat
}

@MainActor
final class CallManager: ObservableObject {
    @Published var isInCall: Bool = false
    @Published var isMuted: Bool = false
    @Published var isCameraOn: Bool = false
    @Published var isScreenSharing: Bool = false
    @Published var floatingReactions: [FloatingReactionBubble] = []
    @Published var peerName: String = ""
    @Published var callDurationSecs: Int = 0
    @Published var callPhase: String = "idle"
    @Published var audioError: String?
    @Published var micLevel: Double = 0.0
    @Published var localVideoFrame: CGImage?
    @Published var remoteVideoFrame: CGImage?

    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var pcmFormat16k: AVAudioFormat?
    private var playoutTask: Task<Void, Never>?
    private var timerTask: Task<Void, Never>?
    private var toneTask: Task<Void, Never>?
    private let videoEngine = VideoCallEngine()
    private var activeBackend: KilatBackendActor?

    func startIncomingRingtone() {
        guard toneTask == nil, !isInCall else { return }
        toneTask = Task.detached(priority: .utility) {
            while !Task.isCancelled {
                Self.playTonePulse(freqA: 523.25, freqB: 659.25, durationSec: 0.35, volume: 0.22)
                try? await Task.sleep(for: .milliseconds(450))
                if Task.isCancelled { break }
                Self.playTonePulse(freqA: 659.25, freqB: 783.99, durationSec: 0.45, volume: 0.20)
                try? await Task.sleep(for: .milliseconds(2100))
            }
        }
    }

    func startOutgoingRingback() {
        stopTones()
        toneTask = Task.detached(priority: .utility) {
            while !Task.isCancelled {
                // Classic Indonesian / ITU-T 425 Hz ringback tone: 1.0s ON, 2.0s OFF
                Self.playTonePulse(freqA: 425.0, freqB: 425.0, durationSec: 1.0, volume: 0.14)
                try? await Task.sleep(for: .milliseconds(3000))
            }
        }
    }

    func stopTones() {
        toneTask?.cancel()
        toneTask = nil
    }

    /// Synthesizes a smooth, click-free dual-sine PCM WAV pulse in memory (0 KB bundled assets).
    nonisolated private static func playTonePulse(freqA: Double, freqB: Double, durationSec: Double, volume: Double) {
        let sampleRate: Double = 22_050
        let count = Int(sampleRate * durationSec)
        guard count > 0 else { return }

        var wav = Data(capacity: 44 + count * 2)
        let dataBytes = UInt32(count * 2)
        let chunkSize = 36 + dataBytes
        let byteRate = UInt32(sampleRate) * 2

        wav.append(contentsOf: Array("RIFF".utf8))
        wav.append(contentsOf: withUnsafeBytes(of: chunkSize.littleEndian) { Array($0) })
        wav.append(contentsOf: Array("WAVEfmt ".utf8))
        wav.append(contentsOf: withUnsafeBytes(of: UInt32(16).littleEndian) { Array($0) })
        wav.append(contentsOf: withUnsafeBytes(of: UInt16(1).littleEndian) { Array($0) }) // PCM
        wav.append(contentsOf: withUnsafeBytes(of: UInt16(1).littleEndian) { Array($0) }) // mono
        wav.append(contentsOf: withUnsafeBytes(of: UInt32(sampleRate).littleEndian) { Array($0) })
        wav.append(contentsOf: withUnsafeBytes(of: byteRate.littleEndian) { Array($0) })
        wav.append(contentsOf: withUnsafeBytes(of: UInt16(2).littleEndian) { Array($0) }) // block align
        wav.append(contentsOf: withUnsafeBytes(of: UInt16(16).littleEndian) { Array($0) }) // bits/sample
        wav.append(contentsOf: Array("data".utf8))
        wav.append(contentsOf: withUnsafeBytes(of: dataBytes.littleEndian) { Array($0) })

        let fade = max(1, Int(sampleRate * 0.02))
        for i in 0..<count {
            let t = Double(i) / sampleRate
            var env = 1.0
            if i < fade { env = Double(i) / Double(fade) }
            else if i > count - fade { env = Double(count - i) / Double(fade) }
            let sample = 0.5 * (sin(2.0 * .pi * freqA * t) + sin(2.0 * .pi * freqB * t)) * volume * env
            let pcm = Int16(max(-1.0, min(1.0, sample)) * Double(Int16.max))
            wav.append(contentsOf: withUnsafeBytes(of: pcm.littleEndian) { Array($0) })
        }

        if let sound = NSSound(data: wav) {
            sound.play()
        }
    }

    func beginAudioPump(backend: KilatBackendActor, peerName: String, isVideo: Bool, initialPhase: String = "ringing") {
        stopAudio()
        self.activeBackend = backend
        self.peerName = peerName
        self.isCameraOn = isVideo
        self.isMuted = false
        self.isInCall = true
        self.callDurationSecs = 0
        self.callPhase = initialPhase
        self.audioError = nil

        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: 16_000,
            channels: 1,
            interleaved: true
        ) else { return }
        self.pcmFormat16k = targetFormat

        let engine = AVAudioEngine()
        let player = AVAudioPlayerNode()
        engine.attach(player)
        engine.connect(player, to: engine.mainMixerNode, format: targetFormat)

        do {
            // Try Voice Processing echo cancellation; if hardware refuses, fall back cleanly
            // so the microphone still transmits instead of failing silently.
            try? engine.inputNode.setVoiceProcessingEnabled(true)
            let inputNode = engine.inputNode
            let inputFormat = inputNode.outputFormat(forBus: 0)
            let fallbackFormat = inputNode.inputFormat(forBus: 0)
            let tapFormat = inputFormat.sampleRate > 0 && inputFormat.channelCount > 0
                ? inputFormat
                : (fallbackFormat.sampleRate > 0 && fallbackFormat.channelCount > 0 ? fallbackFormat : nil)

            Self.installMicTap(
                on: inputNode,
                format: tapFormat,
                backend: backend,
                onLevel: { [weak self] level in
                    Task { @MainActor in self?.micLevel = level }
                }
            )
            try engine.start()
            player.play()
            self.audioEngine = engine
            self.playerNode = player
        } catch {
            self.audioError = "Audio/mikrofon gagal: \(error.localizedDescription)"
        }

        playoutTask = Task.detached(priority: .userInitiated) { [weak self] in
            while !Task.isCancelled {
                let pcm = backend.popCallAudioPcm(timeoutMs: 60)
                if pcm.isEmpty { continue }
                await self?.schedulePlayout(samples: pcm)
            }
        }

        if initialPhase == "ringing" {
            startOutgoingRingback()
        } else {
            stopTones()
        }

        if isVideo {
            startVideo(backend: backend)
        }

        timerTask = Task { [weak self] in
            var tickMs = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(333))
                guard let self, self.isInCall else { break }
                let phase = backend.getWhatsappCallPhase()
                if phase == "ended" {
                    let err = backend.getWhatsappCallLastError()
                    self.stopAudio()
                    self.audioError = err
                    break
                }
                if phase == "connected" || self.callPhase == "connected" {
                    if self.callPhase != "connected" {
                        self.callPhase = "connected"
                        self.stopTones()
                        tickMs = 0
                    }
                    tickMs += 333
                    if tickMs >= 1000 {
                        tickMs -= 1000
                        self.callDurationSecs += 1
                    }
                }
            }
        }
    }

    func startVideo(backend: KilatBackendActor, screenShare: Bool = false) {
        isCameraOn = !screenShare
        isScreenSharing = screenShare
        videoEngine.start(
            backend: backend,
            captureScreen: screenShare,
            onLocalFrame: { [weak self] img in
                Task { @MainActor in self?.localVideoFrame = img }
            },
            onRemoteFrame: { [weak self] img in
                Task { @MainActor in self?.remoteVideoFrame = img }
            }
        )
    }

    func switchVideoSource(screenShare: Bool) {
        isScreenSharing = screenShare
        isCameraOn = !screenShare
        videoEngine.switchCaptureSource(screen: screenShare)
    }

    func stopVideo() {
        isCameraOn = false
        isScreenSharing = false
        videoEngine.stop()
        localVideoFrame = nil
        remoteVideoFrame = nil
    }

    func pushFloatingReaction(_ emoji: String) {
        let bubble = FloatingReactionBubble(emoji: emoji, offsetX: CGFloat.random(in: -90...90))
        floatingReactions.append(bubble)
        if floatingReactions.count > 12 {
            floatingReactions.removeFirst(floatingReactions.count - 12)
        }
        let targetId = bubble.id
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(1600))
            self?.floatingReactions.removeAll { $0.id == targetId }
        }
    }

    private func schedulePlayout(samples: [Int16]) {
        guard let player = playerNode,
              let format = pcmFormat16k,
              let buf = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(samples.count)),
              let dst = buf.int16ChannelData?[0] else { return }
        buf.frameLength = AVAudioFrameCount(samples.count)
        samples.withUnsafeBufferPointer { src in
            guard let base = src.baseAddress else { return }
            dst.update(from: base, count: samples.count)
        }
        player.scheduleBuffer(buf)
    }

    func stopAudio() {
        stopTones()
        playoutTask?.cancel()
        playoutTask = nil
        timerTask?.cancel()
        timerTask = nil
        videoEngine.stop()
        audioEngine?.inputNode.removeTap(onBus: 0)
        playerNode?.stop()
        audioEngine?.stop()
        audioEngine = nil
        playerNode = nil
        isInCall = false
        isCameraOn = false
        isScreenSharing = false
        floatingReactions = []
        isMuted = false
        callDurationSecs = 0
        callPhase = "idle"
        micLevel = 0.0
        localVideoFrame = nil
        remoteVideoFrame = nil
    }

    /// Universal `nonisolated` microphone tap that works across any macOS input format
    /// (mono, stereo, or multi-channel VoiceProcessing aggregate; 44.1 / 48 / 96 kHz;
    /// Float32 or Int16) and resamples directly to 16 kHz mono `Int16` PCM for Opus.
    /// Running `nonisolated` prevents Swift 6 `@MainActor` `SIGTRAP` on the audio thread.
    nonisolated private static func installMicTap(
        on inputNode: AVAudioInputNode,
        format: AVAudioFormat?,
        backend: KilatBackendActor,
        onLevel: @escaping @Sendable (Double) -> Void
    ) {
        final class Throttle: @unchecked Sendable {
            var count = 0
        }
        let throttle = Throttle()
        inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
            let frameLen = Int(buffer.frameLength)
            guard frameLen > 0 else { return }
            let srcRate = max(buffer.format.sampleRate, 1.0)
            let channels = max(Int(buffer.format.channelCount), 1)
            let isInterleaved = buffer.format.isInterleaved

            // Downmix to mono Float32 [-1.0, 1.0].
            var mono = [Float](repeating: 0, count: frameLen)
            if let floatChannels = buffer.floatChannelData {
                if isInterleaved {
                    let src = floatChannels[0]
                    for i in 0..<frameLen {
                        var sum: Float = 0
                        let base = i * channels
                        for ch in 0..<channels { sum += src[base + ch] }
                        mono[i] = sum / Float(channels)
                    }
                } else {
                    for ch in 0..<channels {
                        let src = floatChannels[ch]
                        for i in 0..<frameLen { mono[i] += src[i] }
                    }
                    let inv = 1.0 / Float(channels)
                    for i in 0..<frameLen { mono[i] *= inv }
                }
            } else if let int16Channels = buffer.int16ChannelData {
                let scale: Float = 1.0 / Float(Int16.max)
                if isInterleaved {
                    let src = int16Channels[0]
                    for i in 0..<frameLen {
                        var sum: Float = 0
                        let base = i * channels
                        for ch in 0..<channels { sum += Float(src[base + ch]) * scale }
                        mono[i] = sum / Float(channels)
                    }
                } else {
                    for ch in 0..<channels {
                        let src = int16Channels[ch]
                        for i in 0..<frameLen { mono[i] += Float(src[i]) * scale }
                    }
                    let inv = 1.0 / Float(channels)
                    for i in 0..<frameLen { mono[i] *= inv }
                }
            } else {
                return
            }

            // Linear resample to 16 kHz mono Int16.
            let outCount = max(1, Int((Double(frameLen) * 16_000.0 / srcRate).rounded()))
            var outPcm = [Int16](repeating: 0, count: outCount)
            var peak: Float = 0
            let step = srcRate / 16_000.0
            for j in 0..<outCount {
                let pos = Double(j) * step
                let idx = min(Int(pos), frameLen - 1)
                let nextIdx = min(idx + 1, frameLen - 1)
                let frac = Float(pos - Double(idx))
                let s = mono[idx] * (1.0 - frac) + mono[nextIdx] * frac
                let clamped = max(-1.0, min(1.0, s))
                let absVal = abs(clamped)
                if absVal > peak { peak = absVal }
                outPcm[j] = Int16(clamped * Float(Int16.max))
            }

            backend.pushCallAudioPcm(outPcm)

            throttle.count += 1
            if throttle.count % 4 == 0 {
                onLevel(min(1.0, Double(peak) * 2.5))
            }
        }
    }

    static func formatDuration(_ secs: Int) -> String {
        String(format: "%02d:%02d", secs / 60, secs % 60)
    }
}

struct IncomingCallBannerView: View {
    let callerName: String
    let isVideo: Bool
    let trust: CallerTrustReport?
    let onAcceptVoice: () -> Void
    let onQuickVerifyReply: () -> Void
    let onPingCircle: () -> Void
    let onReject: () -> Void
    let onRejectAndFlag: () -> Void

    private var accentColor: Color {
        guard let trust else { return .orange }
        return CyberShieldStyle.color(for: trust.level)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 12) {
                ZStack {
                    Circle()
                        .fill(accentColor.opacity(0.18))
                        .frame(width: 36, height: 36)
                    Image(systemName: isVideo ? "video.fill" : "phone.fill")
                        .foregroundStyle(accentColor)
                }

                VStack(alignment: .leading, spacing: 2) {
                    Text(isVideo ? "Panggilan Video Masuk" : "Panggilan Suara Masuk")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(accentColor)
                    Text(callerName)
                        .font(.system(size: 13.5, weight: .semibold))
                        .lineLimit(1)
                }

                Spacer()

                if let trust {
                    CallerTrustBadgeView(report: trust)
                }
            }

            if let trust {
                if let reasonLine = trust.reasons.prefix(2).joined(separator: " • ") as String?,
                   !reasonLine.isEmpty {
                    Text(reasonLine)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
                if trust.level != "trusted" {
                    Text(trust.verificationPrompt)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.primary)
                        .padding(7)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .fill(accentColor.opacity(0.09))
                        )
                }
            }

            HStack(spacing: 6) {
                Button("Tolak", action: onReject)
                    .buttonStyle(.bordered)
                    .tint(.red)
                    .controlSize(.small)

                if trust?.level != "trusted" {
                    Button {
                        onQuickVerifyReply()
                    } label: {
                        Label("Tanya Dulu", systemImage: "text.bubble")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button {
                        onPingCircle()
                    } label: {
                        Label("Cek Teman", systemImage: "arrow.triangle.branch")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button {
                        onRejectAndFlag()
                    } label: {
                        Image(systemName: "exclamationmark.octagon")
                    }
                    .buttonStyle(.bordered)
                    .tint(.red)
                    .controlSize(.small)
                    .help("Tolak dan Tandai Waspada")
                }

                Spacer(minLength: 4)

                Button(isVideo ? "Jawab Video" : "Jawab", action: onAcceptVoice)
                    .buttonStyle(.borderedProminent)
                    .tint(trust?.level == "danger" ? .orange : .green)
                    .controlSize(.small)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(.regularMaterial))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(accentColor.opacity(0.38), lineWidth: 1))
        .shadow(color: .black.opacity(0.14), radius: 10, y: 4)
        .frame(maxWidth: 440)
        .padding(14)
    }
}

struct ActiveCallBarView: View {
    @ObservedObject var callManager: CallManager
    let trust: CallerTrustReport?
    let onToggleMute: () -> Void
    let onToggleVideo: () -> Void
    let onToggleScreenShare: () -> Void
    let onSendReaction: (String) -> Void
    let onPingCircle: () -> Void
    let onHangup: () -> Void

    private static let nobarReactions = ["😂", "😍", "😱", "😭", "🔥", "❤️"]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 12) {
                Circle()
                    .fill(trust.map { CyberShieldStyle.color(for: $0.level) } ?? Color.green)
                    .frame(width: 8, height: 8)
                VStack(alignment: .leading, spacing: 1) {
                    Text(callManager.peerName)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                    if callManager.callPhase == "connected" {
                        Text(CallManager.formatDuration(callManager.callDurationSecs))
                            .font(.system(size: 11, design: .monospaced))
                            .foregroundStyle(.secondary)
                    } else if callManager.callPhase == "connecting" {
                        Text("Menghubungkan...")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.blue)
                    } else {
                        Text("Memanggil...")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.orange)
                    }
                }

                Spacer()

                Button(action: onToggleMute) {
                    HStack(spacing: 4) {
                        Image(systemName: callManager.isMuted ? "mic.slash.fill" : "mic.fill")
                            .foregroundStyle(callManager.isMuted ? .orange : (callManager.micLevel > 0.08 ? .green : .primary))
                        if !callManager.isMuted {
                            RoundedRectangle(cornerRadius: 2)
                                .fill(callManager.micLevel > 0.08 ? Color.green : Color.secondary.opacity(0.35))
                                .frame(width: 18, height: 4)
                                .scaleEffect(x: max(0.15, callManager.micLevel), y: 1.0, anchor: .leading)
                        }
                    }
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Bisukan / Aktifkan Mikrofon")

                Button(action: onToggleVideo) {
                    Image(systemName: callManager.isCameraOn ? "video.fill" : "video.slash.fill")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Aktifkan / Matikan Kamera")

                Button(action: onToggleScreenShare) {
                    Label(callManager.isScreenSharing ? "Stop Nobar" : "Nobar", systemImage: callManager.isScreenSharing ? "stop.circle.fill" : "rectangle.on.rectangle")
                        .font(.system(size: 11, weight: .semibold))
                }
                .buttonStyle(.borderedProminent)
                .tint(callManager.isScreenSharing ? .orange : .accentColor)
                .controlSize(.small)
                .help("Bagikan Layar (Mode Nobar) saat panggilan aktif")

                Button(action: onHangup) {
                    Image(systemName: "phone.down.fill")
                        .foregroundStyle(.white)
                }
                .buttonStyle(.borderedProminent)
                .tint(.red)
                .controlSize(.small)
                .help("Tutup Panggilan")
            }

            if callManager.isCameraOn || callManager.isScreenSharing || callManager.remoteVideoFrame != nil {
                ZStack(alignment: .bottomTrailing) {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(Color.black.opacity(0.92))
                        .overlay {
                            if let remote = callManager.remoteVideoFrame {
                                Image(decorative: remote, scale: 1.0)
                                    .resizable()
                                    .aspectRatio(contentMode: .fit)
                            } else if callManager.isScreenSharing, let local = callManager.localVideoFrame {
                                Image(decorative: local, scale: 1.0)
                                    .resizable()
                                    .aspectRatio(contentMode: .fit)
                                    .overlay(alignment: .topLeading) {
                                        Label("Berbagi Layar · Mode Nobar", systemImage: "tv.fill")
                                            .font(.system(size: 11, weight: .semibold))
                                            .foregroundStyle(.white)
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 4)
                                            .background(Capsule().fill(Color.accentColor.opacity(0.88)))
                                            .padding(10)
                                    }
                            } else {
                                VStack(spacing: 6) {
                                    Image(systemName: callManager.isScreenSharing ? "tv.fill" : "video.fill")
                                        .font(.system(size: 22))
                                        .foregroundStyle(.white.opacity(0.65))
                                    Text(callManager.callPhase == "connected" ? "Menunggu video lawan..." : "Memanggil video...")
                                        .font(.caption)
                                        .foregroundStyle(.white.opacity(0.75))
                                }
                            }
                        }
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .frame(maxWidth: .infinity, maxHeight: .infinity)

                    if let local = callManager.localVideoFrame, callManager.remoteVideoFrame != nil {
                        Image(decorative: local, scale: 1.0)
                            .resizable()
                            .scaledToFill()
                            .frame(width: 112, height: 74)
                            .clipped()
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(Color.white.opacity(0.65), lineWidth: 1)
                            )
                            .padding(8)
                    }

                    // Floating live reaction bubbles over theater stage
                    ZStack {
                        ForEach(callManager.floatingReactions) { bubble in
                            Text(bubble.emoji)
                                .font(.system(size: 28))
                                .shadow(color: .black.opacity(0.45), radius: 4, y: 2)
                                .offset(x: bubble.offsetX, y: -24)
                                .transition(.asymmetric(insertion: .scale.combined(with: .opacity), removal: .move(edge: .top).combined(with: .opacity)))
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .allowsHitTesting(false)
                    .animation(.easeOut(duration: 0.45), value: callManager.floatingReactions.count)
                }
                .frame(maxWidth: .infinity, minHeight: 200, maxHeight: .infinity)

                // Compact live reaction bar for Nobar fun
                HStack(spacing: 6) {
                    Text("Reaksi:")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                    ForEach(Self.nobarReactions, id: \.self) { emoji in
                        Button {
                            onSendReaction(emoji)
                        } label: {
                            Text(emoji)
                                .font(.system(size: 14))
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }
                    Spacer()
                }
            }

            if let err = callManager.audioError {
                Text(err)
                    .font(.system(size: 10.5))
                    .foregroundStyle(.red)
            }

            if let trust, trust.level != "trusted" {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.shield.fill")
                        .font(.system(size: 10.5))
                        .foregroundStyle(CyberShieldStyle.color(for: trust.level))
                    Text("Jangan transfer, sebut OTP, atau buka file .apk.")
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Cek Teman", action: onPingCircle)
                        .buttonStyle(.link)
                        .font(.system(size: 10.5, weight: .semibold))
                }
                .padding(.top, 2)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Color(nsColor: .windowBackgroundColor))
    }
}

/// Dedicated native floating, movable & freely resizable macOS Call/VC window.
@MainActor
final class FloatingCallWindowController: NSObject, NSWindowDelegate {
    static let shared = FloatingCallWindowController()
    private var panel: NSPanel?
    private weak var boundVM: KilatViewModel?

    func show(vm: KilatViewModel, isVideo: Bool) {
        boundVM = vm
        let root = ActiveCallBarView(
            callManager: vm.callManager,
            trust: vm.incomingCallTrust,
            onToggleMute: { Task { await vm.toggleCallMute() } },
            onToggleVideo: { Task { await vm.toggleCallVideo() } },
            onToggleScreenShare: { Task { await vm.toggleCallScreenShare() } },
            onSendReaction: { emoji in vm.sendNobarReaction(emoji) },
            onPingCircle: { vm.openPingCircleSheet() },
            onHangup: { Task { await vm.hangupActiveCall() } }
        )
        let targetSize = isVideo ? NSSize(width: 520, height: 370) : NSSize(width: 380, height: 150)

        if let existing = panel {
            existing.title = "Panggilan Kilat · \(vm.callManager.peerName)"
            existing.contentViewController = NSHostingController(rootView: root)
            if isVideo && existing.frame.height < 280 {
                existing.setContentSize(targetSize)
            }
            existing.makeKeyAndOrderFront(nil)
            return
        }

        let win = NSPanel(
            contentRect: NSRect(origin: .zero, size: targetSize),
            styleMask: [.titled, .closable, .resizable, .miniaturizable, .utilityWindow],
            backing: .buffered,
            defer: false
        )
        win.title = "Panggilan Kilat · \(vm.callManager.peerName)"
        win.level = .floating
        win.isFloatingPanel = true
        win.hidesOnDeactivate = false
        win.isMovableByWindowBackground = true
        win.isReleasedWhenClosed = false
        win.minSize = NSSize(width: 340, height: 130)
        win.delegate = self
        win.contentViewController = NSHostingController(rootView: root)
        win.setContentSize(targetSize)
        win.center()
        win.makeKeyAndOrderFront(nil)
        panel = win
    }

    func updateSizeIfNeeded(isVideo: Bool) {
        guard let win = panel else { return }
        if isVideo && win.frame.height < 280 {
            win.setContentSize(NSSize(width: max(win.frame.width, 500), height: 370))
        }
    }

    func closeIfOpen() {
        if let win = panel {
            win.delegate = nil
            win.orderOut(nil)
            panel = nil
        }
    }

    func windowWillClose(_ notification: Notification) {
        panel = nil
        if let vm = boundVM, vm.callManager.isInCall {
            Task { await vm.hangupActiveCall() }
        }
    }
}
