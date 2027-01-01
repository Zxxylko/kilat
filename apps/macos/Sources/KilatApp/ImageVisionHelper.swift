import AppKit
import Foundation
import Vision

struct VisionScanResult: Sendable {
    let text: String
    let qrPayloads: [String]
}

/// 100% free, offline, on-device OCR & QR scanner powered by Apple's native `Vision` framework.
/// Zero external API calls, zero extra bundle size, zero idle RAM.
enum ImageVisionHelper {
    static func scan(image: NSImage) async -> VisionScanResult {
        guard let tiff = image.tiffRepresentation,
              let bitmap = NSBitmapImageRep(data: tiff),
              let cgImage = bitmap.cgImage else {
            return VisionScanResult(text: "", qrPayloads: [])
        }

        return await Task.detached(priority: .userInitiated) {
            var recognizedLines: [String] = []
            var qrCodes: [String] = []

            let textReq = VNRecognizeTextRequest()
            textReq.recognitionLevel = .accurate
            textReq.usesLanguageCorrection = true
            textReq.recognitionLanguages = ["id-ID", "en-US"]

            let qrReq = VNDetectBarcodesRequest()
            qrReq.symbologies = [.qr]

            let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
            try? handler.perform([textReq, qrReq])

            if let obs = textReq.results {
                for item in obs {
                    if let top = item.topCandidates(1).first {
                        recognizedLines.append(top.string)
                    }
                }
            }

            if let qrObs = qrReq.results {
                for item in qrObs {
                    if let payload = item.payloadStringValue, !payload.isEmpty {
                        qrCodes.append(payload)
                    }
                }
            }

            return VisionScanResult(
                text: recognizedLines.joined(separator: "\n"),
                qrPayloads: qrCodes
            )
        }.value
    }
}
