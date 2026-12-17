import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

/// Glass panel with a QR code for a link, so a phone can pick up what was just uploaded.
@MainActor
enum QRCodeWindow {
    private static var panels: [GlassPanel] = []

    static func show(_ link: String) {
        guard let code = image(for: link) else {
            HUD.show("That link is too long for a QR code", symbol: "qrcode")
            return
        }
        var panelRef: GlassPanel?
        let view = QRCodeView(link: link, code: code) {
            guard let p = panelRef else { return }
            p.fadeOut { panels.removeAll { $0 === p } }
        }
        let panel = GlassPanel(rootView: view, allowsKey: true)
        panelRef = panel
        panel.onEscape = { panel.fadeOut { panels.removeAll { $0 === panel } } }
        let visible = (NSScreen.withMouse ?? NSScreen.screens[0]).visibleFrame
        panel.setFrameOrigin(CGPoint(x: visible.midX - panel.frame.width / 2, y: visible.midY - panel.frame.height / 2))
        panels.append(panel)
        panel.fadeIn()
    }

    /// One pixel per module; the view scales it up without smoothing.
    static func image(for text: String) -> CGImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(text.utf8)
        filter.correctionLevel = "M"
        guard let output = filter.outputImage else { return nil }
        return CIContext().createCGImage(output, from: output.extent)
    }
}

private struct QRCodeView: View {
    let link: String
    let code: CGImage
    let close: () -> Void
    @ViewState private var copied = false

    var body: some View {
        VStack(spacing: 12) {
            HStack {
                Label("QR Code", systemImage: "qrcode")
                    .font(.headline)
                Spacer()
                Button(action: close) {
                    Image(systemName: "xmark").frame(width: 16, height: 16)
                }
                .glassButtonStyle()
                .buttonBorderShape(.circle)
                .keyboardShortcut(.cancelAction)
            }
            Image(decorative: code, scale: 1)
                .interpolation(.none)
                .resizable()
                .frame(width: 220, height: 220)
                .padding(14)
                .background(.white, in: .rect(cornerRadius: 14))
            Text(link)
                .font(.system(size: 12, design: .monospaced))
                .lineLimit(2)
                .truncationMode(.middle)
                .textSelection(.enabled)
            Button {
                Clipboard.copy(link)
                copied = true
            } label: {
                Label(copied ? "Copied" : "Copy Link", systemImage: "doc.on.doc")
            }
            .glassProminentButtonStyle()
        }
        .frame(width: 248)
        .padding(18)
        .glassBackground(in: .rect(cornerRadius: 28))
        .padding(20)
        .fixedSize()
    }
}
