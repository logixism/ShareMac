import AppKit

final class OverlayWindow: NSWindow {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// Full-screen frozen overlays (one per display) used for every interactive capture.
@MainActor
final class OverlaySession {
    enum Outcome {
        case annotated(CGImage, scale: CGFloat, screenRect: CGRect, action: AnnotatorAction)
        case area(FrozenDisplay, rect: CGRect, windowID: CGWindowID?)
        case color(NSColor)
        case cancelled
    }

    private(set) static var current: OverlaySession?

    private let displays: [FrozenDisplay]
    private let windowInfos: [WindowInfo]
    private let purpose: CanvasView.Purpose
    private let completion: (Outcome) -> Void
    private var windows: [OverlayWindow] = []
    private var canvases: [CanvasView] = []

    static func begin(displays: [FrozenDisplay], windows: [WindowInfo], purpose: CanvasView.Purpose,
                      completion: @escaping (Outcome) -> Void) {
        current?.finish(.cancelled)
        let session = OverlaySession(displays: displays, windows: windows, purpose: purpose, completion: completion)
        current = session
        session.show()
    }

    private init(displays: [FrozenDisplay], windows: [WindowInfo], purpose: CanvasView.Purpose,
                 completion: @escaping (Outcome) -> Void) {
        self.displays = displays
        self.windowInfos = windows
        self.purpose = purpose
        self.completion = completion
    }

    private func show() {
        let mouse = NSEvent.mouseLocation
        var keyWindow: OverlayWindow?
        var keyCanvas: CanvasView?
        for display in displays {
            let frame = display.screen.frame
            let window = OverlayWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.setFrame(frame, display: false)
            window.level = .screenSaver
            window.isOpaque = true
            window.backgroundColor = .black
            window.hasShadow = false
            window.isReleasedWhenClosed = false
            window.animationBehavior = .none
            window.acceptsMouseMovedEvents = true
            window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]

            let local = CGRect(origin: .zero, size: frame.size)
            let container = NSView(frame: local)
            container.addSubview(FrozenImageView(frame: local, image: display.image))
            let canvas = CanvasView(frame: local, image: display.image, purpose: purpose)
            canvas.autoresizingMask = [.width, .height]
            canvas.capturedCursor = display.cursor
            canvas.cursorLocation = display.cursorLocation
            canvas.windowTargets = windowInfos.compactMap { info in
                let r = ScreenGeometry.local(info.frame, in: display.screen).intersection(local)
                return r.width > 20 && r.height > 20 ? CanvasView.WindowTarget(id: info.id, rect: r) : nil
            }
            canvas.screenOutline = display.screen.visibleOutline
            wire(canvas, display: display)
            container.addSubview(canvas)
            window.contentView = container
            windows.append(window)
            canvases.append(canvas)

            if NSMouseInRect(mouse, frame, false) {
                canvas.setInitialMouse(CGPoint(x: mouse.x - frame.minX, y: frame.maxY - mouse.y))
                keyWindow = window
                keyCanvas = canvas
            }
        }
        windows.forEach { $0.orderFrontRegardless() }
        NSApp.activate()
        let key = keyWindow ?? windows.first
        key?.makeKeyAndOrderFront(nil)
        key?.makeFirstResponder(keyCanvas ?? canvases.first)
        NSCursor.crosshair.set()
    }

    private func wire(_ canvas: CanvasView, display: FrozenDisplay) {
        canvas.onAnnotationStarted = { [weak self] active in
            guard let self else { return }
            for c in canvases where c !== active { c.isInteractive = false }
            if let window = active.window, !window.isKeyWindow { window.makeKeyAndOrderFront(nil) }
        }
        canvas.onSelectionReset = { [weak self] _ in
            self?.canvases.forEach { $0.isInteractive = true }
        }
        canvas.onAreaSelected = { [weak self] _, rect, windowID in
            self?.finish(.area(display, rect: rect, windowID: windowID))
        }
        canvas.onColorPicked = { [weak self] color in
            self?.finish(.color(color))
        }
        canvas.onAction = { [weak self] canvas, action in
            guard let self else { return }
            if case .cancel = action {
                finish(.cancelled)
                return
            }
            guard let image = canvas.renderOutput() else {
                finish(.cancelled)
                return
            }
            let screenRect = ScreenGeometry.global(canvas.selection, in: display.screen)
            finish(.annotated(image, scale: canvas.pixelScale, screenRect: screenRect, action: action))
        }
    }

    private func finish(_ outcome: Outcome) {
        guard Self.current === self else { return }
        Self.current = nil
        for window in windows {
            window.orderOut(nil)
            window.contentView = nil
        }
        windows.removeAll()
        canvases.removeAll()
        NSCursor.arrow.set()
        completion(outcome)
    }
}
