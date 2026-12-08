import AppKit
import SwiftUI

/// Pins an image to the screen as an always-on-top floating window (ShareX "Pin to screen").
@MainActor
final class PinController: NSObject, NSWindowDelegate {
    private static var all: [PinController] = []

    let image: CGImage
    let scale: CGFloat
    private let panel: PinPanel
    private let baseSize: CGSize
    private var zoom: CGFloat = 1

    static func show(image: CGImage, scale: CGFloat, frame: CGRect?) {
        let controller = PinController(image: image, scale: scale, frame: frame)
        all.append(controller)
        controller.panel.makeKeyAndOrderFront(nil)
    }

    private init(image: CGImage, scale: CGFloat, frame: CGRect?) {
        self.image = image
        self.scale = scale
        baseSize = CGSize(width: CGFloat(image.width) / scale, height: CGFloat(image.height) / scale)
        var rect = frame ?? CGRect(origin: .zero, size: baseSize)
        if frame == nil, let screen = NSScreen.withMouse {
            let v = screen.visibleFrame
            let fit = min(1, (v.width * 0.6) / baseSize.width, (v.height * 0.6) / baseSize.height)
            rect.size = CGSize(width: baseSize.width * fit, height: baseSize.height * fit)
            rect.origin = CGPoint(x: v.midX - rect.width / 2, y: v.midY - rect.height / 2)
        }
        panel = PinPanel(contentRect: rect, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        super.init()
        zoom = rect.width / baseSize.width
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.level = .floating
        panel.isReleasedWhenClosed = false
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.delegate = self
        let view = PinView(controller: self, image: image)
        panel.contentView = view
    }

    func close() {
        panel.orderOut(nil)
        Self.all.removeAll { $0 === self }
    }

    func windowWillClose(_ notification: Notification) { Self.all.removeAll { $0 === self } }

    func zoom(by delta: CGFloat, around anchor: CGPoint? = nil) {
        setZoom(zoom * (1 + delta))
    }

    func setZoom(_ value: CGFloat) {
        zoom = min(max(value, 0.1), 6)
        let old = panel.frame
        let size = CGSize(width: (baseSize.width * zoom).rounded(), height: (baseSize.height * zoom).rounded())
        let frame = CGRect(x: old.midX - size.width / 2, y: old.midY - size.height / 2, width: size.width, height: size.height)
        panel.setFrame(frame, display: true)
        panel.invalidateShadow()
        (panel.contentView as? PinView)?.showZoomBadge(Int((zoom * 100).rounded()))
    }

    func copy() {
        Clipboard.copy(image, scale: scale)
        HUD.show("Copied to clipboard", symbol: "doc.on.clipboard")
    }

    func menu() -> NSMenu {
        let menu = NSMenu()
        menu.addItem(ClosureMenuItem("Copy", symbol: "doc.on.doc") { [weak self] in self?.copy() })
        menu.addItem(ClosureMenuItem("Save As…", symbol: "square.and.arrow.down") { [weak self] in
            guard let self else { return }
            ImageExport.saveAs(image, scale: scale)
        })
        menu.addItem(ClosureMenuItem("Annotate", symbol: "pencil.and.scribble") { [weak self] in
            guard let self else { return }
            EditorWindowController.open(image: image, scale: scale, sourceURL: nil)
        })
        menu.addItem(ClosureMenuItem("Recognize Text", symbol: "text.viewfinder") { [weak self] in
            guard let self else { return }
            AppServices.shared.recognizeText(in: image)
        })
        menu.addItem(.separator())
        menu.addItem(ClosureMenuItem("Actual Size", symbol: "1.magnifyingglass") { [weak self] in self?.setZoom(1) })
        let opacity = NSMenuItem(title: "Opacity", action: nil, keyEquivalent: "")
        opacity.image = NSImage(systemSymbolName: "circle.lefthalf.filled", accessibilityDescription: nil)
        let sub = NSMenu()
        for value in [100, 80, 60, 40] {
            let item = ClosureMenuItem("\(value)%") { [weak self] in self?.panel.alphaValue = CGFloat(value) / 100 }
            item.state = Int((panel.alphaValue * 100).rounded()) == value ? .on : .off
            sub.addItem(item)
        }
        opacity.submenu = sub
        menu.addItem(opacity)
        menu.addItem(.separator())
        menu.addItem(ClosureMenuItem("Close", symbol: "xmark") { [weak self] in self?.close() })
        return menu
    }
}

final class PinPanel: NSPanel {
    override var canBecomeKey: Bool { true }
}

private final class PinView: NSView {
    private weak var controller: PinController?
    private var closeButton: NSHostingView<PinCloseButton>?
    private let badge = NSTextField(labelWithString: "")
    private var badgeTimer: Timer?

    init(controller: PinController, image: CGImage) {
        self.controller = controller
        super.init(frame: .zero)
        wantsLayer = true
        layer?.contents = image
        layer?.contentsGravity = .resizeAspect
        layer?.cornerRadius = 8
        layer?.cornerCurve = .continuous
        layer?.masksToBounds = true
        layer?.borderWidth = 0.5
        layer?.borderColor = NSColor.white.withAlphaComponent(0.35).cgColor
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self))

        badge.font = .monospacedDigitSystemFont(ofSize: 11, weight: .semibold)
        badge.textColor = .white
        badge.alignment = .center
        badge.wantsLayer = true
        badge.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.6).cgColor
        badge.layer?.cornerRadius = 9
        badge.isHidden = true
        addSubview(badge)
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override func layout() {
        super.layout()
        closeButton?.frame = CGRect(x: bounds.maxX - 40, y: bounds.maxY - 40, width: 40, height: 40)
        badge.frame = CGRect(x: bounds.midX - 30, y: bounds.midY - 9, width: 60, height: 18)
    }

    override func mouseEntered(with event: NSEvent) {
        guard closeButton == nil, let controller else { return }
        let button = NSHostingView(rootView: PinCloseButton { [weak controller] in controller?.close() })
        button.frame = CGRect(x: bounds.maxX - 40, y: bounds.maxY - 40, width: 40, height: 40)
        addSubview(button)
        closeButton = button
    }

    override func mouseExited(with event: NSEvent) {
        closeButton?.removeFromSuperview()
        closeButton = nil
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 {
            controller?.close()
            return
        }
        window?.performDrag(with: event)
    }

    override func rightMouseDown(with event: NSEvent) {
        guard let menu = controller?.menu() else { return }
        NSMenu.popUpContextMenu(menu, with: event, for: self)
    }

    override func scrollWheel(with event: NSEvent) {
        let delta = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY * 0.005 : event.scrollingDeltaY * 0.05
        if event.modifierFlags.contains(.option), let window {
            window.alphaValue = min(1, max(0.15, window.alphaValue + delta))
        } else {
            controller?.zoom(by: delta)
        }
    }

    override func magnify(with event: NSEvent) { controller?.zoom(by: event.magnification) }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { controller?.close(); return }  // Esc
        if event.modifierFlags.contains(.command), event.charactersIgnoringModifiers == "c" { controller?.copy(); return }
        if event.modifierFlags.contains(.command), event.charactersIgnoringModifiers == "w" { controller?.close(); return }
        super.keyDown(with: event)
    }

    func showZoomBadge(_ percent: Int) {
        badge.stringValue = "\(percent)%"
        badge.isHidden = false
        badgeTimer?.invalidate()
        badgeTimer = Timer.scheduledTimer(withTimeInterval: 0.8, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.badge.isHidden = true }
        }
    }
}

private struct PinCloseButton: View {
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Image(systemName: "xmark")
                .font(.system(size: 11, weight: .bold))
                .frame(width: 18, height: 18)
        }
        .glassButtonStyle()
        .buttonBorderShape(.circle)
        .padding(4)
        .help("Close (Esc)")
    }
}

/// NSMenuItem that runs a closure.
final class ClosureMenuItem: NSMenuItem {
    private let handler: () -> Void

    init(_ title: String, symbol: String? = nil, handler: @escaping () -> Void) {
        self.handler = handler
        super.init(title: title, action: #selector(run), keyEquivalent: "")
        target = self
        if let symbol { image = NSImage(systemSymbolName: symbol, accessibilityDescription: nil) }
    }

    @available(*, unavailable) required init(coder: NSCoder) { fatalError() }

    @objc private func run() { handler() }
}
