import AppKit
import CoreGraphics
import ImageIO
import SwiftUI
import UniformTypeIdentifiers

enum ConvertTargetFormat: String, CaseIterable, Identifiable {
    case pdf = "PDF"
    case jpg = "JPEG"
    case png = "PNG"
    case heic = "HEIC"
    case docx = "DOCX"
    case txt = "TXT"
    case rtf = "RTF"
    case html = "HTML"

    var id: String { rawValue }

    var fileExtension: String {
        switch self {
        case .pdf: return "pdf"
        case .jpg: return "jpg"
        case .png: return "png"
        case .heic: return "heic"
        case .docx: return "docx"
        case .txt: return "txt"
        case .rtf: return "rtf"
        case .html: return "html"
        }
    }

    var mimeType: String {
        switch self {
        case .pdf: return "application/pdf"
        case .jpg: return "image/jpeg"
        case .png: return "image/png"
        case .heic: return "image/heic"
        case .docx: return "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        case .txt: return "text/plain"
        case .rtf: return "application/rtf"
        case .html: return "text/html"
        }
    }
}

/// 100% offline native macOS file converter & image compressor (`ImageIO` + `CGPDFContext` + `textutil`).
/// Zero external binaries, zero cloud uploads, zero extra RAM overhead.
enum OfflineFileConverter {
    private static let imageExts: Set<String> = ["png", "jpg", "jpeg", "webp", "heic", "heif", "gif", "tiff", "bmp"]
    private static let docExts: Set<String> = ["docx", "doc", "rtf", "rtfd", "html", "htm", "txt", "odt"]

    static func supportedTargets(for sourceURL: URL) -> [ConvertTargetFormat] {
        let ext = sourceURL.pathExtension.lowercased()
        if imageExts.contains(ext) {
            return [.jpg, .png, .heic, .pdf]
        }
        if docExts.contains(ext) {
            return [.pdf, .docx, .txt, .rtf, .html]
        }
        return ConvertTargetFormat.allCases
    }

    static func convert(
        sourceURL: URL,
        to target: ConvertTargetFormat,
        jpegQuality: Double = 0.78,
        maxDimension: Int = 1600
    ) async throws -> (data: Data, fileName: String, mimeType: String) {
        let srcExt = sourceURL.pathExtension.lowercased()
        let baseName = sourceURL.deletingPathExtension().lastPathComponent
        let outName = "\(baseName).\(target.fileExtension)"

        if imageExts.contains(srcExt) {
            let data = try await Task.detached(priority: .userInitiated) {
                try convertImage(sourceURL: sourceURL, to: target, quality: jpegQuality, maxDim: maxDimension)
            }.value
            return (data, outName, target.mimeType)
        }
        if docExts.contains(srcExt) {
            let data = try await convertDocument(sourceURL: sourceURL, to: target)
            return (data, outName, target.mimeType)
        }
        throw NSError(
            domain: "KilatConverter",
            code: 1,
            userInfo: [NSLocalizedDescriptionKey: "Format sumber .\(srcExt) belum didukung."]
        )
    }

    private static func convertImage(
        sourceURL: URL,
        to target: ConvertTargetFormat,
        quality: Double,
        maxDim: Int
    ) throws -> Data {
        guard let src = CGImageSourceCreateWithURL(sourceURL as CFURL, nil) else {
            throw NSError(domain: "KilatConverter", code: 2, userInfo: [NSLocalizedDescriptionKey: "Gagal membaca file gambar."])
        }
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxDim
        ]
        guard let cgImg = CGImageSourceCreateThumbnailAtIndex(src, 0, opts as CFDictionary)
                ?? CGImageSourceCreateImageAtIndex(src, 0, nil) else {
            throw NSError(domain: "KilatConverter", code: 3, userInfo: [NSLocalizedDescriptionKey: "Gagal mendekode gambar."])
        }

        if target == .pdf {
            let mutable = NSMutableData()
            var mediaBox = CGRect(x: 0, y: 0, width: cgImg.width, height: cgImg.height)
            guard let consumer = CGDataConsumer(data: mutable as CFMutableData),
                  let ctx = CGContext(consumer: consumer, mediaBox: &mediaBox, nil) else {
                throw NSError(domain: "KilatConverter", code: 4, userInfo: [NSLocalizedDescriptionKey: "Gagal membuat PDF."])
            }
            ctx.beginPDFPage(nil)
            ctx.draw(cgImg, in: mediaBox)
            ctx.endPDFPage()
            ctx.closePDF()
            return mutable as Data
        }

        let uti: CFString
        switch target {
        case .jpg: uti = UTType.jpeg.identifier as CFString
        case .heic: uti = UTType.heic.identifier as CFString
        default: uti = UTType.png.identifier as CFString
        }

        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out as CFMutableData, uti, 1, nil) else {
            throw NSError(domain: "KilatConverter", code: 5, userInfo: [NSLocalizedDescriptionKey: "Format tujuan tidak didukung perangkat ini."])
        }
        var destOpts: [CFString: Any] = [:]
        if target == .jpg || target == .heic {
            destOpts[kCGImageDestinationLossyCompressionQuality] = max(0.25, min(1.0, quality))
        }
        CGImageDestinationAddImage(dest, cgImg, destOpts as CFDictionary)
        guard CGImageDestinationFinalize(dest) else {
            throw NSError(domain: "KilatConverter", code: 6, userInfo: [NSLocalizedDescriptionKey: "Gagal menyimpan hasil konversi gambar."])
        }
        return out as Data
    }

    @MainActor
    private static func convertDocument(sourceURL: URL, to target: ConvertTargetFormat) async throws -> Data {
        let tmpDir = FileManager.default.temporaryDirectory
        let token = UUID().uuidString

        if target == .pdf {
            // Convert any doc format -> HTML via macOS built-in `textutil`, then render to PDF via AppKit.
            let htmlURL = tmpDir.appendingPathComponent("kilat-conv-\(token).html")
            defer { try? FileManager.default.removeItem(at: htmlURL) }
            try runTextutil(sourceURL: sourceURL, outURL: htmlURL, format: "html")
            let htmlData = try Data(contentsOf: htmlURL)
            let attr = try NSAttributedString(
                data: htmlData,
                options: [.documentType: NSAttributedString.DocumentType.html, .characterEncoding: String.Encoding.utf8.rawValue],
                documentAttributes: nil
            )
            let pageSize = NSSize(width: 595, height: 842) // A4
            let printInfo = NSPrintInfo()
            printInfo.paperSize = pageSize
            printInfo.topMargin = 36
            printInfo.bottomMargin = 36
            printInfo.leftMargin = 36
            printInfo.rightMargin = 36
            let contentWidth = pageSize.width - printInfo.leftMargin - printInfo.rightMargin

            let textView = NSTextView(frame: NSRect(x: 0, y: 0, width: contentWidth, height: 100))
            textView.textStorage?.setAttributedString(attr)
            textView.sizeToFit()

            let pdfURL = tmpDir.appendingPathComponent("kilat-conv-\(token).pdf")
            defer { try? FileManager.default.removeItem(at: pdfURL) }
            let dict = printInfo.dictionary()
            dict[NSPrintInfo.AttributeKey.jobDisposition] = NSPrintInfo.JobDisposition.save
            dict[NSPrintInfo.AttributeKey.jobSavingURL] = pdfURL
            let op = NSPrintOperation(view: textView, printInfo: printInfo)
            op.showsPrintPanel = false
            op.showsProgressPanel = false
            guard op.run() else {
                throw NSError(domain: "KilatConverter", code: 7, userInfo: [NSLocalizedDescriptionKey: "Gagal merender dokumen ke PDF."])
            }
            return try Data(contentsOf: pdfURL)
        }

        let outURL = tmpDir.appendingPathComponent("kilat-conv-\(token).\(target.fileExtension)")
        defer { try? FileManager.default.removeItem(at: outURL) }
        try runTextutil(sourceURL: sourceURL, outURL: outURL, format: target.fileExtension)
        return try Data(contentsOf: outURL)
    }

    private static func runTextutil(sourceURL: URL, outURL: URL, format: String) throws {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/textutil")
        proc.arguments = ["-convert", format, "-output", outURL.path, sourceURL.path]
        let errPipe = Pipe()
        proc.standardError = errPipe
        try proc.run()
        proc.waitUntilExit()
        if proc.terminationStatus != 0 {
            let errData = errPipe.fileHandleForReading.readDataToEndOfFile()
            let errText = String(data: errData, encoding: .utf8) ?? "textutil gagal"
            throw NSError(domain: "KilatConverter", code: Int(proc.terminationStatus), userInfo: [NSLocalizedDescriptionKey: errText])
        }
    }
}

struct FileConverterSheet: View {
    @ObservedObject var vm: KilatViewModel

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label("Konversi & Kompres File (Offline)", systemImage: "arrow.triangle.2.circlepath.doc.on.clipboard")
                    .font(.system(size: 15, weight: .semibold))
                Spacer()
                Button("Tutup") { vm.isFileConverterPresented = false }
                    .buttonStyle(.borderless)
            }

            Text("Ubah DOCX/TXT/RTF/HTML ke PDF atau kompres & konversi gambar (PNG/JPEG/HEIC/PDF) langsung di MacBook tanpa upload ke internet.")
                .font(.caption)
                .foregroundStyle(.secondary)

            HStack(spacing: 10) {
                Button {
                    vm.pickFileForConversion()
                } label: {
                    Label("Pilih File...", systemImage: "folder")
                }
                .buttonStyle(.bordered)

                if let url = vm.converterSourceURL {
                    Text(url.lastPathComponent)
                        .font(.system(size: 12.5, weight: .medium))
                        .lineLimit(1)
                } else {
                    Text("Belum ada file dipilih")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
            }

            if let url = vm.converterSourceURL {
                let targets = OfflineFileConverter.supportedTargets(for: url)
                Picker("Ubah ke Format", selection: $vm.converterTargetFormat) {
                    ForEach(targets) { fmt in
                        Text(fmt.rawValue).tag(fmt)
                    }
                }
                .pickerStyle(.segmented)

                if vm.converterTargetFormat == .jpg || vm.converterTargetFormat == .heic {
                    HStack(spacing: 10) {
                        Text("Kualitas:")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Slider(value: $vm.converterQuality, in: 0.35...0.95)
                        Text("\(Int(vm.converterQuality * 100))%")
                            .font(.system(size: 11.5, design: .monospaced))
                            .frame(width: 40)
                    }
                }
            }

            if let status = vm.converterStatusMessage {
                Text(status)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack {
                Spacer()
                Button("Konversi & Simpan...") {
                    vm.runFileConversion(sendToChat: false)
                }
                .buttonStyle(.bordered)
                .disabled(vm.converterSourceURL == nil || vm.isConvertingFile)

                Button("Konversi & Kirim ke Chat") {
                    vm.runFileConversion(sendToChat: true)
                }
                .buttonStyle(.borderedProminent)
                .disabled(vm.converterSourceURL == nil || vm.selectedChat == nil || vm.isConvertingFile)
            }
        }
        .padding(18)
        .frame(width: 500)
    }
}
