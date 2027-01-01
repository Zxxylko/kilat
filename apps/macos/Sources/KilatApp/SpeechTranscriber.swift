import Foundation
import Speech

/// 100% free, offline, on-device Voice Note transcription using Apple's native `Speech` framework.
/// Never sends audio bytes to any external server or paid API.
@MainActor
final class SpeechTranscriber {
    static let shared = SpeechTranscriber()

    private init() {}

    func transcribe(audioData: Data, fileExtension: String = "ogg") async throws -> String {
        let authStatus = await withCheckedContinuation { continuation in
            SFSpeechRecognizer.requestAuthorization { status in
                continuation.resume(returning: status)
            }
        }
        guard authStatus == .authorized else {
            throw NSError(
                domain: "app.kilat.speech",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Izin Pengenalan Suara (Speech Recognition) belum diberikan di System Settings."]
            )
        }

        // Write to a private 0600 temp file and always delete it immediately after transcription.
        let tempURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("kilat-vn-\(UUID().uuidString).\(fileExtension)")
        try audioData.write(to: tempURL, options: .atomic)
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: tempURL.path)
        defer { try? FileManager.default.removeItem(at: tempURL) }

        let recognizer = SFSpeechRecognizer(locale: Locale(identifier: "id-ID"))
            ?? SFSpeechRecognizer(locale: Locale.current)
        guard let recognizer, recognizer.isAvailable else {
            throw NSError(
                domain: "app.kilat.speech",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Engine Speech macOS sedang tidak tersedia."]
            )
        }

        let request = SFSpeechURLRecognitionRequest(url: tempURL)
        request.requiresOnDeviceRecognition = recognizer.supportsOnDeviceRecognition
        request.shouldReportPartialResults = false

        return try await withCheckedThrowingContinuation { continuation in
            var resumed = false
            let _ = recognizer.recognitionTask(with: request) { result, error in
                guard !resumed else { return }
                if let error {
                    resumed = true
                    continuation.resume(throwing: error)
                } else if let result, result.isFinal {
                    resumed = true
                    continuation.resume(returning: result.bestTranscription.formattedString)
                }
            }
        }
    }
}
