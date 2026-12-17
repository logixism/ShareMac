import AppKit
import SwiftUI

/// Borderless, transparent floating panel that hosts a SwiftUI view drawing its own Liquid Glass.
final class GlassPanel: NSPanel {
    var allowsKey = false
    var onEscape: (() -> Void)?

    init<Content: View>(rootView: Content, allowsKey: Bool = false) {
        let host = NSHostingView(rootView: rootView)
        host.sizingOptions = [.intrinsicContentSize]
        let size = host.fittingSize
        self.allowsKey = allowsKey
        super.init(contentRect: CGRect(origin: .zero, size: size),
                   styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        level = .floating
        isReleasedWhenClosed = false
        hidesOnDeactivate = false
        isMovableByWindowBackground = true
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        animationBehavior = .utilityWindow
        contentView = host
    }

    override var canBecomeKey: Bool { allowsKey }
    override var canBecomeMain: Bool { false }

    override func cancelOperation(_ sender: Any?) { onEscape?() }

    /// Resizes the panel to the SwiftUI content, keeping the top-left corner in place.
    func fitToContent() {
        guard let host = contentView else { return }
        let size = host.fittingSize
        let top = frame.maxY
        setFrame(CGRect(x: frame.minX, y: top - size.height, width: size.width, height: size.height), display: true)
    }

    func fadeIn() {
        alphaValue = 0
        orderFrontRegardless()
        NSAnimationContext.runAnimationGroup { ctx in
            ctx.duration = 0.18
            animator().alphaValue = 1
        }
    }

    func fadeOut(then: (() -> Void)? = nil) {
        NSAnimationContext.runAnimationGroup({ ctx in
            ctx.duration = 0.2
            animator().alphaValue = 0
        }, completionHandler: { [weak self] in
            self?.orderOut(nil)
            then?()
        })
    }
}

/// Drives the bar of a progress HUD.
@MainActor
final class HUDMeter: ObservableObject {
    @Published var fraction = 0.0
}

/// Small transient glass message ("Copied to clipboard").
@MainActor
enum HUD {
    private static var panel: GlassPanel?
    private static var hideTask: Task<Void, Never>?

    static func show(_ text: String, symbol: String = "checkmark.circle.fill", swatch: NSColor? = nil, duration: Double = 1.6) {
        present(HUDView(text: text, symbol: symbol, swatch: swatch, meter: nil))
        hideTask = Task {
            try? await Task.sleep(for: .seconds(duration))
            guard !Task.isCancelled else { return }
            hide()
        }
    }

    /// Shows `text` with a progress bar driven by the returned meter. Stays until the next message or `hide()`.
    static func showProgress(_ text: String, symbol: String) -> HUDMeter {
        let meter = HUDMeter()
        present(HUDView(text: text, symbol: symbol, swatch: nil, meter: meter))
        return meter
    }

    static func hide() {
        hideTask?.cancel()
        guard let p = panel else { return }
        panel = nil
        p.fadeOut()
    }

    private static func present(_ view: HUDView) {
        hideTask?.cancel()
        panel?.orderOut(nil)
        let p = GlassPanel(rootView: view)
        p.ignoresMouseEvents = true
        p.level = .statusBar
        let screen = NSScreen.withMouse ?? NSScreen.screens[0]
        let visible = screen.visibleFrame
        p.setFrameOrigin(CGPoint(x: visible.midX - p.frame.width / 2, y: visible.minY + 60))
        p.fadeIn()
        panel = p
    }
}

private struct HUDView: View {
    let text: String
    let symbol: String
    let swatch: NSColor?
    let meter: HUDMeter?

    var body: some View {
        HStack(spacing: 10) {
            if let swatch {
                RoundedRectangle(cornerRadius: 5)
                    .fill(Color(nsColor: swatch))
                    .frame(width: 20, height: 20)
                    .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(.primary.opacity(0.2)))
            } else {
                Image(systemName: symbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(.tint)
            }
            Text(text)
                .font(.system(size: 14, weight: .medium))
                .lineLimit(3)
                .frame(maxWidth: 420)
                .fixedSize(horizontal: false, vertical: true)
            if let meter { HUDMeterBar(meter: meter) }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .glassBackground(in: .capsule)
        .padding(16)
        .fixedSize()
    }
}

private struct HUDMeterBar: View {
    @ObservedObject var meter: HUDMeter

    var body: some View {
        ProgressView(value: meter.fraction)
            .frame(width: 90)
    }
}
