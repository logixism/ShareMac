import SwiftUI

/// Liquid Glass toolbar shown next to the selection while annotating.
struct AnnotationToolbar: View {
    @ObservedObject var model: AnnotatorModel

    var body: some View {
        GlassContainer(spacing: 10) {
            VStack(alignment: .center, spacing: 8) {
                HStack(spacing: 8) {
                    toolsGroup
                    historyGroup
                }
                HStack(spacing: 8) {
                    styleGroup
                    actionsGroup
                    doneButton
                }
            }
        }
        .padding(14)  // room for the glass shadow
        .fixedSize()
    }

    private var toolsGroup: some View {
        HStack(spacing: 2) {
            ForEach(AnnotationTool.allCases) { tool in
                ToolbarIconButton(symbol: tool.symbol,
                                  help: "\(tool.title) (\(String(tool.key).uppercased()))",
                                  isSelected: model.tool == tool) {
                    model.tool = tool
                }
            }
        }
        .padding(5)
        .glassBackground(in: .capsule, interactive: true)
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
            Slider(value: $model.size, in: 1...20)
                .controlSize(.small)
                .frame(width: 90)
                .help("Size: \(Int(model.size))")
            ToolbarIconButton(symbol: model.filled ? "square.fill" : "square",
                              help: "Fill Shapes & Text Background",
                              isSelected: model.filled) { model.filled.toggle() }
        }
        .padding(.vertical, 5)
        .padding(.horizontal, 10)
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
    let symbol: String
    let help: String
    var isSelected = false
    let action: () -> Void
    @ViewState private var hovering = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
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
