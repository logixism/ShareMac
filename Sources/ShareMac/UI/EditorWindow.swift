import AppKit
import SwiftUI

/// Standalone annotation editor for images that are not on screen (history items, opened files, previews).
@MainActor
final class EditorWindowController: NSWindowController, NSWindowDelegate {
    private static var open: [EditorWindowController] = []

    private let canvas: CanvasView
    private let outputScale: CGFloat
    private let sourceURL: URL?
    /// The app and window the edited capture shows, so a new copy keeps them.
    private let context: CaptureContext
    /// What Done runs. A capture sent here by "Open in editor" brings the rest of its own tasks.
    private let tasks: CaptureTasks?

    static func open(image: CGImage, scale: CGFloat, sourceURL: URL?, context: CaptureContext? = nil, tasks: CaptureTasks? = nil) {
        let controller = EditorWindowController(image: image, scale: scale, sourceURL: sourceURL, context: context, tasks: tasks)
        open.append(controller)
        NSApp.activate()
        controller.window?.center()
        controller.showWindow(nil)
        controller.window?.makeFirstResponder(controller.canvas)
    }

    private init(image: CGImage, scale: CGFloat, sourceURL: URL?, context: CaptureContext?, tasks: CaptureTasks?) {
        self.outputScale = scale
        self.sourceURL = sourceURL
        self.context = context ?? sourceURL.map(History.shared.context(for:)) ?? CaptureContext()
        self.tasks = tasks
        let natural = CGSize(width: CGFloat(image.width) / scale, height: CGFloat(image.height) / scale)
        let visible = (NSScreen.withMouse ?? NSScreen.screens[0]).visibleFrame
        let fit = min(1, (visible.width * 0.9 - 40) / natural.width, (visible.height * 0.9 - 190) / natural.height)
        let size = CGSize(width: max(1, (natural.width * fit).rounded()), height: max(1, (natural.height * fit).rounded()))

        let container = NSView(frame: CGRect(origin: .zero, size: size))
        container.addSubview(FrozenImageView(frame: container.bounds, image: image))
        canvas = CanvasView(frame: container.bounds, image: image, purpose: .editor)
        container.addSubview(canvas)

        let root = EditorRootView(container: container, model: canvas.model, size: size)
        let hosting = NSHostingController(rootView: root)
        hosting.sizingOptions = []
        let window = NSWindow(contentViewController: hosting)
        window.styleMask = [.titled, .closable, .miniaturizable, .fullSizeContentView]
        window.titlebarAppearsTransparent = true
        window.title = sourceURL?.lastPathComponent ?? "ShareMac Editor"
        window.isReleasedWhenClosed = false
        window.setContentSize(hosting.sizeThatFits(in: CGSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)))
        super.init(window: window)
        window.delegate = self
        canvas.onAction = { [weak self] canvas, action in self?.handle(action, canvas: canvas) }
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    private func handle(_ action: AnnotatorAction, canvas: CanvasView) {
        if case .cancel = action {
            close()
            return
        }
        guard let image = canvas.renderOutput() else { return }
        switch action {
        case .done:
            AfterCapture.process(image, scale: outputScale, context: context,
                                 tasks: tasks ?? Preferences.shared.tasks.afterAnnotation)
            close()
        case .copy:
            Clipboard.copy(image, scale: outputScale)
            HUD.show("Copied to clipboard", symbol: "doc.on.clipboard")
        case .saveAs:
            ImageExport.saveAs(image, scale: outputScale, context: context)
        case .pin:
            PinController.show(image: image, scale: outputScale, frame: nil)
        case .ocr:
            AppServices.shared.recognizeText(in: image)
        case .cancel:
            break
        }
    }

    func windowWillClose(_ notification: Notification) {
        Self.open.removeAll { $0 === self }
    }
}

private struct EditorRootView: View {
    let container: NSView
    @ObservedObject var model: AnnotatorModel
    let size: CGSize

    var body: some View {
        VStack(spacing: 6) {
            ViewHost(view: container)
                .frame(width: size.width, height: size.height)
                .clipShape(.rect(cornerRadius: 10))
                .shadow(color: .black.opacity(0.25), radius: 8, y: 3)
            AnnotationToolbar(model: model)
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .frame(minWidth: 640)
    }
}

private struct ViewHost: NSViewRepresentable {
    let view: NSView
    func makeNSView(context: Context) -> NSView { view }
    func updateNSView(_ nsView: NSView, context: Context) {}
}
