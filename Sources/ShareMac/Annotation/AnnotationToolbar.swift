import SwiftUI

/// Liquid Glass toolbar shown next to the selection while annotating.
struct AnnotationToolbar: View {
    @ObservedObject var model: AnnotatorModel
    /// Called when the toolbar's size changes (text options appear or disappear).
    var onResize: () -> Void = {}

    var body: some View {
        GlassContainer(spacing: 10) {
            VStack(alignment: .center, spacing: 8) {
                HStack(spacing: 8) {
                    toolsGroup
                    historyGroup
                }
                HStack(spacing: 8) {
                    styleGroup
                    if model.fillTarget == .text { textGroup }
                    actionsGroup
                    doneButton
                }
            }
        }
        .padding(14)  // room for the glass shadow
        .fixedSize()
        .onGeometryChange(for: CGSize.self, of: { $0.size }) { _ in onResize() }
    }

    private var toolsGroup: some View {
        HStack(spacing: 2) {
            ForEach(AnnotationTool.allCases) { tool in
                ToolbarIconButton(icon: icon(for: tool), help: help(for: tool), isSelected: model.tool == tool) {
                    // The second click of a double-click lands here with clickCount 2; the first already picked the tool.
                    if tool.usesFill, NSApp.currentEvent?.clickCount == 2 { model.toggleFill(of: tool) } else { model.tool = tool }
                }
            }
        }
        .padding(5)
        .glassBackground(in: .capsule, interactive: true)
    }

    /// Fill-capable tools show their remembered fill state in the icon.
    private func icon(for tool: AnnotationTool) -> Image {
        let filled = model.prefersFill(tool)
        return switch tool {
        case .rectangle: Image(systemName: filled ? "rectangle.fill" : "rectangle")
        case .ellipse: Image(systemName: filled ? "circle.fill" : "circle")
        case .text: Image(systemName: filled ? "a.square.fill" : "a.square")
        case .arrow: Image(nsImage: filled ? ArrowIcon.solid : ArrowIcon.open)
        default: Image(systemName: tool.symbol)
        }
    }

    private func help(for tool: AnnotationTool) -> String {
        let base = "\(tool.title) (\(String(tool.key).uppercased()))"
        return switch tool {
        case .select: "\(base) · drag the handles of a selected shape to resize it"
        case .rectangle, .ellipse: "\(base) · double-click or F to fill"
        case .arrow: "\(base) · double-click or F for a solid/open head"
        case .text: "\(base) · double-click or F for a background"
        default: base
        }
    }

    private var historyGroup: some View {
        HStack(spacing: 2) {
            ToolbarIconButton(symbol: "arrow.uturn.backward", help: "Undo (⌘Z)") { model.undo() }
                .disabled(!model.canUndo)
            ToolbarIconButton(symbol: "arrow.uturn.forward", help: "Redo (⇧⌘Z)") { model.redo() }
                .disabled(!model.canRedo)
            ToolbarIconButton(symbol: "trash", help: "Delete Selected (⌫)") { model.deleteSelected() }
                .disabled(model.selectedID == nil)
        }
        .padding(5)
        .glassBackground(in: .capsule, interactive: true)
    }

    private var styleGroup: some View {
        HStack(spacing: 6) {
            ForEach(Array(AnnotatorModel.palette.enumerated()), id: \.offset) { _, color in
                ColorSwatch(color: color, isSelected: model.color == color) { model.color = color }
            }
            Divider().frame(height: 18).padding(.horizontal, 2)
            Image(systemName: "lineweight")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.secondary)
            Slider(value: $model.size, in: 1...20, onEditingChanged: { model.setSizeEditing($0) })
                .controlSize(.small)
                .frame(width: 90)
                .help("Size: \(Int(model.size))")
        }
        .padding(.vertical, 5)
        .padding(.horizontal, 10)
        .glassBackground(in: .capsule, interactive: true)
    }

    /// Shown only while the Text tool is active or a text annotation is selected.
    private var textGroup: some View {
        HStack(spacing: 2) {
            Menu {
                Picker("Font", selection: $model.textStyle.typeface) {
                    ForEach(TextStyle.Typeface.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.inline)
            } label: {
                Text("Aa")
                    .font(.system(size: 14, weight: .semibold, design: model.textStyle.typeface.swiftUIDesign))
                    .frame(width: 30, height: 30)
                    .contentShape(.circle)
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Font: \(model.textStyle.typeface.title)")
            ToolbarIconButton(icon: Image(nsImage: TextOutlineIcon.image), help: "Text Outline",
                              isSelected: model.textStyle.outline) { model.textStyle.outline.toggle() }
            ToolbarIconButton(symbol: "shadow", help: "Text Shadow",
                              isSelected: model.textStyle.shadow) { model.textStyle.shadow.toggle() }
        }
        .padding(5)
        .glassBackground(in: .capsule, interactive: true)
    }

    private var actionsGroup: some View {
        HStack(spacing: 2) {
            ToolbarIconButton(symbol: "pin", help: "Pin to Screen") { model.perform(.pin) }
            ToolbarIconButton(symbol: "text.viewfinder", help: "Recognize Text") { model.perform(.ocr) }
            ToolbarIconButton(symbol: "doc.on.doc", help: "Copy (⌘C)") { model.perform(.copy) }
            ToolbarIconButton(symbol: "square.and.arrow.down", help: "Save As… (⌘S)") { model.perform(.saveAs) }
            ToolbarIconButton(symbol: "xmark", help: "Cancel (Esc)") { model.perform(.cancel) }
        }
        .padding(5)
        .glassBackground(in: .capsule, interactive: true)
    }

    private var doneButton: some View {
        Button { model.perform(.done) } label: {
            Image(systemName: "checkmark")
                .font(.system(size: 15, weight: .bold))
                .frame(width: 30, height: 30)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .foregroundStyle(.white)
        .padding(5)
        .glassBackground(in: .circle, tint: .accentColor, interactive: true)
        .help("Done – run after-capture tasks (↩)")
    }
}

struct ToolbarIconButton: View {
    let icon: Image
    let help: String
    var isSelected = false
    let action: () -> Void
    @ViewState private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    init(icon: Image, help: String, isSelected: Bool = false, action: @escaping () -> Void) {
        self.icon = icon
        self.help = help
        self.isSelected = isSelected
        self.action = action
    }

    init(symbol: String, help: String, isSelected: Bool = false, action: @escaping () -> Void) {
        self.init(icon: Image(systemName: symbol), help: help, isSelected: isSelected, action: action)
    }

    var body: some View {
        Button(action: action) {
            icon
                .font(.system(size: 14, weight: .medium))
                .frame(width: 30, height: 30)
                .foregroundStyle(isSelected ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                .background {
                    Circle()
                        .fill(isSelected ? AnyShapeStyle(Color.accentColor) :
                              AnyShapeStyle(Color.primary.opacity(hovering && isEnabled ? 0.12 : 0)))
                }
                .contentShape(.circle)
                .opacity(isEnabled ? 1 : 0.35)
        }
        .buttonStyle(.plain)
        .focusable(false)
        .onHover { hovering = $0 }
        .help(help)
        .animation(.snappy(duration: 0.18), value: isSelected)
        .animation(.easeOut(duration: 0.12), value: hovering)
    }
}

private struct ColorSwatch: View {
    let color: NSColor
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Circle()
                .fill(Color(nsColor: color))
                .frame(width: 18, height: 18)
                .overlay(Circle().strokeBorder(.primary.opacity(0.25), lineWidth: 0.5))
                .padding(3)
                .overlay(Circle().strokeBorder(Color.primary.opacity(isSelected ? 0.9 : 0), lineWidth: 2))
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .focusable(false)
        .help(color.hexString)
    }
}

/// Arrow tool icons drawn by the annotation renderer itself, so they match the arrow on the canvas.
@MainActor
private enum ArrowIcon {
    static let solid = make(filled: true)
    static let open = make(filled: false)

    private static func make(filled: Bool) -> NSImage {
        let image = NSImage(size: NSSize(width: 16, height: 16), flipped: true) { _ in
            guard let ctx = NSGraphicsContext.current?.cgContext else { return false }
            // Draw at 2.5× so the head proportions match a real arrow, then scale down to icon size.
            ctx.scaleBy(x: 0.4, y: 0.4)
            ctx.setStrokeColor(NSColor.black.cgColor)
            ctx.setFillColor(NSColor.black.cgColor)
            ctx.setLineWidth(4)
            ctx.setLineCap(.round)
            ctx.setLineJoin(.round)
            AnnotationRenderer.drawArrow(from: CGPoint(x: 6, y: 34), to: CGPoint(x: 34, y: 6), width: 4, filled: filled, in: ctx)
            return true
        }
        image.isTemplate = true
        return image
    }
}

/// A hollow "A" for the text outline toggle.
@MainActor
private enum TextOutlineIcon {
    static let image: NSImage = {
        let image = NSImage(size: NSSize(width: 16, height: 16), flipped: false) { rect in
            let letter = NSAttributedString(string: "A", attributes: [
                .font: NSFont.systemFont(ofSize: 15, weight: .heavy),
                .strokeColor: NSColor.black,
                .strokeWidth: 8,  // positive: stroke only, percent of the font size
            ])
            let size = letter.size()
            letter.draw(at: NSPoint(x: (rect.width - size.width) / 2, y: (rect.height - size.height) / 2))
            return true
        }
        image.isTemplate = true
        return image
    }()
}

private extension TextStyle.Typeface {
    var swiftUIDesign: Font.Design {
        switch self {
        case .standard: .default
        case .rounded: .rounded
        case .serif: .serif
        case .mono: .monospaced
        }
    }
}
