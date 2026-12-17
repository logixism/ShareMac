import AppKit
import ScreenCaptureKit

/// A display frozen at the moment the capture was triggered. The image never contains the mouse pointer;
/// the pointer is captured separately so annotation can move or remove it.
struct FrozenDisplay {
    let screen: NSScreen
    let display: SCDisplay
    let image: CGImage
    /// The pointer as it looked at capture time (same for every display).
    let cursor: CursorSnapshot?
    /// The pointer's hot spot in this display's top-left-origin points, if the pointer was on this display.
    let cursorLocation: CGPoint?
    /// Screen frame in global Cocoa coordinates (origin bottom-left of the primary display).
    var frame: CGRect { screen.frame }
    var pixelScale: CGFloat { CGFloat(image.width) / screen.frame.width }

    /// The frozen image, with the pointer drawn in when `includingCursor` and it was on this display.
    /// For captures that skip the annotation overlay (where the pointer is an editable annotation instead).
    func image(includingCursor: Bool) -> CGImage {
        guard includingCursor, let cursor, let cursorLocation,
              let ctx = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return image }
        let size = CGSize(width: image.width, height: image.height)
        ctx.draw(image, in: CGRect(origin: .zero, size: size))
        // Switch to top-left-origin points, like the annotation canvas.
        ctx.translateBy(x: 0, y: size.height)
        ctx.scaleBy(x: pixelScale, y: -pixelScale)
        ctx.interpolationQuality = .high
        ctx.drawFlipped(cursor.image, in: cursor.frame(at: cursorLocation))
        return ctx.makeImage() ?? image
    }
}

/// An on-screen window that the region selector can snap to.
struct WindowInfo {
    let id: CGWindowID
    /// Window frame in global Cocoa coordinates.
    let frame: CGRect
    let ownerName: String
    let ownerPID: pid_t
    let title: String
    /// Window level; 0 for ordinary app windows.
    let layer: Int
}

enum CaptureError: LocalizedError {
    case permissionDenied
    case noDisplay
    case windowNotFound
    case noActiveWindow

    var errorDescription: String? {
        switch self {
        case .permissionDenied: "ShareMac needs Screen Recording permission. Enable it in System Settings › Privacy & Security › Screen & System Audio Recording, then try again."
        case .noDisplay: "No display is available for capture."
        case .windowNotFound: "That window is no longer available."
        case .noActiveWindow: "There is no window to capture."
        }
    }
}

extension NSScreen {
    var displayID: CGDirectDisplayID? {
        (deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value
    }

    static var withMouse: NSScreen? {
        let p = NSEvent.mouseLocation
        return screens.first { NSMouseInRect(p, $0.frame, false) } ?? main
    }

    /// The outline of the part of the display that shows pixels (rounded corners, camera housing), in this
    /// screen's top-left-origin points. Nil when that is the whole rectangle, or when AppKit doesn't say.
    var visibleOutline: CGPath? {
        // AppKit knows the panel's shape but has no public API for it; without this the screen counts as a rectangle.
        let key = "bezelPath"
        guard responds(to: Selector(key)), let path = (value(forKey: key) as? NSBezierPath)?.cgPath, !path.isRect(nil)
        else { return nil }
        // Whether the path is in screen or global coordinates, its bounding box is the screen.
        let box = path.boundingBoxOfPath
        guard abs(box.width - frame.width) < 1, abs(box.height - frame.height) < 1 else { return nil }
        var toLocal = CGAffineTransform(a: 1, b: 0, c: 0, d: -1, tx: -box.minX, ty: box.maxY)
        return path.copy(using: &toLocal)
    }
}

/// Converts between CoreGraphics global coordinates (top-left origin) and Cocoa (bottom-left origin).
enum ScreenGeometry {
    static var primaryHeight: CGFloat { NSScreen.screens.first?.frame.height ?? 0 }

    static func cocoaRect(fromCG r: CGRect) -> CGRect {
        CGRect(x: r.minX, y: primaryHeight - r.maxY, width: r.width, height: r.height)
    }

    /// Converts a Cocoa global rect to the top-left-origin local space of `screen`.
    static func local(_ r: CGRect, in screen: NSScreen) -> CGRect {
        CGRect(x: r.minX - screen.frame.minX, y: screen.frame.maxY - r.maxY, width: r.width, height: r.height)
    }

    /// Converts a top-left-origin rect local to `screen` into a Cocoa global rect.
    static func global(_ r: CGRect, in screen: NSScreen) -> CGRect {
        CGRect(x: screen.frame.minX + r.minX, y: screen.frame.maxY - r.maxY, width: r.width, height: r.height)
    }
}

enum ScreenCapture {
    static var hasPermission: Bool { CGPreflightScreenCaptureAccess() }

    @MainActor
    static func ensurePermission() -> Bool {
        if CGPreflightScreenCaptureAccess() { return true }
        // Shows the system prompt (first time) or does nothing; either way we explain what to do.
        _ = CGRequestScreenCaptureAccess()
        return CGPreflightScreenCaptureAccess()
    }

    /// Captures every display as it looks right now, without the pointer, plus the pointer itself.
    @MainActor
    static func freezeDisplays(only screen: NSScreen? = nil) async throws -> [FrozenDisplay] {
        let mouse = NSEvent.mouseLocation
        let pointerScale = NSScreen.screens.map(\.backingScaleFactor).max() ?? 2
        let cursor = NSCursor.currentSystem.flatMap { CursorSnapshot($0, scale: pointerScale) }
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        let screens = screen.map { [$0] } ?? NSScreen.screens
        var result: [FrozenDisplay] = []
        for screen in screens {
            guard let id = screen.displayID, let display = content.displays.first(where: { $0.displayID == id }) else { continue }
            let filter = SCContentFilter(display: display, excludingWindows: [])
            let config = SCStreamConfiguration()
            let scale = CGFloat(filter.pointPixelScale)
            config.width = Int(filter.contentRect.width * scale)
            config.height = Int(filter.contentRect.height * scale)
            config.showsCursor = false
            config.captureResolution = .best
            config.colorSpaceName = CGColorSpace.sRGB
            let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
            let location = NSMouseInRect(mouse, screen.frame, false)
                ? CGPoint(x: mouse.x - screen.frame.minX, y: screen.frame.maxY - mouse.y) : nil
            result.append(FrozenDisplay(screen: screen, display: display, image: image, cursor: cursor, cursorLocation: location))
        }
        if result.isEmpty { throw CaptureError.noDisplay }
        return result
    }

    /// Visible windows, front to back, excluding ShareMac's own.
    static func visibleWindows() -> [WindowInfo] {
        guard let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] else { return [] }
        let pid = ProcessInfo.processInfo.processIdentifier
        let screens = NSScreen.screens.map(\.frame)
        return list.compactMap { info in
            guard let id = info[kCGWindowNumber as String] as? CGWindowID,
                  let layer = info[kCGWindowLayer as String] as? Int, layer >= 0, layer < 1000,
                  let owner = info[kCGWindowOwnerPID as String] as? pid_t, owner != pid,
                  let boundsDict = info[kCGWindowBounds as String] as? NSDictionary,
                  let bounds = CGRect(dictionaryRepresentation: boundsDict),
                  bounds.width > 40, bounds.height > 20
            else { return nil }
            if let alpha = info[kCGWindowAlpha as String] as? Double, alpha < 0.05 { return nil }
            let frame = ScreenGeometry.cocoaRect(fromCG: bounds)
            // Above the ordinary windows, whatever covers a whole display is an overlay to see through (the Dock
            // draws in one). Left in, it would sit in front of every window and be the only thing to pick.
            if layer > 0, screens.contains(where: { frame.contains($0) }) { return nil }
            return WindowInfo(id: id, frame: frame,
                              ownerName: info[kCGWindowOwnerName as String] as? String ?? "", ownerPID: owner,
                              title: info[kCGWindowName as String] as? String ?? "", layer: layer)
        }
    }

    /// Captures a single window by itself, including parts hidden behind other windows.
    @MainActor
    static func captureWindow(_ id: CGWindowID) async throws -> (CGImage, CGFloat) {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let window = content.windows.first(where: { $0.windowID == id }) else { throw CaptureError.windowNotFound }
        let filter = SCContentFilter(desktopIndependentWindow: window)
        let config = SCStreamConfiguration()
        let scale = CGFloat(filter.pointPixelScale)
        config.ignoreShadowsSingleWindow = !Preferences.shared.windowShadow
        config.shouldBeOpaque = false
        config.width = Int(filter.contentRect.width * scale)
        config.height = Int(filter.contentRect.height * scale)
        config.showsCursor = false
        config.captureResolution = .best
        config.colorSpaceName = CGColorSpace.sRGB
        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
        return (image, scale)
    }
}

extension CGImage {
    func cropped(toPoints rect: CGRect, scale: CGFloat) -> CGImage? {
        let px = CGRect(x: rect.minX * scale, y: rect.minY * scale, width: rect.width * scale, height: rect.height * scale)
            .integral.intersection(CGRect(x: 0, y: 0, width: width, height: height))
        guard !px.isEmpty else { return nil }
        return cropping(to: px)
    }
}

extension CGContext {
    /// Draws an image upright in a context whose y axis points down.
    func drawFlipped(_ image: CGImage, in rect: CGRect) {
        saveGState()
        translateBy(x: rect.minX, y: rect.maxY)
        scaleBy(x: 1, y: -1)
        draw(image, in: CGRect(origin: .zero, size: rect.size))
        restoreGState()
    }
}
