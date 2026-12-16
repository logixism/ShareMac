// Renders Resources/AppIcon.icon (the Icon Composer source) into Resources/AppIcon.icns.
// Needs Apple's ictool, which ships with Icon Composer. Run it after editing the icon:
//   swift scripts/make-icon.swift
import AppKit

let root = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent().deletingLastPathComponent()
let source = root.appendingPathComponent("Resources/AppIcon.icon")
let output = root.appendingPathComponent("Resources/AppIcon.icns")

let ictool = ["/Applications/Icon Composer.app/Contents/Executables/ictool", "/usr/bin/ictool"]
    .first { FileManager.default.isExecutableFile(atPath: $0) }
guard let ictool else {
    FileHandle.standardError.write(Data("error: ictool not found; install Icon Composer\n".utf8))
    exit(1)
}

let work = FileManager.default.temporaryDirectory.appendingPathComponent("ShareMac-icon-\(UUID().uuidString)")
let iconset = work.appendingPathComponent("AppIcon.iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: work) }

func run(_ tool: String, _ args: [String]) throws {
    let p = Process()
    p.executableURL = URL(fileURLWithPath: tool)
    p.arguments = args
    p.standardOutput = FileHandle.nullDevice  // ictool prints an empty JSON object per export
    try p.run()
    p.waitUntilExit()
    guard p.terminationStatus == 0 else {
        throw NSError(domain: tool, code: Int(p.terminationStatus))
    }
}

// ictool renders the shape edge to edge; the macOS icon grid puts the 824 pt body
// in the middle of the 1024 pt canvas, so the render is inset to match other icons.
func render(_ px: Int) throws -> Data {
    let body = Int((Double(px) * 824 / 1024).rounded())
    let raw = work.appendingPathComponent("raw-\(px).png")
    try run(ictool, [source.path, "--export-image", "--output-file", raw.path, "--platform", "macOS",
                     "--rendition", "Default", "--width", "\(body)", "--height", "\(body)", "--scale", "1"])
    let art = NSBitmapImageRep(data: try Data(contentsOf: raw))!
    let canvas = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                                  samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                  colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: canvas)
    let inset = CGFloat(px - body) / 2
    art.draw(in: NSRect(x: inset, y: inset, width: CGFloat(body), height: CGFloat(body)))
    NSGraphicsContext.restoreGraphicsState()
    return canvas.representation(using: .png, properties: [:])!
}

for base in [16, 32, 128, 256, 512] {
    try render(base).write(to: iconset.appendingPathComponent("icon_\(base)x\(base).png"))
    try render(base * 2).write(to: iconset.appendingPathComponent("icon_\(base)x\(base)@2x.png"))
}
try run("/usr/bin/iconutil", ["-c", "icns", iconset.path, "-o", output.path])
print("Wrote \(output.path)")
