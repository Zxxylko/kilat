import AppKit
import SwiftUI
import WebKit

/// E2EE Watch-Together ("Mode Nobar") state & YouTube sync controller.
/// Syncs Load / Play / Pause / Seek over WhatsApp's existing `[KILAT:NOBAR|...]` protocol
/// with zero extra servers and 0 MB idle RAM (WKWebView is created only while open).
@MainActor
final class NobarManager: ObservableObject {
    @Published var isOpen: Bool = false
    @Published var chatJid: String = ""
    @Published var peerName: String = ""
    @Published var videoId: String = ""
    @Published var videoTitle: String = "Mode Nobar"
    @Published var urlInput: String = ""
    @Published var isPlaying: Bool = false
    @Published var currentSeconds: Int = 0
    @Published var statusText: String = "Tempel tautan YouTube untuk mulai nonton bareng"
    @Published var alwaysOnTop: Bool = true

    weak var webView: WKWebView?
    private var lastAppliedMsgId: String = ""
    var onSendToken: ((String, String) -> Void)?

    func open(chatJid: String, peerName: String, initialVideoId: String? = nil) {
        self.chatJid = chatJid
        self.peerName = peerName
        self.isOpen = true
        if let vid = initialVideoId, !vid.isEmpty, vid != self.videoId {
            self.videoId = vid
            self.urlInput = "https://youtu.be/\(vid)"
            self.statusText = "Video siap diputar bareng \(peerName)"
            loadVideoInWebView(vid, autoplay: false, startSec: 0)
        }
        FloatingNobarWindowController.shared.show(manager: self)
    }

    func close() {
        isOpen = false
        isPlaying = false
        webView = nil
        FloatingNobarWindowController.shared.closeIfOpen()
    }

    func loadFromInputAndSync() {
        guard let vid = KilatTogetherProtocol.extractYouTubeId(from: urlInput) else {
            statusText = "Tautan YouTube tidak valid. Contoh: https://youtu.be/dQw4w9WgXcQ"
            return
        }
        videoId = vid
        videoTitle = "YouTube · \(vid)"
        currentSeconds = 0
        isPlaying = false
        statusText = "Memuat video & mengirim ke \(peerName)..."
        loadVideoInWebView(vid, autoplay: false, startSec: 0)
        if !chatJid.isEmpty {
            onSendToken?(chatJid, KilatTogetherProtocol.encodeNobarLoad(videoId: vid, title: videoTitle))
        }
    }

    func sendPlay() {
        guard !videoId.isEmpty else { return }
        queryCurrentTime { [weak self] sec in
            guard let self else { return }
            self.currentSeconds = sec
            self.isPlaying = true
            self.statusText = "Memutar bareng di \(Self.fmt(sec))"
            self.evalJS("window.kilatNobarPlay && window.kilatNobarPlay(\(sec));")
            if !self.chatJid.isEmpty {
                self.onSendToken?(self.chatJid, KilatTogetherProtocol.encodeNobarPlay(seconds: sec))
            }
        }
    }

    func sendPause() {
        guard !videoId.isEmpty else { return }
        queryCurrentTime { [weak self] sec in
            guard let self else { return }
            self.currentSeconds = sec
            self.isPlaying = false
            self.statusText = "Dijeda bersama di \(Self.fmt(sec))"
            self.evalJS("window.kilatNobarPause && window.kilatNobarPause(\(sec));")
            if !self.chatJid.isEmpty {
                self.onSendToken?(self.chatJid, KilatTogetherProtocol.encodeNobarPause(seconds: sec))
            }
        }
    }

    func sendSeek(delta: Int) {
        guard !videoId.isEmpty else { return }
        queryCurrentTime { [weak self] sec in
            guard let self else { return }
            let target = max(0, sec + delta)
            self.currentSeconds = target
            self.statusText = "Lompat bersama ke \(Self.fmt(target))"
            self.evalJS("window.kilatNobarSeek && window.kilatNobarSeek(\(target));")
            if !self.chatJid.isEmpty {
                self.onSendToken?(self.chatJid, KilatTogetherProtocol.encodeNobarSeek(seconds: target))
            }
        }
    }

    func applyRemoteMessage(msgId: String, chatJid: String, peerName: String, parts: [String], isFromMe: Bool) {
        guard !isFromMe, msgId != lastAppliedMsgId, parts.count >= 2 else { return }
        lastAppliedMsgId = msgId
        let action = parts[1]
        switch action {
        case "LOAD":
            guard parts.count >= 3 else { return }
            let vid = parts[2]
            guard !vid.isEmpty else { return }
            self.chatJid = chatJid
            self.peerName = peerName
            self.videoId = vid
            self.videoTitle = parts.count > 3 && !parts[3].isEmpty ? parts[3] : "YouTube · \(vid)"
            self.urlInput = "https://youtu.be/\(vid)"
            self.currentSeconds = 0
            self.isPlaying = false
            self.statusText = "\(peerName) memuat video baru"
            if isOpen {
                loadVideoInWebView(vid, autoplay: false, startSec: 0)
            }
        case "PLAY":
            let baseSec = parts.count > 2 ? (Int(parts[2]) ?? 0) : 0
            let sentMs = parts.count > 3 ? (Int64(parts[3]) ?? 0) : 0
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            let lag = sentMs > 0 ? max(0, min(3, Int((nowMs - sentMs) / 1000))) : 0
            let target = max(0, baseSec + lag)
            self.currentSeconds = target
            self.isPlaying = true
            self.statusText = "\(peerName) memutar di \(Self.fmt(target))"
            if isOpen {
                evalJS("window.kilatNobarPlay && window.kilatNobarPlay(\(target));")
            }
        case "PAUSE":
            let sec = parts.count > 2 ? (Int(parts[2]) ?? 0) : 0
            self.currentSeconds = sec
            self.isPlaying = false
            self.statusText = "\(peerName) menjeda di \(Self.fmt(sec))"
            if isOpen {
                evalJS("window.kilatNobarPause && window.kilatNobarPause(\(sec));")
            }
        case "SEEK":
            let sec = parts.count > 2 ? (Int(parts[2]) ?? 0) : 0
            self.currentSeconds = sec
            self.statusText = "\(peerName) melompat ke \(Self.fmt(sec))"
            if isOpen {
                evalJS("window.kilatNobarSeek && window.kilatNobarSeek(\(sec));")
            }
        default:
            break
        }
    }

    func loadVideoInWebView(_ vid: String, autoplay: Bool, startSec: Int) {
        guard let wv = webView else { return }
        let safeVid = vid.filter { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "_" || $0 == "-") }
        let html = """
        <!doctype html><html><head><meta charset="utf-8"><style>
        html,body{margin:0;padding:0;width:100%;height:100%;background:#000;overflow:hidden}
        #player{width:100%;height:100%}
        </style></head><body>
        <div id="player"></div>
        <script src="https://www.youtube.com/iframe_api"></script>
        <script>
        var player=null, pendingAction=null;
        function onYouTubeIframeAPIReady(){
          player = new YT.Player('player', {
            videoId: '\(safeVid)',
            width: '100%', height: '100%',
            playerVars: { autoplay: \(autoplay ? 1 : 0), start: \(startSec), rel: 0, modestbranding: 1, playsinline: 1 },
            events: {
              onReady: function(){ if(pendingAction){ pendingAction(); pendingAction=null; } }
            }
          });
        }
        window.kilatNobarPlay = function(sec){
          var fn = function(){ if(!player) return; if(Math.abs((player.getCurrentTime()||0) - sec) > 1.5) player.seekTo(sec, true); player.playVideo(); };
          if(player && player.playVideo) fn(); else pendingAction = fn;
        };
        window.kilatNobarPause = function(sec){
          var fn = function(){ if(!player) return; player.pauseVideo(); if(Math.abs((player.getCurrentTime()||0) - sec) > 1.5) player.seekTo(sec, true); };
          if(player && player.pauseVideo) fn(); else pendingAction = fn;
        };
        window.kilatNobarSeek = function(sec){
          var fn = function(){ if(!player) return; player.seekTo(sec, true); };
          if(player && player.seekTo) fn(); else pendingAction = fn;
        };
        window.kilatNobarTime = function(){ return (player && player.getCurrentTime) ? Math.floor(player.getCurrentTime()) : 0; };
        </script></body></html>
        """
        wv.loadHTMLString(html, baseURL: URL(string: "https://www.youtube-nocookie.com"))
    }

    private func evalJS(_ script: String) {
        webView?.evaluateJavaScript(script, completionHandler: nil)
    }

    private func queryCurrentTime(_ completion: @escaping @MainActor (Int) -> Void) {
        guard let wv = webView else {
            completion(currentSeconds)
            return
        }
        wv.evaluateJavaScript("window.kilatNobarTime ? window.kilatNobarTime() : 0") { [weak self] val, _ in
            let sec = (val as? NSNumber)?.intValue ?? self?.currentSeconds ?? 0
            Task { @MainActor in completion(sec) }
        }
    }

    static func fmt(_ sec: Int) -> String {
        let m = max(0, sec) / 60
        let s = max(0, sec) % 60
        return String(format: "%02d:%02d", m, s)
    }
}

private struct NobarWebViewRepresentable: NSViewRepresentable {
    @ObservedObject var manager: NobarManager

    func makeNSView(context: Context) -> WKWebView {
        let cfg = WKWebViewConfiguration()
        cfg.mediaTypesRequiringUserActionForPlayback = []
        let wv = WKWebView(frame: .zero, configuration: cfg)
        wv.setValue(false, forKey: "drawsBackground")
        manager.webView = wv
        if !manager.videoId.isEmpty {
            manager.loadVideoInWebView(manager.videoId, autoplay: false, startSec: manager.currentSeconds)
        }
        return wv
    }

    func updateNSView(_ nsView: WKWebView, context: Context) {
        if manager.webView !== nsView {
            manager.webView = nsView
        }
    }
}

struct NobarWindowView: View {
    @ObservedObject var manager: NobarManager

    var body: some View {
        VStack(spacing: 0) {
            // Top URL & Sync Bar
            HStack(spacing: 8) {
                Image(systemName: "tv.fill")
                    .foregroundStyle(Color.accentColor)
                TextField("Tempel tautan YouTube (youtu.be / youtube.com)...", text: $manager.urlInput)
                    .textFieldStyle(.roundedBorder)
                    .font(.system(size: 12))
                    .onSubmit { manager.loadFromInputAndSync() }

                Button("Muat Bareng") {
                    manager.loadFromInputAndSync()
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(Color(nsColor: .controlBackgroundColor))

            Divider()

            // Video Player Area
            ZStack {
                Color.black
                if manager.videoId.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "play.tv")
                            .font(.system(size: 36))
                            .foregroundStyle(.white.opacity(0.55))
                        Text("Mode Nobar · \(manager.peerName)")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(.white)
                        Text("Tempel tautan YouTube di atas lalu tekan Muat Bareng.\nPlay, Pause & Seek otomatis tersinkron ke perangkat lawan (macOS & Windows).")
                            .font(.system(size: 11.5))
                            .foregroundStyle(.white.opacity(0.7))
                            .multilineTextAlignment(.center)
                            .padding(.horizontal, 28)
                    }
                } else {
                    NobarWebViewRepresentable(manager: manager)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            Divider()

            // Bottom Sync Control Bar
            HStack(spacing: 8) {
                Button {
                    manager.sendSeek(delta: -10)
                } label: {
                    Label("-10d", systemImage: "gobackward.10")
                        .font(.system(size: 11.5))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(manager.videoId.isEmpty)

                Button {
                    if manager.isPlaying { manager.sendPause() } else { manager.sendPlay() }
                } label: {
                    Label(manager.isPlaying ? "Jeda Bareng" : "Putar Bareng", systemImage: manager.isPlaying ? "pause.fill" : "play.fill")
                        .font(.system(size: 11.5, weight: .semibold))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(manager.videoId.isEmpty)

                Button {
                    manager.sendSeek(delta: 10)
                } label: {
                    Label("+10d", systemImage: "goforward.10")
                        .font(.system(size: 11.5))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(manager.videoId.isEmpty)

                Button {
                    manager.sendPlay()
                } label: {
                    Label("Sync", systemImage: "arrow.triangle.2.circlepath")
                        .font(.system(size: 11.5))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(manager.videoId.isEmpty)
                .help("Sinkronkan detik video sekarang ke lawan")

                Spacer()

                Text(manager.statusText)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)

                Toggle("Pin", isOn: Binding(
                    get: { manager.alwaysOnTop },
                    set: { val in
                        manager.alwaysOnTop = val
                        FloatingNobarWindowController.shared.setAlwaysOnTop(val)
                    }
                ))
                .toggleStyle(.checkbox)
                .font(.system(size: 11))
                .help("Selalu tampil di atas jendela lain")
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(Color(nsColor: .controlBackgroundColor))
        }
    }
}

/// Dedicated floating, movable & resizable macOS Nobar window.
/// Deallocates WKWebView immediately when closed (0 MB idle RAM).
@MainActor
final class FloatingNobarWindowController: NSObject, NSWindowDelegate {
    static let shared = FloatingNobarWindowController()
    private var panel: NSPanel?
    private weak var boundManager: NobarManager?

    func show(manager: NobarManager) {
        boundManager = manager
        let root = NobarWindowView(manager: manager)
        if let existing = panel {
            existing.title = "Mode Nobar · \(manager.peerName)"
            existing.level = manager.alwaysOnTop ? .floating : .normal
            existing.makeKeyAndOrderFront(nil)
            return
        }
        let win = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 700, height: 470),
            styleMask: [.titled, .closable, .resizable, .miniaturizable],
            backing: .buffered,
            defer: false
        )
        win.title = "Mode Nobar · \(manager.peerName)"
        win.level = manager.alwaysOnTop ? .floating : .normal
        win.isFloatingPanel = true
        win.hidesOnDeactivate = false
        win.isReleasedWhenClosed = false
        win.minSize = NSSize(width: 480, height: 340)
        win.delegate = self
        win.contentViewController = NSHostingController(rootView: root)
        win.center()
        win.makeKeyAndOrderFront(nil)
        panel = win
    }

    func setAlwaysOnTop(_ pinned: Bool) {
        panel?.level = pinned ? .floating : .normal
    }

    func closeIfOpen() {
        if let win = panel {
            win.delegate = nil
            win.contentViewController = nil
            win.orderOut(nil)
            panel = nil
        }
    }

    func windowWillClose(_ notification: Notification) {
        panel?.contentViewController = nil
        panel = nil
        boundManager?.isOpen = false
        boundManager?.isPlaying = false
        boundManager?.webView = nil
    }
}
