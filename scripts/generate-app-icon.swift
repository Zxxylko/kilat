#!/usr/bin/env swift
import AppKit
import CoreGraphics
import Foundation

// Generates a crisp Apple HIG native macOS rounded-squircle AppIcon.iconset (16px..1024px)
// using pure macOS CoreGraphics — 100% free, zero external dependencies.

let outDir = CommandLine.arguments.count > 1
    ? CommandLine.arguments[1]
    : "apps/macos/Resources/AppIcon.iconset"

let fm = FileManager.default
try? fm.removeItem(atPath: outDir)
try fm.createDirectory(atPath: outDir, withIntermediateDirectories: true)

let specs: [(String, Int)] = [
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
]

func renderIcon(pixelSize: Int) -> Data? {
    let s = CGFloat(pixelSize)
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: pixelSize,
        pixelsHigh: pixelSize,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    ) else { return nil }

    NSGraphicsContext.saveGraphicsState()
    guard let ctx = NSGraphicsContext(bitmapImageRep: rep) else { return nil }
    NSGraphicsContext.current = ctx
    let cg = ctx.cgContext

    // macOS HIG icon canvas inset (~9.5% margin) + continuous rounded rect
    let inset = s * 0.095
    let rect = CGRect(x: inset, y: inset, width: s - inset * 2, height: s - inset * 2)
    let radius = rect.width * 0.225
    let bgPath = NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius)

    cg.saveGState()
    bgPath.addClip()
    let colors = [
        NSColor(calibratedRed: 0.09, green: 0.72, blue: 0.49, alpha: 1.0).cgColor,
        NSColor(calibratedRed: 0.04, green: 0.44, blue: 0.35, alpha: 1.0).cgColor
    ] as CFArray
    let space = CGColorSpaceCreateDeviceRGB()
    if let grad = CGGradient(colorsSpace: space, colors: colors, locations: [0.0, 1.0]) {
        cg.drawLinearGradient(
            grad,
            start: CGPoint(x: rect.minX, y: rect.maxY),
            end: CGPoint(x: rect.maxX, y: rect.minY),
            options: []
        )
    }

    // Subtle top specular highlight
    let highlight = NSBezierPath(ovalIn: CGRect(x: rect.minX - rect.width * 0.1, y: rect.midY, width: rect.width * 1.2, height: rect.height * 0.8))
    NSColor.white.withAlphaComponent(0.12).setFill()
    highlight.fill()
    cg.restoreGState()

    // Crisp white lightning bolt ("Kilat") centered inside the icon
    let cx = s * 0.5
    let cy = s * 0.5
    let u = rect.width * 0.01

    let bolt = NSBezierPath()
    bolt.move(to: CGPoint(x: cx + 6 * u, y: cy + 31 * u))
    bolt.line(to: CGPoint(x: cx - 20 * u, y: cy - 3 * u))
    bolt.line(to: CGPoint(x: cx - 2 * u, y: cy - 3 * u))
    bolt.line(to: CGPoint(x: cx - 7 * u, y: cy - 31 * u))
    bolt.line(to: CGPoint(x: cx + 20 * u, y: cy + 3 * u))
    bolt.line(to: CGPoint(x: cx + 2 * u, y: cy + 3 * u))
    bolt.close()

    cg.saveGState()
    cg.setShadow(offset: CGSize(width: 0, height: -s * 0.015), blur: s * 0.04, color: NSColor.black.withAlphaComponent(0.24).cgColor)
    NSColor.white.setFill()
    bolt.fill()
    cg.restoreGState()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])
}

for (name, px) in specs {
    if let data = renderIcon(pixelSize: px) {
        let dest = URL(fileURLWithPath: outDir).appendingPathComponent(name)
        try data.write(to: dest)
    }
}
print("Generated iconset at \(outDir)")
