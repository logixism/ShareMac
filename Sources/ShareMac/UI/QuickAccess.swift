import AppKit
import AVFoundation
import SwiftUI

enum QuickAccessContent {
    case image(CGImage, scale: CGFloat, url: URL?)
    case video(URL)
}

/// Floating glass thumbnail shown after a capture with quick actions (like the macOS screenshot preview).
@MainActor
final class QuickAccess {
    private static var panels: [GlassPanel] = []
    private static let margin: CGFloat = 8

    static func show(_ content: QuickAccessContent) {
        let state = QuickAccessState()
        var panelRef: GlassPanel?
        let view = QuickAccessView(content: content, state: state) {
            if let p = panelRef { dismiss(p) }
        }
        let panel = GlassPanel(rootView: view)
        panelRef = panel
        panel.onEscape = { dismiss(panel) }
        panels.append(panel)
        layout()
        panel.fadeIn()
        state.scheduleDismiss { dismiss(panel) }
    }

    private static func dismiss(_ panel: GlassPanel) {
        guard let i = panels.firstIndex(of: panel) else { return }
        panels.remove(at: i)
        panel.fadeOut { layout() }
    }

    /// Stacks previews upward from the bottom-right corner of the main screen.
    private static func layout() {
        guard let screen = NSScreen.main ?? NSScreen.screens.first else { return }
        let visible = screen.visibleFrame
        var y = visible.minY + margin
        for panel in panels.reversed() {
            let size = panel.frame.size
            panel.setFrame(CGRect(x: visible.maxX - size.width - margin, y: y, width: size.width, height: size.height),
                           display: true, animate: panel.isVisible)
            y += size.height - 16
        }
    }
}

@MainActor
final class QuickAccessState: ObservableObject {
    @Published var hovering = false { didSet { if !hovering { restartTimer() } else { timer?.cancel() } } }
    private var timer: Task<Void, Never>?
    private var onTimeout: (() -> Void)?

    func scheduleDismiss(_ action: @escaping () -> Void) {
        onTimeout = action
        restartTimer()
    }

    private func restartTimer() {
        timer?.cancel()
        timer = Task { [weak self] in
            try? await Task.sleep(for: .seconds(7))
            guard !Task.isCancelled else { return }
            self?.onTimeout?()
        }
    }
}

private struct QuickAccessView: View {
    let content: QuickAccessContent
    @ObservedObject var state: QuickAccessState
    let close: () -> Void
    @ViewState private var thumbnail: NSImage?

    var body: some View {
        VStack(spacing: 10) {
            preview
            GlassContainer(spacing: 6) {
                HStack(spacing: 6) { actions }
            }
        }
        .padding(12)
        .glassBackground(in: .rect(cornerRadius: 24))
        .padding(16)
        .fixedSize()
        .onHover { state.hovering = $0 }
        .task { await loadThumbnail() }
    }

    private var preview: some View {
        ZStack {
            if let thumbnail {
                Image(nsImage: thumbnail)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
            } else {
                Color.secondary.opacity(0.15)
                ProgressView().controlSize(.small)
            }
            if case .video = content {
                Image(systemName: "play.circle.fill")
                    .font(.system(size: 34))
                    .symbolRenderingMode(.palette)
                    .foregroundStyle(.white, .black.opacity(0.45))
            }
        }
        .frame(width: 240, height: 150)
        .clipShape(.rect(cornerRadius: 14))
        .contentShape(.rect(cornerRadius: 14))
        .onDrag { dragProvider() }
        .onTapGesture(count: 2) { open() }
        .help("Drag to share · Double-click to open")
    }

    @ViewBuilder private var actions: some View {
        switch content {
        case let .image(image, scale, url):
            QuickButton(symbol: "doc.on.doc", help: "Copy") {
                Clipboard.copy(image, scale: scale)
                HUD.show("Copied to clipboard", symbol: "doc.on.clipboard")
                close()
            }
            QuickButton(symbol: "pencil.and.scribble", help: "Annotate") {
                EditorWindowController.open(image: image, scale: scale, sourceURL: url)
                close()
            }
            QuickButton(symbol: "pin", help: "Pin to Screen") {
                PinController.show(image: image, scale: scale, frame: nil)
                close()
            }
            QuickButton(symbol: "text.viewfinder", help: "Recognize Text") {
                AppServices.shared.recognizeText(in: image)
                close()
            }
            if canUpload {
                QuickButton(symbol: "arrow.up.circle", help: "Upload") {
                    Uploads.shared.upload(capture: image, scale: scale, file: url,
                                          context: url.map(History.shared.context(for:)) ?? CaptureContext(),
                                          askForDestination: true)
                    close()
                }
            }
            if let url {
                QuickButton(symbol: "folder", help: "Show in Finder") {
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                    close()
                }
            } else {
                QuickButton(symbol: "square.and.arrow.down", help: "Save As…") {
                    close()
                    ImageExport.saveAs(image, scale: scale)
                }
            }
        case let .video(url):
            QuickButton(symbol: "play.fill", help: "Open") { open(); close() }
            QuickButton(symbol: "doc.on.doc", help: "Copy File") {
                Clipboard.copy(fileURL: url)
                HUD.show("Copied file to clipboard", symbol: "doc.on.clipboard")
                close()
            }
            if canUpload {
                QuickButton(symbol: "arrow.up.circle", help: "Upload") {
                    Uploads.shared.upload(files: [url])
                    close()
                }
            }
            QuickButton(symbol: "folder", help: "Show in Finder") {
                NSWorkspace.shared.activateFileViewerSelecting([url])
                close()
            }
        }
        QuickButton(symbol: "xmark", help: "Close", action: close)
    }

    /// The upload button only shows once there is somewhere to upload to.
    private var canUpload: Bool { UploadDestinations.shared.canUpload }

    private func open() {
        switch content {
        case let .image(image, scale, url):
            EditorWindowController.open(image: image, scale: scale, sourceURL: url)
        case let .video(url):
            NSWorkspace.shared.open(url)
        }
    }

    private func dragProvider() -> NSItemProvider {
        switch content {
        case let .image(image, scale, url):
            if let url { return NSItemProvider(contentsOf: url) ?? NSItemProvider() }
            let name = ImageExport.suggestedName(ext: "png", pixelSize: CGSize(width: image.width, height: image.height))
            let temp = FileManager.default.temporaryDirectory.appendingPathComponent(name)
            if let data = ImageExport.data(image, scale: scale, format: .png, quality: 1) { try? data.write(to: temp) }
            return NSItemProvider(contentsOf: temp) ?? NSItemProvider()
        case let .video(url):
            return NSItemProvider(contentsOf: url) ?? NSItemProvider()
        }
    }

    private func loadThumbnail() async {
        switch content {
        case let .image(image, _, _):
            thumbnail = NSImage(cgImage: image, size: .zero)
        case let .video(url):
            let generator = AVAssetImageGenerator(asset: AVURLAsset(url: url))
            generator.appliesPreferredTrackTransform = true
            generator.maximumSize = CGSize(width: 480, height: 300)
            if let (image, _) = try? await generator.image(at: .zero) {
                thumbnail = NSImage(cgImage: image, size: .zero)
            }
        }
    }
}

private struct QuickButton: View {
    let symbol: String
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .semibold))
                .frame(width: 22, height: 22)
        }
        .glassButtonStyle()
        .buttonBorderShape(.circle)
        .help(help)
    }
}
