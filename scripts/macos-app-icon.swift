import AppKit
import SwiftUI

let files = FileManager.default
let iconset = files.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".iconset")
defer { try? files.removeItem(at: iconset) }

func iconutil(_ arguments: [String]) throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
    process.arguments = arguments
    try process.run()
    process.waitUntilExit()
    if process.terminationStatus != 0 { exit(1) }
}

let bundleIcon = "src-tauri/icons/icon.icns"
let checking = CommandLine.arguments.dropFirst().first == "--check"
guard CommandLine.arguments.count == 1 || (checking && CommandLine.arguments.count <= 3) else {
    print("Usage: swift scripts/macos-app-icon.swift [--check [path/to/icon.icns]]")
    exit(1)
}
let source = NSImage(contentsOfFile: "src-tauri/icons/source/vpaste-app-icon-1024.png")!
if checking {
    try iconutil(["-c", "iconset", CommandLine.arguments.dropFirst(2).first ?? bundleIcon, "-o", iconset.path])
} else {
    try files.createDirectory(at: iconset, withIntermediateDirectories: false)
}

for points in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let size = points * scale
        let suffix = scale == 2 ? "@2x" : ""
        let file = iconset.appendingPathComponent("icon_\(points)x\(points)\(suffix).png")
        // Match the 824 px macOS tile on a 1024 px canvas, snapping both edges equally.
        let inset = Int((Double(size) * 100 / 1024).rounded())
        if checking {
            let image = NSBitmapImageRep(data: try Data(contentsOf: file))!
            let widths = [16: 12, 32: 26, 64: 52, 128: 102, 256: 206, 512: 412, 1024: 824]
            let margin = (size - widths[size]!) / 2
            let bounds = margin..<(size - margin)
            guard image.pixelsWide == size, image.pixelsHigh == size,
                  (0..<size).allSatisfy({ i in
                      let horizontal = image.colorAt(x: i, y: size / 2)!.alphaComponent > 0.5
                      let vertical = image.colorAt(x: size / 2, y: i)!.alphaComponent > 0.5
                      return horizontal == bounds.contains(i) && vertical == bounds.contains(i)
                  }),
                  image.colorAt(x: inset, y: inset)!.alphaComponent < 0.5 else {
                print("Unexpected icon bounds or corners in \(file.lastPathComponent), expected \(bounds)")
                exit(1)
            }
        } else {
            let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            let rect = CGRect(x: inset, y: inset, width: size - 2 * inset, height: size - 2 * inset)
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
            let context = NSGraphicsContext.current!.cgContext
            let shape = RoundedRectangle(cornerRadius: rect.width * 0.224, style: .continuous)
            context.addPath(shape.path(in: rect).cgPath)
            context.clip()
            context.interpolationQuality = .high
            source.draw(in: rect)
            NSGraphicsContext.current = nil
            try bitmap.representation(using: .png, properties: [:])!.write(to: file)
        }
    }
}

if !checking {
    try iconutil(["-c", "icns", iconset.path, "-o", bundleIcon])
}
