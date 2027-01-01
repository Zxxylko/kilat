import AppKit
import AVFoundation
import SwiftUI

/// Strictly consensual, user-initiated macOS webcam snapshot sheet ("Kilat Live Snap").
/// Camera ONLY opens while this sheet is visible and stops immediately on close.
@MainActor
final class LiveSnapController: NSObject, ObservableObject, AVCapturePhotoCaptureDelegate {
    @Published var capturedImage: NSImage?
    @Published var capturedJpegData: Data?
    @Published var errorText: String?
    @Published var isReady: Bool = false

    let session = AVCaptureSession()
    private let photoOutput = AVCapturePhotoOutput()
    private let queue = DispatchQueue(label: "app.kilat.livesnap")

    func start() async {
        let granted = await AVCaptureDevice.requestAccess(for: .video)
        guard granted else {
            errorText = "Izin kamera ditolak di System Settings."
            return
        }
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device) else {
            errorText = "Kamera tidak ditemukan di perangkat ini."
            return
        }
        let s = session
        let out = photoOutput
        queue.async { [weak self] in
            s.beginConfiguration()
            s.sessionPreset = .photo
            if s.canAddInput(input) { s.addInput(input) }
            if s.canAddOutput(out) { s.addOutput(out) }
            s.commitConfiguration()
            s.startRunning()
            Task { @MainActor in self?.isReady = true }
        }
    }

    func stop() {
        let s = session
        queue.async {
            if s.isRunning { s.stopRunning() }
        }
        isReady = false
    }

    func capture() {
        let settings = AVCapturePhotoSettings(format: [AVVideoCodecKey: AVVideoCodecType.jpeg])
        photoOutput.capturePhoto(with: settings, delegate: self)
    }

    func reset() {
        capturedImage = nil
        capturedJpegData = nil
    }

    nonisolated func photoOutput(
        _ output: AVCapturePhotoOutput,
        didFinishProcessingPhoto photo: AVCapturePhoto,
        error: Error?
    ) {
        if let error {
            let msg = error.localizedDescription
            Task { @MainActor [weak self] in self?.errorText = msg }
            return
        }
        guard let data = photo.fileDataRepresentation(),
              let img = NSImage(data: data) else { return }
        Task { @MainActor [weak self] in
            self?.capturedJpegData = data
            self?.capturedImage = img
        }
    }
}

private struct CameraPreviewNSView: NSViewRepresentable {
    let session: AVCaptureSession

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        view.wantsLayer = true
        let preview = AVCaptureVideoPreviewLayer(session: session)
        preview.videoGravity = .resizeAspectFill
        preview.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
        view.layer = preview
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {}
}

struct LiveSnapSheet: View {
    @ObservedObject var vm: KilatViewModel
    @StateObject private var cam = LiveSnapController()

    var body: some View {
        VStack(spacing: 12) {
            HStack {
                Label("Kilat Live Snap", systemImage: "camera.fill")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") {
                    cam.stop()
                    vm.isLiveSnapSheetPresented = false
                }
                .buttonStyle(.borderless)
            }

            if let err = cam.errorText {
                Text(err)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .frame(width: 420, height: 260)
            } else if let img = cam.capturedImage {
                Image(nsImage: img)
                    .resizable()
                    .scaledToFit()
                    .frame(width: 420, height: 280)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            } else {
                CameraPreviewNSView(session: cam.session)
                    .frame(width: 420, height: 280)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.12), lineWidth: 1))
            }

            HStack(spacing: 10) {
                if cam.capturedImage != nil {
                    Button("Ulangi") { cam.reset() }
                        .buttonStyle(.bordered)
                    Button("Kirim Foto") {
                        if let data = cam.capturedJpegData {
                            cam.stop()
                            Task { await vm.sendLiveSnapPhoto(jpegData: data) }
                        }
                    }
                    .buttonStyle(.borderedProminent)
                } else {
                    Button("Jepret") { cam.capture() }
                        .buttonStyle(.borderedProminent)
                        .disabled(!cam.isReady)
                }
            }
        }
        .padding(18)
        .frame(width: 460)
        .task { await cam.start() }
        .onDisappear { cam.stop() }
    }
}
