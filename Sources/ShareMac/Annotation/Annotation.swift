import AppKit
import CoreImage

enum AnnotationTool: String, CaseIterable, Identifiable {
    case select, rectangle, ellipse, line, arrow, pen, highlighter, text, counter, spotlight, pixelate, blur, smartEraser, cursor

    var id: String { rawValue }

    var title: String {
        switch self {
        case .select: "Select & Move"
        case .rectangle: "Rectangle"
        case .ellipse: "Ellipse"
        case .line: "Line"
        case .arrow: "Arrow"
        case .pen: "Pen"
        case .highlighter: "Highlighter"
        case .text: "Text"
        case .counter: "Step Counter"
        case .spotlight: "Spotlight"
        case .pixelate: "Pixelate"
        case .blur: "Blur"
        case .smartEraser: "Smart Eraser"
        case .cursor: "Mouse Pointer"
        }
    }

    var symbol: String {
        switch self {
        case .select: "cursorarrow"
        case .rectangle: "rectangle"
        case .ellipse: "circle"
        case .line: "line.diagonal"
        case .arrow: "arrow.up.right"
        case .pen: "pencil.tip"
        case .highlighter: "highlighter"
        case .text: "textformat"
        case .counter: "1.circle"
        case .spotlight: "flashlight.on.fill"
        case .pixelate: "square.grid.3x3.fill"
        case .blur: "drop.halffull"
        case .smartEraser: "eraser"
        case .cursor: "cursorarrow.rays"
        }
    }

    /// Single-key shortcut while annotating.
    var key: Character {
        switch self {
        case .select: "v"
        case .rectangle: "r"
        case .ellipse: "e"
        case .line: "l"
        case .arrow: "a"
        case .pen: "p"
        case .highlighter: "h"
        case .text: "t"
        case .counter: "n"
        case .spotlight: "s"
        case .pixelate: "x"
        case .blur: "b"
        case .smartEraser: "d"
        case .cursor: "m"
        }
    }

    var isEffect: Bool { self == .pixelate || self == .blur }
    /// Paints over the screenshot itself, so it renders beneath every other annotation.
    var editsImage: Bool { isEffect || self == .smartEraser }
    var isFreehand: Bool { self == .pen || self == .highlighter }
    /// Rectangles/ellipses fill solid, arrows get a solid head, text gets a background.
    var usesFill: Bool { self == .rectangle || self == .ellipse || self == .arrow || self == .text }
    /// Takes its color from the screenshot instead of the palette.
    var samplesColor: Bool { self == .smartEraser }
    /// Drawn in the palette color (the eraser samples the screenshot, the pointer is an image).
    var usesPalette: Bool { self != .smartEraser && self != .cursor }
}

/// Styling of text annotations, remembered between captures.
struct TextStyle: Codable, Equatable {
    enum Typeface: String, Codable, CaseIterable, Identifiable {
        case standard, rounded, serif, mono

        var id: String { rawValue }

        var title: String {
            switch self {
            case .standard: "Standard"
            case .rounded: "Rounded"
            case .serif: "Serif"
            case .mono: "Monospaced"
            }
        }

        var design: NSFontDescriptor.SystemDesign {
            switch self {
            case .standard: .default
            case .rounded: .rounded
            case .serif: .serif
            case .mono: .monospaced
            }
        }
    }

    var typeface = Typeface.standard
    var outline = false
    var shadow = true
}

/// The mouse pointer's look, captured as an image so it can be placed, moved or removed while annotating.
struct CursorSnapshot {
    let image: CGImage
    /// Size and hot spot in points; the hot spot is measured from the top-left corner.
    let size: CGSize
    let hotSpot: CGPoint

    /// Renders `cursor` at `scale` pixels per point.
    init?(_ cursor: NSCursor, scale: CGFloat) {
        let size = cursor.image.size
        let width = Int((size.width * scale).rounded(.up)), height = Int((size.height * scale).rounded(.up))
        guard width > 0, height > 0,
              let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        ctx.scaleBy(x: scale, y: scale)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
        cursor.image.draw(in: CGRect(origin: .zero, size: size))
        NSGraphicsContext.restoreGraphicsState()
        guard let image = ctx.makeImage() else { return nil }
        self.image = image
        self.size = size
        hotSpot = cursor.hotSpot
    }

    /// Where the image goes when the pointer's hot spot is at `p`.
    func frame(at p: CGPoint) -> CGRect {
        CGRect(x: p.x - hotSpot.x, y: p.y - hotSpot.y, width: size.width, height: size.height)
    }
}

/// One shape drawn on a capture. Coordinates are in canvas points with a top-left origin.
struct Annotation: Identifiable {
    let id = UUID()
    var tool: AnnotationTool
    var start: CGPoint
    var end: CGPoint
    var points: [CGPoint] = []
    var color: NSColor
    var size: CGFloat
    var filled = false
    var text = ""
    var textStyle = TextStyle()
    var number = 0
    /// Pre-rendered pixelate/blur result for `rect`.
    var effectImage: CGImage?
    /// The pointer image of a `.cursor` annotation, whose hot spot sits at `start`.
    var cursor: CursorSnapshot?

    var rect: CGRect {
        CGRect(x: min(start.x, end.x), y: min(start.y, end.y), width: abs(end.x - start.x), height: abs(end.y - start.y))
    }

    var strokeWidth: CGFloat { size }
    var fontSize: CGFloat { 12 + size * 2.5 }
    var counterRadius: CGFloat { 10 + size * 1.6 }

    var textAttributes: [NSAttributedString.Key: Any] {
        let base = NSFont.systemFont(ofSize: fontSize, weight: .semibold)
        let font = base.fontDescriptor.withDesign(textStyle.typeface.design).flatMap { NSFont(descriptor: $0, size: fontSize) } ?? base
        return [.font: font, .foregroundColor: filled ? color.contrastingTextColor : color]
    }

    /// Width of the outline outside the glyphs.
    var textOutlineWidth: CGFloat { textStyle.outline ? max(1.5, fontSize * 0.09) : 0 }

    var textSize: CGSize {
        let s = (text.isEmpty ? " " : text as NSString).size(withAttributes: textAttributes)
        return CGSize(width: ceil(s.width), height: ceil(s.height))
    }

    static let textPadding: CGFloat = 6

    var bounds: CGRect {
        switch tool {
        case .pen, .highlighter:
            guard let first = points.first else { return .zero }
            var r = CGRect(origin: first, size: .zero)
            for p in points { r = r.union(CGRect(origin: p, size: .zero)) }
            return r.insetBy(dx: -strokeWidth, dy: -strokeWidth)
        case .text:
            let pad = filled ? Self.textPadding : textOutlineWidth
            return CGRect(origin: start, size: textSize).insetBy(dx: -pad, dy: -pad)
        case .counter:
            return CGRect(x: start.x - counterRadius, y: start.y - counterRadius, width: counterRadius * 2, height: counterRadius * 2)
        case .line, .arrow:
            return rect.insetBy(dx: -strokeWidth * 3, dy: -strokeWidth * 3)
        case .cursor:
            return cursor?.frame(at: start) ?? .zero
        default:
            return rect
        }
    }

    func hitTest(_ p: CGPoint) -> Bool {
        let tolerance = max(6, strokeWidth)
        switch tool {
        case .line, .arrow:
            return p.distance(toSegment: start, end) <= tolerance
        case .pen, .highlighter:
            let t = tool == .highlighter ? max(tolerance, strokeWidth * 2) : tolerance
            return zip(points, points.dropFirst()).contains { p.distance(toSegment: $0, $1) <= t }
                || (points.count == 1 && p.distance(to: points[0]) <= t)
        case .rectangle, .ellipse:
            if filled { return rect.insetBy(dx: -tolerance, dy: -tolerance).contains(p) }
            let outer = rect.insetBy(dx: -tolerance, dy: -tolerance)
            let inner = rect.insetBy(dx: tolerance, dy: tolerance)
            return outer.contains(p) && (inner.isEmpty || !inner.contains(p))
        default:
            return bounds.contains(p)
        }
    }

    mutating func offset(by d: CGVector) {
        start = CGPoint(x: start.x + d.dx, y: start.y + d.dy)
        end = CGPoint(x: end.x + d.dx, y: end.y + d.dy)
        points = points.map { CGPoint(x: $0.x + d.dx, y: $0.y + d.dy) }
    }

    /// Whether the annotation is big enough to keep after the mouse is released.
    var isMeaningful: Bool {
        switch tool {
        case .pen, .highlighter: return points.count > 1
        case .text: return !text.isEmpty
        case .counter, .cursor: return true
        case .line, .arrow: return start.distance(to: end) > 3
        default: return rect.width > 3 && rect.height > 3
        }
    }
}

enum AnnotatorAction {
    case done, copy, saveAs, pin, ocr, cancel
}

// MARK: - Rendering

enum AnnotationRenderer {
    /// Draws annotations into a context whose y axis points down (the current NSGraphicsContext must match `ctx`).
    /// `area` bounds spotlight dimming.
    static func draw(_ items: [Annotation], in ctx: CGContext, area: CGRect) {
        for a in items where a.tool.editsImage {
            if a.tool.isEffect { drawEffect(a, in: ctx) } else { draw(a, in: ctx) }
        }
        let spots = items.filter { $0.tool == .spotlight }
        if !spots.isEmpty {
            let path = CGMutablePath()
            path.addRect(area)
            for s in spots { path.addRoundedRect(in: s.rect, cornerWidth: min(8, s.rect.width / 2), cornerHeight: min(8, s.rect.height / 2)) }
            ctx.saveGState()
            ctx.addPath(path)
            ctx.setFillColor(NSColor.black.withAlphaComponent(0.55).cgColor)
            ctx.fillPath(using: .evenOdd)
            ctx.restoreGState()
        }
        for a in items where !a.tool.editsImage && a.tool != .spotlight && a.tool != .cursor { draw(a, in: ctx) }
        // The pointer sits on top of everything, as it did on screen.
        for a in items where a.tool == .cursor { draw(a, in: ctx) }
    }

    private static func drawEffect(_ a: Annotation, in ctx: CGContext) {
        if let img = a.effectImage {
            ctx.drawFlipped(img, in: a.rect)
        } else {
            ctx.saveGState()
            ctx.setFillColor(NSColor.gray.withAlphaComponent(0.35).cgColor)
            ctx.fill(a.rect)
            ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.8).cgColor)
            ctx.setLineDash(phase: 0, lengths: [4, 4])
            ctx.stroke(a.rect, width: 1)
            ctx.restoreGState()
        }
    }

    private static func applyShadow(_ ctx: CGContext) {
        ctx.setShadow(offset: CGSize(width: 0, height: 1), blur: 3, color: NSColor.black.withAlphaComponent(0.35).cgColor)
    }

    static func draw(_ a: Annotation, in ctx: CGContext) {
        ctx.saveGState()
        defer { ctx.restoreGState() }
        let color = a.color.cgColor
        ctx.setStrokeColor(color)
        ctx.setFillColor(color)
        ctx.setLineWidth(a.strokeWidth)
        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)

        switch a.tool {
        case .rectangle:
            applyShadow(ctx)
            let r = a.rect
            let path = CGPath(roundedRect: r, cornerWidth: min(3, r.width / 2), cornerHeight: min(3, r.height / 2), transform: nil)
            ctx.addPath(path)
            if a.filled { ctx.fillPath() } else { ctx.strokePath() }
        case .ellipse:
            applyShadow(ctx)
            ctx.addEllipse(in: a.rect)
            if a.filled { ctx.fillPath() } else { ctx.strokePath() }
        case .line:
            applyShadow(ctx)
            ctx.move(to: a.start)
            ctx.addLine(to: a.end)
            ctx.strokePath()
        case .arrow:
            applyShadow(ctx)
            drawArrow(from: a.start, to: a.end, width: a.strokeWidth, filled: a.filled, in: ctx)
        case .pen:
            applyShadow(ctx)
            ctx.addPath(smoothPath(a.points))
            ctx.strokePath()
        case .highlighter:
            ctx.setBlendMode(.multiply)
            ctx.setStrokeColor(a.color.withAlphaComponent(0.45).cgColor)
            ctx.setLineWidth(max(12, a.strokeWidth * 4))
            ctx.setLineCap(.square)
            ctx.addPath(smoothPath(a.points))
            ctx.strokePath()
        case .text:
            drawText(a, in: ctx)
        case .counter:
            applyShadow(ctx)
            let r = a.counterRadius
            ctx.fillEllipse(in: CGRect(x: a.start.x - r, y: a.start.y - r, width: r * 2, height: r * 2))
            ctx.setShadow(offset: .zero, blur: 0)
            ctx.setStrokeColor(NSColor.white.cgColor)
            ctx.setLineWidth(max(1.5, r * 0.1))
            ctx.strokeEllipse(in: CGRect(x: a.start.x - r, y: a.start.y - r, width: r * 2, height: r * 2).insetBy(dx: r * 0.05, dy: r * 0.05))
            let attrs: [NSAttributedString.Key: Any] = [
                .font: NSFont.monospacedDigitSystemFont(ofSize: r * 1.05, weight: .bold),
                .foregroundColor: a.color.contrastingTextColor,
            ]
            let s = "\(a.number)" as NSString
            let size = s.size(withAttributes: attrs)
            s.draw(at: CGPoint(x: a.start.x - size.width / 2, y: a.start.y - size.height / 2), withAttributes: attrs)
        case .smartEraser:
            // Hard edges: antialiasing would blend the erased content back in along the border.
            ctx.setShouldAntialias(false)
            ctx.fill(a.rect)
        case .cursor:
            guard let c = a.cursor else { break }
            ctx.interpolationQuality = .high
            ctx.drawFlipped(c.image, in: c.frame(at: a.start))
        case .select, .spotlight, .pixelate, .blur:
            break
        }
    }

    private static func drawText(_ a: Annotation, in ctx: CGContext) {
        let size = a.textSize
        if a.filled {
            let bg = CGRect(origin: a.start, size: size).insetBy(dx: -Annotation.textPadding, dy: -Annotation.textPadding)
            ctx.saveGState()
            if a.textStyle.shadow { applyShadow(ctx) }
            ctx.addPath(CGPath(roundedRect: bg, cornerWidth: 6, cornerHeight: 6, transform: nil))
            ctx.fillPath()
            ctx.restoreGState()
        } else if a.textStyle.shadow {
            applyShadow(ctx)
        }
        let attrs = a.textAttributes
        guard a.textStyle.outline else {
            (a.text as NSString).draw(at: a.start, withAttributes: attrs)
            return
        }
        // A stroke-only pass under the fill: the fill covers the stroke's inner half, leaving an outline outside the
        // glyphs. One transparency layer so the shadow is cast by the outlined text as a whole.
        let foreground = attrs[.foregroundColor] as? NSColor ?? a.color
        var stroke = attrs
        stroke[.strokeColor] = foreground.outlineColor
        stroke[.strokeWidth] = a.textOutlineWidth * 2 / a.fontSize * 100  // percent of the font size
        ctx.beginTransparencyLayer(auxiliaryInfo: nil)
        (a.text as NSString).draw(at: a.start, withAttributes: stroke)
        (a.text as NSString).draw(at: a.start, withAttributes: attrs)
        ctx.endTransparencyLayer()
    }

    static func drawArrow(from s: CGPoint, to e: CGPoint, width: CGFloat, filled: Bool, in ctx: CGContext) {
        let angle = atan2(e.y - s.y, e.x - s.x)
        let length = s.distance(to: e)
        let headLength = min(max(14, width * 4.5), length * 0.9)
        let spread: CGFloat = .pi / 7
        let left = CGPoint(x: e.x - cos(angle - spread) * headLength, y: e.y - sin(angle - spread) * headLength)
        let right = CGPoint(x: e.x - cos(angle + spread) * headLength, y: e.y - sin(angle + spread) * headLength)
        guard filled else {
            // Open head: the shaft runs to the tip and the barbs are stroked, all in one path (one shadow).
            ctx.move(to: s)
            ctx.addLine(to: e)
            ctx.move(to: left)
            ctx.addLine(to: e)
            ctx.addLine(to: right)
            ctx.strokePath()
            return
        }
        let base = CGPoint(x: e.x - cos(angle) * headLength * 0.85, y: e.y - sin(angle) * headLength * 0.85)
        // Shaft and head (fill + stroke) are separate draws; composite them as one layer so the
        // shadow is cast once by the whole arrow instead of each part shadowing onto the others.
        ctx.beginTransparencyLayer(auxiliaryInfo: nil)
        defer { ctx.endTransparencyLayer() }
        ctx.move(to: s)
        ctx.addLine(to: base)
        ctx.strokePath()
        ctx.move(to: e)
        ctx.addLine(to: left)
        ctx.addLine(to: right)
        ctx.closePath()
        ctx.setLineWidth(max(1, width * 0.5))
        ctx.drawPath(using: .fillStroke)
    }

    static func smoothPath(_ pts: [CGPoint]) -> CGPath {
        let path = CGMutablePath()
        guard let first = pts.first else { return path }
        path.move(to: first)
        if pts.count < 3 {
            pts.dropFirst().forEach { path.addLine(to: $0) }
            if pts.count == 1 { path.addLine(to: first) }
            return path
        }
        for i in 1..<pts.count - 1 {
            let mid = CGPoint(x: (pts[i].x + pts[i + 1].x) / 2, y: (pts[i].y + pts[i + 1].y) / 2)
            path.addQuadCurve(to: mid, control: pts[i])
        }
        path.addLine(to: pts[pts.count - 1])
        return path
    }
}

/// Renders pixelate / blur regions from the untouched source image.
enum EffectRenderer {
    private static let context = CIContext(options: [.cacheIntermediates: false])

    static func render(_ tool: AnnotationTool, rect: CGRect, size: CGFloat, source: CGImage, scale: CGFloat) -> CGImage? {
        guard let crop = source.cropped(toPoints: rect, scale: scale) else { return nil }
        let input = CIImage(cgImage: crop)
        let extent = input.extent
        let output: CIImage?
        switch tool {
        case .pixelate:
            let f = CIFilter(name: "CIPixellate")!
            f.setValue(input.clampedToExtent(), forKey: kCIInputImageKey)
            f.setValue(max(6, size * 2.5) * scale, forKey: kCIInputScaleKey)
            f.setValue(CIVector(x: extent.minX, y: extent.minY), forKey: kCIInputCenterKey)
            output = f.outputImage
        case .blur:
            let f = CIFilter(name: "CIGaussianBlur")!
            f.setValue(input.clampedToExtent(), forKey: kCIInputImageKey)
            f.setValue(max(4, size * 2) * scale, forKey: kCIInputRadiusKey)
            output = f.outputImage
        default:
            output = nil
        }
        guard let output else { return nil }
        return context.createCGImage(output.cropped(to: extent), from: extent)
    }
}

// MARK: - Helpers

extension CGPoint {
    func distance(to p: CGPoint) -> CGFloat { hypot(x - p.x, y - p.y) }

    func distance(toSegment a: CGPoint, _ b: CGPoint) -> CGFloat {
        let dx = b.x - a.x, dy = b.y - a.y
        let len2 = dx * dx + dy * dy
        guard len2 > 0 else { return distance(to: a) }
        let t = max(0, min(1, ((x - a.x) * dx + (y - a.y) * dy) / len2))
        return distance(to: CGPoint(x: a.x + t * dx, y: a.y + t * dy))
    }
}

extension NSColor {
    var contrastingTextColor: NSColor {
        guard let c = usingColorSpace(.sRGB) else { return .white }
        let luminance = 0.299 * c.redComponent + 0.587 * c.greenComponent + 0.114 * c.blueComponent
        return luminance > 0.65 ? .black : .white
    }

    /// Text outline: black around most colors, white around very dark ones.
    var outlineColor: NSColor {
        guard let c = usingColorSpace(.sRGB) else { return .black }
        let luminance = 0.299 * c.redComponent + 0.587 * c.greenComponent + 0.114 * c.blueComponent
        return luminance < 0.3 ? .white : .black
    }

    var hexString: String {
        guard let c = usingColorSpace(.sRGB) else { return "#000000" }
        return String(format: "#%02X%02X%02X", Int(round(c.redComponent * 255)), Int(round(c.greenComponent * 255)), Int(round(c.blueComponent * 255)))
    }
}
