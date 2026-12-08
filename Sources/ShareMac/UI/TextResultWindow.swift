import AppKit
import SwiftUI

/// Glass panel showing OCR output (and any QR/barcode payloads), already copied to the clipboard.
@MainActor
enum TextResultWindow {
    private static var panels: [GlassPanel] = []

    static func show(_ result: RecognitionResult) {
        var panelRef: GlassPanel?
        let view = TextResultView(result: result) {
            guard let p = panelRef else { return }
            p.fadeOut { panels.removeAll { $0 === p } }
        }
        let panel = GlassPanel(rootView: view, allowsKey: true)
        panelRef = panel
        panel.onEscape = { panel.fadeOut { panels.removeAll { $0 === panel } } }
        let screen = NSScreen.withMouse ?? NSScreen.screens[0]
        let v = screen.visibleFrame
        panel.setFrameOrigin(CGPoint(x: v.midX - panel.frame.width / 2, y: v.midY - panel.frame.height / 2))
        panels.append(panel)
        NSApp.activate()
        panel.fadeIn()
        panel.makeKey()
    }
}

private struct TextResultView: View {
    @ViewState var text: String
    let codes: [String]
    let close: () -> Void
    @ViewState private var copied = false

    init(result: RecognitionResult, close: @escaping () -> Void) {
        _text = State(initialValue: result.text)
        codes = result.codes
        self.close = close
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label("Recognized Text", systemImage: "text.viewfinder")
                    .font(.headline)
                Spacer()
                Button(action: close) {
                    Image(systemName: "xmark").frame(width: 16, height: 16)
                }
                .glassButtonStyle()
                .buttonBorderShape(.circle)
                .keyboardShortcut(.cancelAction)
            }

            if !text.isEmpty {
                TextEditor(text: $text)
                    .font(.system(size: 13))
                    .scrollContentBackground(.hidden)
                    .padding(8)
                    .background(.background.opacity(0.35), in: .rect(cornerRadius: 12))
                    .frame(width: 460, height: 240)
            }

            if !codes.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    Label("QR & Barcodes", systemImage: "qrcode")
                        .font(.subheadline.weight(.semibold))
                    ForEach(codes, id: \.self) { code in
                        HStack {
                            Text(code)
                                .font(.system(size: 12, design: .monospaced))
                                .lineLimit(2)
                                .textSelection(.enabled)
                            Spacer()
                            if let url = URL(string: code), url.scheme?.hasPrefix("http") == true {
                                Button("Open") { NSWorkspace.shared.open(url) }
                                    .glassButtonStyle()
                                    .controlSize(.small)
                            }
                            Button("Copy") { Clipboard.copy(code) }
                                .glassButtonStyle()
                                .controlSize(.small)
                        }
                    }
                }
                .frame(width: 460, alignment: .leading)
            }

            HStack {
                Text(copied ? "Copied" : "Copied to clipboard automatically")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    Clipboard.copy(text.isEmpty ? codes.joined(separator: "\n") : text)
                    copied = true
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                }
                .glassProminentButtonStyle()
                .keyboardShortcut(.return, modifiers: .command)
            }
        }
        .padding(18)
        .glassBackground(in: .rect(cornerRadius: 28))
        .padding(20)
        .fixedSize()
    }
}
