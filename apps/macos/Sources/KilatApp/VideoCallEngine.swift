import AVFoundation
import CoreImage
import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

/// Lightweight native macOS H.264 Annex-B video capture/encode (`AVCaptureSession` + `VideoToolbox`)
/// and hardware decode for 1-on-1 WhatsApp Video Calls. Zero extra dependencies or RAM bloat.
final class VideoCallEngine: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    private let captureQueue = DispatchQueue(label: "app.kilat.video.capture", qos: .userInitiated)
    private let encodeQueue = DispatchQueue(label: "app.kilat.video.encode", qos: .userInitiated)
    private let decodeQueue = DispatchQueue(label: "app.kilat.video.decode", qos: .userInitiated)
    private let ciContext = CIContext(options: [.useSoftwareRenderer: false])

    private var captureSession: AVCaptureSession?
    private var compressionSession: VTCompressionSession?
    private var encodedWidth: Int32 = 0
    private var encodedHeight: Int32 = 0
    private var decompressionSession: VTDecompressionSession?
    private var formatDesc: CMVideoFormatDescription?
    private var cachedSps: Data?
    private var cachedPps: Data?

    private weak var backendRef: KilatBackendActor?
    private var pollTask: Task<Void, Never>?
    private var onLocalFrame: (@Sendable (CGImage) -> Void)?
    private var onRemoteFrame: (@Sendable (CGImage) -> Void)?
    private var isRunning = false
    private var captureScreen = false
    private var frameCounter: Int64 = 0

    func start(
        backend: KilatBackendActor,
        captureScreen: Bool = false,
        onLocalFrame: @escaping @Sendable (CGImage) -> Void,
        onRemoteFrame: @escaping @Sendable (CGImage) -> Void
    ) {
        stop()
        self.backendRef = backend
        self.captureScreen = captureScreen
        self.onLocalFrame = onLocalFrame
        self.onRemoteFrame = onRemoteFrame
        self.isRunning = true

        captureQueue.async { [weak self] in
            self?.setupCaptureAndEncoder()
        }

        pollTask = Task.detached(priority: .userInitiated) { [weak self] in
            while !Task.isCancelled {
                guard let self, self.isRunning else { break }
                let annexB = backend.popCallVideoH264(timeoutMs: 80)
                if !annexB.isEmpty {
                    self.decodeQueue.async { [weak self] in
                        self?.decodeAnnexB(annexB)
                    }
                } else {
                    try? await Task.sleep(for: .milliseconds(25))
                }
            }
        }
    }

    func stop() {
        isRunning = false
        pollTask?.cancel()
        pollTask = nil
        captureQueue.async { [weak self] in
            guard let self else { return }
            self.captureSession?.stopRunning()
            self.captureSession = nil
        }
        encodeQueue.async { [weak self] in
            guard let self else { return }
            if let vt = self.compressionSession {
                VTCompressionSessionInvalidate(vt)
                self.compressionSession = nil
            }
            self.encodedWidth = 0
            self.encodedHeight = 0
        }
        decodeQueue.async { [weak self] in
            guard let self else { return }
            if let dt = self.decompressionSession {
                VTDecompressionSessionInvalidate(dt)
                self.decompressionSession = nil
            }
            self.formatDesc = nil
            self.cachedSps = nil
            self.cachedPps = nil
        }
    }

    func switchCaptureSource(screen: Bool) {
        captureQueue.async { [weak self] in
            guard let self, self.isRunning, self.captureScreen != screen else { return }
            self.captureScreen = screen
            self.captureSession?.stopRunning()
            self.captureSession = nil
            self.setupCaptureAndEncoder()
        }
    }

    private func setupCaptureAndEncoder() {
        guard isRunning else { return }
        let session = AVCaptureSession()

        if captureScreen {
            guard let screenInput = AVCaptureScreenInput(displayID: CGMainDisplayID()) else { return }
            screenInput.minFrameDuration = CMTime(value: 1, timescale: 12)
            screenInput.capturesCursor = true
            screenInput.capturesMouseClicks = false
            guard session.canAddInput(screenInput) else { return }
            session.addInput(screenInput)
        } else {
            guard let device = AVCaptureDevice.default(for: .video),
                  let input = try? AVCaptureDeviceInput(device: device) else {
                return
            }
            // Prefer native 16:9 widescreen preset on MacBook cameras so pixels are never stretched.
            if session.canSetSessionPreset(.hd1280x720) {
                session.sessionPreset = .hd1280x720
            } else if session.canSetSessionPreset(.vga640x480) {
                session.sessionPreset = .vga640x480
            }
            guard session.canAddInput(input) else { return }
            session.addInput(input)
        }

        let output = AVCaptureVideoDataOutput()
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        ]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: encodeQueue)
        guard session.canAddOutput(output) else { return }
        session.addOutput(output)

        if !captureScreen, let conn = output.connection(with: .video), conn.isVideoMirroringSupported {
            conn.automaticallyAdjustsVideoMirroring = false
            conn.isVideoMirrored = true
        }

        self.captureSession = session
        session.startRunning()
    }

    private func ensureCompressionSession(for pixelBuffer: CVPixelBuffer) -> VTCompressionSession? {
        let srcW = CVPixelBufferGetWidth(pixelBuffer)
        let srcH = CVPixelBufferGetHeight(pixelBuffer)
        guard srcW > 0, srcH > 0 else { return compressionSession }

        // Exact 16-pixel-aligned dimensions matching source aspect ratio:
        // Screen Share -> 640x368 (crisp readable text, 12fps, 40x23 macroblocks)
        // 16:9 MacBook FaceTime HD -> 512x288 (exact 16:9, 32x18 macroblocks)
        // 4:3 legacy webcam -> 640x480 (exact 4:3, 40x30 macroblocks)
        let isWidescreen = Double(srcW) / Double(srcH) > 1.5
        let targetW: Int32 = captureScreen ? 640 : (isWidescreen ? 512 : 640)
        let targetH: Int32 = captureScreen ? (isWidescreen ? 368 : 480) : (isWidescreen ? 288 : 480)

        if let existing = compressionSession, encodedWidth == targetW, encodedHeight == targetH {
            return existing
        }
        if let old = compressionSession {
            VTCompressionSessionInvalidate(old)
            compressionSession = nil
        }

        var vtOut: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil,
            width: targetW,
            height: targetH,
            codecType: kCMVideoCodecType_H264,
            encoderSpecification: nil,
            imageBufferAttributes: nil,
            compressedDataAllocator: nil,
            outputCallback: nil,
            refcon: nil,
            compressionSessionOut: &vtOut
        )
        if status == noErr, let vt = vtOut {
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_ProfileLevel, value: kVTProfileLevel_H264_Baseline_AutoLevel)
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: 30 as CFNumber)
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: 15 as CFNumber)
            VTSessionSetProperty(vt, key: kVTCompressionPropertyKey_AverageBitRate, value: 450_000 as CFNumber)
            VTCompressionSessionPrepareToEncodeFrames(vt)
            self.compressionSession = vt
            self.encodedWidth = targetW
            self.encodedHeight = targetH
            return vt
        }
        return nil
    }

    func captureOutput(
        _ output: AVCaptureOutput,
        didOutput sampleBuffer: CMSampleBuffer,
        from connection: AVCaptureConnection
    ) {
        guard isRunning, let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        frameCounter += 1
        // Throttle webcam from 30fps -> 15fps; screen share is already capped at 12fps.
        if !captureScreen && frameCounter % 2 == 0 { return }

        if let preview = makeCGImage(from: pixelBuffer) {
            onLocalFrame?(preview)
        }

        guard let vt = ensureCompressionSession(for: pixelBuffer), let backend = backendRef else { return }
        let pts = CMTime(value: frameCounter, timescale: 30)
        VTCompressionSessionEncodeFrame(
            vt,
            imageBuffer: pixelBuffer,
            presentationTimeStamp: pts,
            duration: .invalid,
            frameProperties: nil,
            infoFlagsOut: nil
        ) { [weak self] status, _, encodedSample in
            guard status == noErr, let encodedSample, let self else { return }
            let annexB = Self.extractAnnexB(from: encodedSample)
            if !annexB.isEmpty {
                backend.pushCallVideoH264(annexB)
            }
            _ = self
        }
    }

    private func makeCGImage(from pixelBuffer: CVPixelBuffer) -> CGImage? {
        let ci = CIImage(cvPixelBuffer: pixelBuffer)
        let maxPreviewW: CGFloat = 320
        let scale = ci.extent.width > maxPreviewW ? (maxPreviewW / ci.extent.width) : 1.0
        let scaled = scale < 1.0 ? ci.transformed(by: CGAffineTransform(scaleX: scale, y: scale)) : ci
        return ciContext.createCGImage(scaled, from: scaled.extent)
    }

    private static func extractAnnexB(from sampleBuffer: CMSampleBuffer) -> Data {
        var out = Data()
        let startCode: [UInt8] = [0, 0, 0, 1]

        // Include SPS + PPS before keyframes so peer decoders can start cleanly.
        if let desc = CMSampleBufferGetFormatDescription(sampleBuffer) {
            var isKeyframe = false
            if let attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, createIfNecessary: false) as? [[CFString: Any]],
               let first = attachments.first {
                let notSync = (first[kCMSampleAttachmentKey_NotSync] as? Bool) ?? false
                isKeyframe = !notSync
            }
            if isKeyframe {
                for idx in 0..<2 {
                    var ptr: UnsafePointer<UInt8>?
                    var size = 0
                    var count = 0
                    let st = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                        desc,
                        parameterSetIndex: idx,
                        parameterSetPointerOut: &ptr,
                        parameterSetSizeOut: &size,
                        parameterSetCountOut: &count,
                        nalUnitHeaderLengthOut: nil
                    )
                    if st == noErr, let ptr, size > 0 {
                        out.append(contentsOf: startCode)
                        out.append(ptr, count: size)
                    }
                }
            }
        }

        guard let block = CMSampleBufferGetDataBuffer(sampleBuffer) else { return out }
        var totalLen = 0
        var dataPtr: UnsafeMutablePointer<Int8>?
        guard CMBlockBufferGetDataPointer(
            block,
            atOffset: 0,
            lengthAtOffsetOut: nil,
            totalLengthOut: &totalLen,
            dataPointerOut: &dataPtr
        ) == noErr, let dataPtr else {
            return out
        }

        // Convert AVCC 4-byte length-prefixed NALUs into Annex-B start codes.
        var offset = 0
        let avccHeaderLen = 4
        while offset + avccHeaderLen <= totalLen {
            var bigLen: UInt32 = 0
            memcpy(&bigLen, dataPtr.advanced(by: offset), 4)
            let nalLen = Int(CFSwapInt32BigToHost(bigLen))
            offset += avccHeaderLen
            if nalLen <= 0 || offset + nalLen > totalLen { break }
            out.append(contentsOf: startCode)
            dataPtr.advanced(by: offset).withMemoryRebound(to: UInt8.self, capacity: nalLen) {
                out.append($0, count: nalLen)
            }
            offset += nalLen
        }
        return out
    }

    // MARK: - Hardware H.264 Decode (Annex-B -> CGImage)

    private func decodeAnnexB(_ data: Data) {
        let nalus = Self.splitAnnexBNalus(data)
        for nalu in nalus where !nalu.isEmpty {
            let nalType = nalu[0] & 0x1F
            if nalType == 7 {
                cachedSps = nalu
                rebuildDecompressorIfReady()
            } else if nalType == 8 {
                cachedPps = nalu
                rebuildDecompressorIfReady()
            } else if (nalType == 1 || nalType == 5), let dt = decompressionSession, let desc = formatDesc {
                decodeSlice(nalu, decoder: dt, formatDesc: desc)
            }
        }
    }

    private func rebuildDecompressorIfReady() {
        guard let sps = cachedSps, let pps = cachedPps else { return }
        var newDesc: CMFormatDescription?
        let status = sps.withUnsafeBytes { spsBuf in
            pps.withUnsafeBytes { ppsBuf in
                guard let spsPtr = spsBuf.bindMemory(to: UInt8.self).baseAddress,
                      let ppsPtr = ppsBuf.bindMemory(to: UInt8.self).baseAddress else {
                    return OSStatus(-1)
                }
                let ptrs: [UnsafePointer<UInt8>] = [spsPtr, ppsPtr]
                let sizes: [Int] = [sps.count, pps.count]
                return ptrs.withUnsafeBufferPointer { ptrBuf in
                    sizes.withUnsafeBufferPointer { sizeBuf in
                        CMVideoFormatDescriptionCreateFromH264ParameterSets(
                            allocator: nil,
                            parameterSetCount: 2,
                            parameterSetPointers: ptrBuf.baseAddress!,
                            parameterSetSizes: sizeBuf.baseAddress!,
                            nalUnitHeaderLength: 4,
                            formatDescriptionOut: &newDesc
                        )
                    }
                }
            }
        }
        guard status == noErr, let newDesc else { return }
        formatDesc = newDesc
        if let old = decompressionSession {
            VTDecompressionSessionInvalidate(old)
            decompressionSession = nil
        }
        let attrs: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA
        ]
        var newSession: VTDecompressionSession?
        if VTDecompressionSessionCreate(
            allocator: nil,
            formatDescription: newDesc,
            decoderSpecification: nil,
            imageBufferAttributes: attrs as CFDictionary,
            outputCallback: nil,
            decompressionSessionOut: &newSession
        ) == noErr {
            decompressionSession = newSession
        }
    }

    private func decodeSlice(_ nalu: Data, decoder: VTDecompressionSession, formatDesc: CMFormatDescription) {
        var avcc = Data(capacity: nalu.count + 4)
        var bigLen = CFSwapInt32HostToBig(UInt32(nalu.count))
        withUnsafeBytes(of: &bigLen) { avcc.append(contentsOf: $0) }
        avcc.append(nalu)

        var block: CMBlockBuffer?
        let status = CMBlockBufferCreateWithMemoryBlock(
            allocator: nil,
            memoryBlock: nil,
            blockLength: avcc.count,
            blockAllocator: nil,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: avcc.count,
            flags: 0,
            blockBufferOut: &block
        )
        guard status == noErr, let block else { return }
        _ = avcc.withUnsafeBytes { raw in
            CMBlockBufferReplaceDataBytes(with: raw.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: avcc.count)
        }

        var sampleBuffer: CMSampleBuffer?
        var sampleSize = avcc.count
        guard CMSampleBufferCreateReady(
            allocator: nil,
            dataBuffer: block,
            formatDescription: formatDesc,
            sampleCount: 1,
            sampleTimingEntryCount: 0,
            sampleTimingArray: nil,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuffer
        ) == noErr, let sampleBuffer else {
            return
        }

        VTDecompressionSessionDecodeFrame(
            decoder,
            sampleBuffer: sampleBuffer,
            flags: [._EnableAsynchronousDecompression],
            infoFlagsOut: nil
        ) { [weak self] st, _, imageBuffer, _, _ in
            guard st == noErr, let imageBuffer, let self else { return }
            if let cg = self.makeCGImage(from: imageBuffer) {
                self.onRemoteFrame?(cg)
            }
        }
    }

    private static func splitAnnexBNalus(_ data: Data) -> [Data] {
        var result: [Data] = []
        let bytes = [UInt8](data)
        let n = bytes.count
        var i = 0
        var start: Int?

        while i < n {
            var scLen = 0
            if i + 3 < n && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 0 && bytes[i + 3] == 1 {
                scLen = 4
            } else if i + 2 < n && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 1 {
                scLen = 3
            }
            if scLen > 0 {
                if let s = start, s < i {
                    result.append(Data(bytes[s..<i]))
                }
                i += scLen
                start = i
            } else {
                i += 1
            }
        }
        if let s = start, s < n {
            result.append(Data(bytes[s..<n]))
        }
        return result
    }
}
