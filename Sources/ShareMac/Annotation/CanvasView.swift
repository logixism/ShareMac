import AppKit
import Carbon.HIToolbox
import Combine
import SwiftUI

/// Displays a frozen screen image through its layer (GPU-composited, never redrawn).
final class FrozenImageView: NSView {
    init(frame: NSRect, image: CGImage) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.contents = image
        layer?.contentsGravity = .resize
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }
    override var isFlipped: Bool { true }
}

/// Region selection + in-place annotation surface laid over a frozen screen image.
final class CanvasView: NSView, NSTextFieldDelegate {
    enum Purpose { case region, window, colorPicker, recordRegion, ocrRegion, editor }
    enum Phase { case selecting, annotating }
    struct WindowTarget { let id: CGWindowID; let rect: CGRect }

    let image: CGImage
    let pixelScale: CGFloat
    let purpose: Purpose
    let model = AnnotatorModel()
    var windowTargets: [WindowTarget] = []
    /// Outline of the part of the display that shows pixels, in view coordinates, when it isn't the whole view.
    var screenOutline: CGPath?
    /// The pointer captured with the frozen image, and its hot spot on this display (if it was here).
    var capturedCursor: CursorSnapshot?
    var cursorLocation: CGPoint?
    private(set) var phase: Phase
    private(set) var selection: CGRect = .zero

    /// False on secondary displays once the selection has been made on another one.
    var isInteractive = true { didSet { needsDisplay = true } }

    var onAreaSelected: ((CanvasView, CGRect, CGWindowID?) -> Void)?
    var onAnnotationStarted: ((CanvasView) -> Void)?
    var onSelectionReset: ((CanvasView) -> Void)?
    var onColorPicked: ((NSColor) -> Void)?
    var onAction: ((CanvasView, AnnotatorAction) -> Void)?

    private enum Drag {
        case none
        case newSelection(CGPoint)
        case moveSelection(CGPoint, CGRect)
        case resize(RectHandle, CGRect)
        case draw
        case moveAnnotation(UUID, CGPoint)
        /// The annotation as it was on mouse down, the handle that was grabbed, and where.
        case reshape(Annotation, Annotation.Handle, CGPoint)
    }

    private var mouse: CGPoint?
    private var hoverTarget: WindowTarget?
    private var drag: Drag = .none
    private var didDrag = false
    private var draft: Annotation?
    private var textField: NSTextField?
    private var textAnchor: CGPoint = .zero
    private var toolbarHost: NSHostingView<AnnotationToolbar>?
    private var cancellables = Set<AnyCancellable>()
    private let prefs = Preferences.shared

    init(frame: NSRect, image: CGImage, purpose: Purpose) {
        self.image = image
        self.purpose = purpose
        pixelScale = CGFloat(image.width) / frame.width
        phase = purpose == .editor ? .annotating : .selecting
        super.init(frame: frame)
        if purpose == .editor { selection = CGRect(origin: .zero, size: frame.size) }
        wantsLayer = true
        layerContentsRedrawPolicy = .onSetNeedsDisplay
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect, .cursorUpdate],
                                       owner: self, userInfo: nil))
        model.actionHandler = { [weak self] in self?.trigger($0) }
        model.effectRefresher = { [weak self] in self?.refreshEffect(&$0) }
        model.objectWillChange
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.modelChanged() }
            .store(in: &cancellables)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    func setInitialMouse(_ p: CGPoint?) {
        mouse = p
        updateHover()
        needsDisplay = true
    }

    private func modelChanged() {
        needsDisplay = true
        updateCursor()
        styleTextField()
        if textField == nil, let window, window.firstResponder !== self { window.makeFirstResponder(self) }
    }

    // MARK: Mouse

    private func location(_ event: NSEvent) -> CGPoint {
        let p = convert(event.locationInWindow, from: nil)
        return CGPoint(x: min(max(0, p.x), bounds.width), y: min(max(0, p.y), bounds.height))
    }

    override func mouseMoved(with event: NSEvent) {
        mouse = location(event)
        updateHover()
        updateCursor()
        needsDisplay = true
    }

    override func mouseEntered(with event: NSEvent) { mouseMoved(with: event) }

    override func mouseExited(with event: NSEvent) {
        mouse = nil
        hoverTarget = nil
        needsDisplay = true
    }

    override func cursorUpdate(with event: NSEvent) { updateCursor() }

    private func updateHover() {
        guard phase == .selecting, purpose != .colorPicker, let m = mouse, isInteractive else {
            hoverTarget = nil
            return
        }
        hoverTarget = windowTargets.first { $0.rect.contains(m) }
    }

    override func mouseDown(with event: NSEvent) {
        guard isInteractive else { return }
        let p = location(event)
        mouse = p
        didDrag = false
        if textField != nil {
            commitText()
            return
        }
        switch phase {
        case .selecting:
            if purpose == .colorPicker {
                onColorPicked?(color(at: p))
                return
            }
            drag = .newSelection(p)
        case .annotating:
            if let (a, h) = annotationHandle(at: p) {
                drag = .reshape(a, h, p)
                return
            }
            if let h = handle(at: p) {
                drag = .resize(h, selection)
                return
            }
            switch model.tool {
            case .select:
                if let a = model.hit(p) {
                    model.selectedID = a.id
                    if event.clickCount == 2, a.tool == .text { editText(a); return }
                    drag = .moveAnnotation(a.id, p)
                } else {
                    model.selectedID = nil
                    if purpose != .editor, selection.contains(p) {
                        if event.clickCount == 2 { trigger(.done); return }
                        drag = .moveSelection(p, selection)
                    }
                }
            case .text:
                if let a = model.hit(p), a.tool == .text { editText(a) } else { beginText(at: p) }
            case .counter:
                model.add(Annotation(tool: .counter, start: p, end: p, color: model.color, size: model.size,
                                     number: model.nextCounterNumber))
            case .cursor:
                if let a = model.annotations.last(where: { $0.tool == .cursor && $0.hitTest(p) }) {
                    model.selectedID = a.id
                    drag = .moveAnnotation(a.id, p)
                } else if let pointer = capturedCursor ?? CursorSnapshot(.arrow, scale: pixelScale) {
                    let a = Annotation(tool: .cursor, start: p, end: p, color: model.color, size: model.size, cursor: pointer)
                    model.add(a)
                    model.selectedID = a.id  // so ⌫ removes it right away
                }
            default:
                // The smart eraser paints with the screenshot's color under the first click (ShareX behavior).
                let ink = model.tool.samplesColor ? color(at: p) : model.color
                draft = Annotation(tool: model.tool, start: p, end: p, points: [p], color: ink, size: model.size,
                                   filled: model.filled && model.tool.usesFill)
                drag = .draw
            }
        }
        needsDisplay = true
    }

    override func mouseDragged(with event: NSEvent) {
        guard isInteractive else { return }
        let p = location(event)
        mouse = p
        switch drag {
        case .none:
            return
        case .newSelection(let origin):
            if origin.distance(to: p) > 3 { didDrag = true }
            if didDrag { selection = snapped(CGRect(corner: origin, p)) }
        case .moveSelection(let origin, let original):
            didDrag = true
            var r = original.offsetBy(dx: p.x - origin.x, dy: p.y - origin.y)
            r.origin.x = min(max(0, r.origin.x), bounds.width - r.width)
            r.origin.y = min(max(0, r.origin.y), bounds.height - r.height)
            selection = snapped(r)
        case .resize(let h, let original):
            selection = snapped(resized(original, handle: h, to: p))
        case .draw:
            guard var d = draft else { return }
            if d.tool.isFreehand {
                if let last = d.points.last, last.distance(to: p) >= 1 { d.points.append(p) }
            } else {
                d.end = event.modifierFlags.contains(.shift) ? Annotation.constrained(from: d.start, to: p, tool: d.tool) : p
            }
            draft = d
        case .moveAnnotation(let id, let last):
            if !didDrag { model.checkpoint() }
            didDrag = true
            model.mutate(id) { $0.offset(by: CGVector(dx: p.x - last.x, dy: p.y - last.y)) }
            drag = .moveAnnotation(id, p)
        case .reshape(let original, let h, let origin):
            if !didDrag { model.checkpoint() }
            didDrag = true
            model.mutate(original.id) {
                $0 = original.dragging(h, by: CGVector(dx: p.x - origin.x, dy: p.y - origin.y),
                                       constrained: event.modifierFlags.contains(.shift))
                // A stale pixelate/blur image would be stretched: show the placeholder until the mouse is released,
                // as while drawing.
                $0.effectImage = nil
            }
        }
        layoutToolbar()
        needsDisplay = true
    }

    override func mouseUp(with event: NSEvent) {
        guard isInteractive else { return }
        switch drag {
        case .newSelection:
            if didDrag, selection.width >= 4, selection.height >= 4 {
                finishSelection(selection, windowID: nil)
            } else if let t = hoverTarget {
                finishSelection(snapped(t.rect.intersection(bounds)), windowID: t.id)
            } else if purpose != .window {
                finishSelection(bounds, windowID: nil)
            } else {
                selection = .zero
            }
        case .draw:
            if var d = draft, d.isMeaningful {
                if d.tool.isEffect { refreshEffect(&d) }
                model.add(d)
                if d.tool == .spotlight || d.tool.editsImage || d.tool == .rectangle || d.tool == .ellipse { NSCursor.crosshair.set() }
            }
            draft = nil
        case .moveAnnotation(let id, _):
            if didDrag { model.mutate(id) { if $0.tool.isEffect { refreshEffect(&$0) } } }
        case .reshape(let original, _, _):
            if didDrag { model.mutate(original.id) { if $0.tool.isEffect { refreshEffect(&$0) } } }
        case .none, .moveSelection, .resize:
            break
        }
        drag = .none
        layoutToolbar()
        updateCursor()
        needsDisplay = true
    }

    override func rightMouseDown(with event: NSEvent) {
        guard isInteractive else { return }
        switch phase {
        case .selecting:
            if case .newSelection = drag {
                drag = .none
                selection = .zero
                needsDisplay = true
            } else {
                trigger(.cancel)
            }
        case .annotating:
            // Like ShareX: right-click drops the region so a new one can be drawn. Only the pointer may be lost.
            guard purpose == .region, model.annotations.allSatisfy({ $0.tool == .cursor }) else { return }
            model.reset()
            phase = .selecting
            selection = .zero
            toolbarHost?.removeFromSuperview()
            toolbarHost = nil
            updateHover()
            onSelectionReset?(self)
            needsDisplay = true
        }
    }

    private func finishSelection(_ r: CGRect, windowID: CGWindowID?) {
        selection = r
        hoverTarget = nil
        if purpose == .region {
            phase = .annotating
            if prefs.showCursor, let capturedCursor, let cursorLocation,
               capturedCursor.frame(at: cursorLocation).intersects(r) {
                model.seed(Annotation(tool: .cursor, start: cursorLocation, end: cursorLocation, color: model.color,
                                      size: model.size, cursor: capturedCursor))
            }
            showToolbar()
            onAnnotationStarted?(self)
            window?.makeFirstResponder(self)
            updateCursor()
            needsDisplay = true
        } else {
            onAreaSelected?(self, r, windowID)
        }
    }

    // MARK: Keyboard

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard textField == nil, window?.firstResponder === self else { return super.performKeyEquivalent(with: event) }
        return handleCommandKey(event) || super.performKeyEquivalent(with: event)
    }

    private func handleCommandKey(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.contains(.command) else { return false }
        let key = event.charactersIgnoringModifiers?.lowercased() ?? ""
        let shift = event.modifierFlags.contains(.shift)
        switch key {
        case "z" where phase == .annotating:
            shift ? model.redo() : model.undo()
        case "c" where phase == .annotating:
            trigger(.copy)
        case "s" where phase == .annotating:
            trigger(.saveAs)
        case "w", ".":
            trigger(.cancel)
        default:
            return false
        }
        return true
    }

    override func keyDown(with event: NSEvent) {
        let mods = event.modifierFlags.intersection([.command, .option, .control])
        if mods.contains(.command) {
            if !handleCommandKey(event) { super.keyDown(with: event) }
            return
        }
        switch Int(event.keyCode) {
        case kVK_Escape:
            if phase == .annotating, model.selectedID != nil { model.selectedID = nil } else { trigger(.cancel) }
            return
        case kVK_Return, kVK_ANSI_KeypadEnter:
            if phase == .annotating { trigger(.done) }
            return
        case kVK_Delete, kVK_ForwardDelete:
            model.deleteSelected()
            return
        case kVK_Space:
            if phase == .selecting, purpose != .colorPicker, isInteractive { finishSelection(bounds, windowID: nil) }
            return
        case kVK_LeftArrow, kVK_RightArrow, kVK_UpArrow, kVK_DownArrow:
            nudge(event)
            return
        default:
            break
        }
        if phase == .annotating, mods.isEmpty, event.charactersIgnoringModifiers?.lowercased() == "f" {
            if model.fillTarget.usesFill { model.filled.toggle() }
            return
        }
        if phase == .annotating, mods.isEmpty, let c = event.charactersIgnoringModifiers?.lowercased().first,
           let tool = AnnotationTool.allCases.first(where: { $0.key == c }) {
            model.tool = tool
            return
        }
        if purpose == .colorPicker, mods.isEmpty, event.charactersIgnoringModifiers?.lowercased() == "c", let m = mouse {
            onColorPicked?(color(at: m))
        }
    }

    private func nudge(_ event: NSEvent) {
        let step: CGFloat = event.modifierFlags.contains(.shift) ? 10 : 1
        var d = CGVector.zero
        switch Int(event.keyCode) {
        case kVK_LeftArrow: d.dx = -step
        case kVK_RightArrow: d.dx = step
        case kVK_UpArrow: d.dy = -step
        default: d.dy = step
        }
        if phase == .annotating, let id = model.selectedID {
            model.checkpoint()
            model.mutate(id) {
                $0.offset(by: d)
                if $0.tool.isEffect { refreshEffect(&$0) }
            }
        } else if phase == .selecting, let screen = window?.screen {
            // Move the pointer for pixel-precise selection.
            let current = NSEvent.mouseLocation
            let target = CGPoint(x: current.x + d.dx, y: current.y - d.dy)
            let cg = CGPoint(x: target.x, y: ScreenGeometry.primaryHeight - target.y)
            CGWarpMouseCursorPosition(cg)
            mouse = CGPoint(x: target.x - screen.frame.minX, y: screen.frame.maxY - target.y)
            updateHover()
            needsDisplay = true
        }
    }

    // MARK: Text

    private func beginText(at p: CGPoint, text: String = "") {
        let field = NSTextField(string: text)
        field.isBordered = false
        field.isBezeled = false
        field.focusRingType = .none
        field.placeholderString = "Type, then ↩"
        field.cell?.wraps = false
        field.cell?.isScrollable = true
        field.delegate = self
        textAnchor = p
        addSubview(field)
        textField = field
        styleTextField()
        window?.makeFirstResponder(field)
        field.currentEditor()?.selectedRange = NSRange(location: (text as NSString).length, length: 0)
    }

    /// Matches the live text field to the toolbar style (font, color, background) as it changes while typing.
    private func styleTextField() {
        guard let field = textField else { return }
        let proto = Annotation(tool: .text, start: textAnchor, end: textAnchor, color: model.color, size: model.size,
                               filled: model.filled, textStyle: model.textStyle)
        field.drawsBackground = model.filled
        field.backgroundColor = model.color
        field.font = proto.textAttributes[.font] as? NSFont
        field.textColor = proto.textAttributes[.foregroundColor] as? NSColor
        resizeTextField()
    }

    private func editText(_ a: Annotation) {
        model.selectedID = a.id
        model.tool = .text
        model.color = a.color
        model.size = a.size
        model.filled = a.filled
        model.textStyle = a.textStyle
        model.selectedID = a.id
        model.deleteSelected()
        beginText(at: a.start, text: a.text)
    }

    private func resizeTextField() {
        guard let field = textField else { return }
        let size = field.cell?.cellSize ?? .zero
        // NSTextField's cell insets its text by ~2pt; offset so the committed text lands in place.
        field.frame = CGRect(x: textAnchor.x - 2, y: textAnchor.y, width: max(size.width + 20, 120), height: size.height)
    }

    func controlTextDidChange(_ obj: Notification) { resizeTextField() }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
        if selector == #selector(NSResponder.insertNewline(_:)) {
            commitText()
            return true
        }
        if selector == #selector(NSResponder.cancelOperation(_:)) {
            textField?.stringValue = ""
            commitText()
            return true
        }
        return false
    }

    private func commitText() {
        guard let field = textField else { return }
        textField = nil
        let text = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        field.removeFromSuperview()
        if !text.isEmpty {
            model.add(Annotation(tool: .text, start: textAnchor, end: textAnchor, color: model.color, size: model.size,
                                 filled: model.filled, text: text, textStyle: model.textStyle))
        }
        window?.makeFirstResponder(self)
        needsDisplay = true
    }

    // MARK: Actions

    private func trigger(_ action: AnnotatorAction) {
        commitText()
        onAction?(self, action)
    }

    /// Flattens the selected area and its annotations into an image at full pixel resolution.
    func renderOutput() -> CGImage? {
        commitText()
        let s = pixelScale
        let pxRect = CGRect(x: selection.minX * s, y: selection.minY * s, width: selection.width * s, height: selection.height * s)
            .integral.intersection(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        guard pxRect.width >= 1, pxRect.height >= 1, let crop = image.cropping(to: pxRect),
              let ctx = CGContext(data: nil, width: Int(pxRect.width), height: Int(pxRect.height), bitsPerComponent: 8,
                                  bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        ctx.interpolationQuality = .high
        ctx.draw(crop, in: CGRect(x: 0, y: 0, width: pxRect.width, height: pxRect.height))
        guard !model.annotations.isEmpty else { return ctx.makeImage() }
        // Switch to the canvas' top-left point space.
        ctx.translateBy(x: 0, y: pxRect.height)
        ctx.scaleBy(x: 1, y: -1)
        ctx.scaleBy(x: s, y: s)
        ctx.translateBy(x: -pxRect.minX / s, y: -pxRect.minY / s)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: true)
        AnnotationRenderer.draw(model.annotations, in: ctx, area: CGRect(x: pxRect.minX / s, y: pxRect.minY / s,
                                                                          width: pxRect.width / s, height: pxRect.height / s))
        NSGraphicsContext.restoreGraphicsState()
        return ctx.makeImage()
    }

    func color(at p: CGPoint) -> NSColor {
        let px = CGRect(x: floor(p.x * pixelScale), y: floor(p.y * pixelScale), width: 1, height: 1)
        guard let pixel = image.cropping(to: px) else { return .black }
        var bytes = [UInt8](repeating: 0, count: 4)
        bytes.withUnsafeMutableBytes { buf in
            guard let ctx = CGContext(data: buf.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
            ctx.draw(pixel, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        }
        return NSColor(srgbRed: CGFloat(bytes[0]) / 255, green: CGFloat(bytes[1]) / 255, blue: CGFloat(bytes[2]) / 255, alpha: 1)
    }

    private func refreshEffect(_ a: inout Annotation) {
        a.effectImage = EffectRenderer.render(a.tool, rect: a.rect, size: a.size, source: image, scale: pixelScale)
    }

    // MARK: Geometry

    /// Aligns a rect to the device pixel grid so the output has no half pixels.
    private func snapped(_ r: CGRect) -> CGRect {
        let s = pixelScale
        let x0 = (r.minX * s).rounded() / s, y0 = (r.minY * s).rounded() / s
        let x1 = (r.maxX * s).rounded() / s, y1 = (r.maxY * s).rounded() / s
        return CGRect(x: x0, y: y0, width: x1 - x0, height: y1 - y0)
    }

    private func handle(at p: CGPoint) -> RectHandle? {
        guard purpose == .region, phase == .annotating else { return nil }
        return RectHandle.allCases.first { $0.point(on: selection).distance(to: p) <= 9 }
    }

    private func resized(_ r: CGRect, handle: RectHandle, to p: CGPoint) -> CGRect {
        let (a, b) = r.corners(dragging: handle, to: p)
        let out = CGRect(corner: a, b)
        return CGRect(x: out.minX, y: out.minY, width: max(1, out.width), height: max(1, out.height))
    }

    /// The dashed frame around a selected annotation. Its box handles sit on it.
    private func selectionOutline(of a: Annotation) -> CGRect { a.bounds.insetBy(dx: -5, dy: -5) }

    private func handlePoint(_ h: Annotation.Handle, of a: Annotation) -> CGPoint {
        switch h {
        case .start: a.start
        case .end: a.end
        case .bend: a.bendPoint
        case .box(let side): side.point(on: selectionOutline(of: a))
        }
    }

    /// The handle of the selected annotation at `p`: the nearest one where several are in reach.
    private func annotationHandle(at p: CGPoint) -> (Annotation, Annotation.Handle)? {
        guard phase == .annotating, let a = model.selected else { return nil }
        var best: (handle: Annotation.Handle, distance: CGFloat)?
        for h in a.handles {
            let d = handlePoint(h, of: a).distance(to: p)
            if d <= 8, d < best?.distance ?? .infinity { best = (h, d) }
        }
        return best.map { (a, $0.handle) }
    }

    // MARK: Toolbar & cursor

    private func showToolbar() {
        guard purpose != .editor else { return }
        if toolbarHost == nil {
            // The toolbar grows when text options appear; keep it positioned around the selection. SwiftUI reports the
            // change from inside the hosting view's layout pass, where `fittingSize` is still stale (zero at first);
            // resizing the host there leaves it misplaced or zero-sized, so clicks fall through. Re-layout afterwards.
            let host = NSHostingView(rootView: AnnotationToolbar(model: model, onResize: { [weak self] in
                DispatchQueue.main.async { self?.layoutToolbar() }
            }))
            addSubview(host)
            toolbarHost = host
        }
        layoutToolbar()
    }

    private func layoutToolbar() {
        guard let host = toolbarHost else { return }
        let size = host.fittingSize
        let x = min(max(0, selection.midX - size.width / 2), bounds.width - size.width)
        let y: CGFloat
        if selection.maxY + size.height <= bounds.height {
            y = selection.maxY - 4
        } else if selection.minY - size.height >= 0 {
            y = selection.minY - size.height + 4
        } else {
            y = max(0, selection.maxY - size.height - 8)
        }
        host.frame = CGRect(x: x, y: y, width: size.width, height: size.height)
    }

    private func updateCursor() {
        guard let m = mouse, isInteractive else { return }
        if let host = toolbarHost, host.frame.contains(m) {
            NSCursor.arrow.set()
            return
        }
        if phase == .selecting {
            NSCursor.crosshair.set()
            return
        }
        // A handle that is being dragged keeps its cursor, also where Shift takes it away from the pointer.
        let grabbed: Annotation.Handle? = if case .reshape(_, let h, _) = drag { h } else { annotationHandle(at: m)?.1 }
        if let grabbed {
            cursor(for: grabbed).set()
            return
        }
        if let h = handle(at: m) {
            cursor(for: h).set()
            return
        }
        switch model.tool {
        case .select:
            if case .moveAnnotation = drag { NSCursor.closedHand.set() }
            else if model.hit(m) != nil || (purpose != .editor && selection.contains(m)) { NSCursor.openHand.set() }
            else { NSCursor.arrow.set() }
        case .text:
            NSCursor.iBeam.set()
        case .cursor:
            if case .moveAnnotation = drag { NSCursor.closedHand.set() }
            else if model.annotations.contains(where: { $0.tool == .cursor && $0.hitTest(m) }) { NSCursor.openHand.set() }
            else { NSCursor.crosshair.set() }
        default:
            NSCursor.crosshair.set()
        }
    }

    private func cursor(for h: RectHandle) -> NSCursor {
        let position: NSCursor.FrameResizePosition = switch h {
        case .topLeft: .topLeft
        case .top: .top
        case .topRight: .topRight
        case .right: .right
        case .bottomRight: .bottomRight
        case .bottom: .bottom
        case .bottomLeft: .bottomLeft
        case .left: .left
        }
        return .frameResize(position: position, directions: .all)
    }

    private func cursor(for h: Annotation.Handle) -> NSCursor {
        switch h {
        case .start, .end, .bend: .crosshair
        case .box(let side): cursor(for: side)
        }
    }

    // MARK: Drawing

    private var hole: CGRect? {
        switch phase {
        case .annotating:
            return selection
        case .selecting:
            if case .newSelection = drag, didDrag { return selection }
            return hoverTarget?.rect
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        let hole = isInteractive ? self.hole : nil

        if purpose != .editor {
            ctx.saveGState()
            let path = CGMutablePath()
            path.addRect(bounds)
            if let hole, !hole.isEmpty { path.addRect(hole) }
            ctx.addPath(path)
            ctx.setFillColor(NSColor.black.withAlphaComponent(phase == .selecting && hole == nil ? 0.18 : 0.42).cgColor)
            ctx.fillPath(using: .evenOdd)
            ctx.restoreGState()
        }

        if phase == .annotating {
            ctx.saveGState()
            ctx.clip(to: selection)
            var items = model.annotations
            if let draft { items.append(draft) }
            if model.isPreviewingSize, let preview = sizePreview() { items.append(preview) }
            AnnotationRenderer.draw(items, in: ctx, area: selection)
            ctx.restoreGState()
            if let selected = model.selected {
                ctx.saveGState()
                ctx.setStrokeColor(NSColor.controlAccentColor.cgColor)
                ctx.setLineWidth(1)
                ctx.setLineDash(phase: 0, lengths: [5, 3])
                ctx.stroke(selectionOutline(of: selected))
                ctx.restoreGState()
                for h in selected.handles {
                    // The bend handle is filled in, to tell it from the ones that move an end.
                    let isBend = if case .bend = h { true } else { false }
                    drawHandle(at: handlePoint(h, of: selected), diameter: 8, filled: isBend, in: ctx)
                }
            }
        }

        guard purpose != .editor, isInteractive else { return }

        if let hole, !hole.isEmpty {
            ctx.saveGState()
            if phase == .selecting, hoverTarget != nil, hole == hoverTarget?.rect {
                // Half of a 6 pt line is clipped away, leaving a 3 pt band along the inside of the target. Where the
                // display's own outline cuts the target short, the band follows it instead of running off the panel.
                ctx.setStrokeColor(NSColor.controlAccentColor.cgColor)
                ctx.setLineWidth(6)
                ctx.clip(to: hole)
                if let screenOutline {
                    ctx.addPath(screenOutline)
                    ctx.clip()
                    ctx.addPath(screenOutline)
                }
                ctx.addRect(hole)
                ctx.strokePath()
            } else {
                ctx.setStrokeColor(NSColor.black.withAlphaComponent(0.35).cgColor)
                ctx.setLineWidth(3)
                ctx.stroke(hole.insetBy(dx: -1, dy: -1))
                ctx.setStrokeColor(NSColor.white.cgColor)
                ctx.setLineWidth(1)
                ctx.stroke(hole.insetBy(dx: -0.5, dy: -0.5))
            }
            ctx.restoreGState()
            drawSizeLabel(for: hole, in: ctx)
        }

        if phase == .annotating, purpose == .region {
            for h in RectHandle.allCases { drawHandle(at: h.point(on: selection), diameter: 9, in: ctx) }
        }

        if phase == .selecting, let m = mouse {
            if prefs.showCrosshair { drawCrosshair(at: m, in: ctx) }
            if prefs.showMagnifier || purpose == .colorPicker { drawLoupe(at: m, in: ctx) }
        }
    }

    /// What the current size produces, centered in the selection, for the tool the size applies to.
    /// Drawn only on screen while the size slider is in use; never part of the output.
    private func sizePreview() -> Annotation? {
        let tool = model.selected?.tool ?? model.tool
        let c = CGPoint(x: selection.midX, y: selection.midY)
        var a = Annotation(tool: tool, start: c, end: c, points: [c], color: model.color, size: model.size,
                           filled: model.filled && tool.usesFill, textStyle: model.textStyle)
        switch tool {
        case .rectangle, .ellipse, .line, .arrow, .pen:
            a.tool = .pen  // a single-point stroke: a round dot exactly as wide as the line
        case .highlighter:
            break  // a single-point stroke: one square of the marker's width
        case .text:
            a.text = "Aa"
            let s = a.textSize
            a.start = CGPoint(x: c.x - s.width / 2, y: c.y - s.height / 2)
        case .counter:
            a.number = model.selected?.number ?? model.nextCounterNumber
        case .pixelate, .blur:
            let half = min(120, selection.width, selection.height) / 2
            a.start = CGPoint(x: c.x - half, y: c.y - half)
            a.end = CGPoint(x: c.x + half, y: c.y + half)
            refreshEffect(&a)
        case .select, .spotlight, .smartEraser, .cursor:
            return nil  // size has no visible effect
        }
        return a
    }

    private func drawHandle(at c: CGPoint, diameter: CGFloat, filled: Bool = false, in ctx: CGContext) {
        let r = CGRect(x: c.x - diameter / 2, y: c.y - diameter / 2, width: diameter, height: diameter)
        ctx.saveGState()
        ctx.setShadow(offset: .zero, blur: 2, color: NSColor.black.withAlphaComponent(0.5).cgColor)
        ctx.setFillColor((filled ? NSColor.controlAccentColor : .white).cgColor)
        ctx.fillEllipse(in: r)
        ctx.setShadow(offset: .zero, blur: 0)
        ctx.setStrokeColor((filled ? NSColor.white : .controlAccentColor).cgColor)
        ctx.setLineWidth(1.5)
        ctx.strokeEllipse(in: r.insetBy(dx: 1, dy: 1))
        ctx.restoreGState()
    }

    private func drawCrosshair(at m: CGPoint, in ctx: CGContext) {
        ctx.saveGState()
        let x = floor(m.x) + 0.5, y = floor(m.y) + 0.5
        ctx.setLineWidth(1)
        ctx.setStrokeColor(NSColor.black.withAlphaComponent(0.4).cgColor)
        ctx.setLineDash(phase: 0, lengths: [4, 4])
        ctx.strokeLineSegments(between: [CGPoint(x: 0, y: y), CGPoint(x: bounds.width, y: y),
                                         CGPoint(x: x, y: 0), CGPoint(x: x, y: bounds.height)])
        ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.85).cgColor)
        ctx.setLineDash(phase: 4, lengths: [4, 4])
        ctx.strokeLineSegments(between: [CGPoint(x: 0, y: y), CGPoint(x: bounds.width, y: y),
                                         CGPoint(x: x, y: 0), CGPoint(x: x, y: bounds.height)])
        ctx.restoreGState()
    }

    private func drawSizeLabel(for r: CGRect, in ctx: CGContext) {
        let text = "\(Int((r.width * pixelScale).rounded())) × \(Int((r.height * pixelScale).rounded()))" as NSString
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .semibold),
            .foregroundColor: NSColor.white,
        ]
        let size = text.size(withAttributes: attrs)
        var box = CGRect(x: r.minX, y: r.minY - size.height - 10, width: size.width + 14, height: size.height + 6)
        if box.minY < 2 { box.origin.y = r.minY + 6; box.origin.x += 6 }
        box.origin.x = min(max(2, box.origin.x), bounds.width - box.width - 2)
        ctx.saveGState()
        ctx.addPath(CGPath(roundedRect: box, cornerWidth: box.height / 2, cornerHeight: box.height / 2, transform: nil))
        ctx.setFillColor(NSColor.black.withAlphaComponent(0.72).cgColor)
        ctx.fillPath()
        ctx.restoreGState()
        text.draw(at: CGPoint(x: box.minX + 7, y: box.minY + 3), withAttributes: attrs)
    }

    private func drawLoupe(at m: CGPoint, in ctx: CGContext) {
        let cells = 15, cell: CGFloat = 8
        let side = CGFloat(cells) * cell
        let infoHeight: CGFloat = 40
        let px = Int(floor(m.x * pixelScale)), py = Int(floor(m.y * pixelScale))
        var origin = CGPoint(x: m.x + 24, y: m.y + 24)
        if origin.x + side > bounds.width { origin.x = m.x - 24 - side }
        if origin.y + side + infoHeight > bounds.height { origin.y = m.y - 24 - side - infoHeight }
        let frame = CGRect(origin: origin, size: CGSize(width: side, height: side))

        ctx.saveGState()
        let clip = CGPath(roundedRect: frame, cornerWidth: 14, cornerHeight: 14, transform: nil)
        ctx.setShadow(offset: CGSize(width: 0, height: 4), blur: 12, color: NSColor.black.withAlphaComponent(0.5).cgColor)
        ctx.addPath(clip)
        ctx.setFillColor(NSColor.black.cgColor)
        ctx.fillPath()
        ctx.setShadow(offset: .zero, blur: 0)
        ctx.addPath(clip)
        ctx.clip()
        let half = cells / 2
        let wanted = CGRect(x: px - half, y: py - half, width: cells, height: cells)
        let available = wanted.intersection(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        if !available.isEmpty, let crop = image.cropping(to: available) {
            ctx.interpolationQuality = .none
            let dest = CGRect(x: frame.minX + (available.minX - wanted.minX) * cell,
                              y: frame.minY + (available.minY - wanted.minY) * cell,
                              width: available.width * cell, height: available.height * cell)
            ctx.drawFlipped(crop, in: dest)
        }
        // Pixel grid
        ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.08).cgColor)
        ctx.setLineWidth(0.5)
        for i in 1..<cells {
            let o = CGFloat(i) * cell
            ctx.strokeLineSegments(between: [CGPoint(x: frame.minX + o, y: frame.minY), CGPoint(x: frame.minX + o, y: frame.maxY),
                                             CGPoint(x: frame.minX, y: frame.minY + o), CGPoint(x: frame.maxX, y: frame.minY + o)])
        }
        let center = CGRect(x: frame.minX + CGFloat(half) * cell, y: frame.minY + CGFloat(half) * cell, width: cell, height: cell)
        ctx.setStrokeColor(NSColor.black.cgColor)
        ctx.setLineWidth(2)
        ctx.stroke(center.insetBy(dx: -1, dy: -1))
        ctx.setStrokeColor(NSColor.white.cgColor)
        ctx.setLineWidth(1)
        ctx.stroke(center.insetBy(dx: -0.5, dy: -0.5))
        ctx.restoreGState()

        ctx.saveGState()
        ctx.addPath(clip)
        ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.85).cgColor)
        ctx.setLineWidth(1.5)
        ctx.strokePath()
        ctx.restoreGState()

        // Info: coordinates + color
        let color = color(at: m)
        let info = CGRect(x: frame.minX, y: frame.maxY + 6, width: side, height: infoHeight - 6)
        ctx.saveGState()
        ctx.addPath(CGPath(roundedRect: info, cornerWidth: 10, cornerHeight: 10, transform: nil))
        ctx.setFillColor(NSColor.black.withAlphaComponent(0.75).cgColor)
        ctx.fillPath()
        ctx.restoreGState()
        let swatch = CGRect(x: info.minX + 8, y: info.midY - 8, width: 16, height: 16)
        ctx.setFillColor(color.cgColor)
        ctx.addPath(CGPath(roundedRect: swatch, cornerWidth: 4, cornerHeight: 4, transform: nil))
        ctx.fillPath()
        let attrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.monospacedDigitSystemFont(ofSize: 10, weight: .medium),
            .foregroundColor: NSColor.white,
        ]
        (color.hexString as NSString).draw(at: CGPoint(x: swatch.maxX + 6, y: info.minY + 3), withAttributes: attrs)
        ("\(px), \(py)" as NSString).draw(at: CGPoint(x: swatch.maxX + 6, y: info.minY + 17),
                                          withAttributes: attrs.merging([.foregroundColor: NSColor.white.withAlphaComponent(0.7)]) { $1 })
    }
}

extension CGRect {
    init(corner a: CGPoint, _ b: CGPoint) {
        self.init(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y))
    }
}
