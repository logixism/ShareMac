import AppKit
import SwiftUI

/// Shared state between the annotation canvas and its glass toolbar.
@MainActor
final class AnnotatorModel: ObservableObject {
    static let palette: [NSColor] = [
        NSColor(srgbRed: 1.00, green: 0.23, blue: 0.19, alpha: 1),
        NSColor(srgbRed: 1.00, green: 0.58, blue: 0.00, alpha: 1),
        NSColor(srgbRed: 1.00, green: 0.80, blue: 0.00, alpha: 1),
        NSColor(srgbRed: 0.20, green: 0.78, blue: 0.35, alpha: 1),
        NSColor(srgbRed: 0.00, green: 0.48, blue: 1.00, alpha: 1),
        NSColor(srgbRed: 0.69, green: 0.32, blue: 0.87, alpha: 1),
        NSColor(srgbRed: 1.00, green: 0.18, blue: 0.57, alpha: 1),
        .white,
        .black,
    ]

    @Published var tool: AnnotationTool {
        didSet {
            UserDefaults.standard.set(tool.rawValue, forKey: "annotator.tool")
            if tool != .select { selectedID = nil }
            if tool.usesFill { filled = Self.storedFill(for: tool) }
        }
    }
    @Published var color: NSColor {
        didSet {
            UserDefaults.standard.set(Self.palette.firstIndex(of: color) ?? 0, forKey: "annotator.color")
            updateSelected { if $0.tool.usesPalette { $0.color = color } }
        }
    }
    @Published var size: CGFloat {
        didSet {
            UserDefaults.standard.set(Double(size), forKey: "annotator.size")
            updateSelected { $0.size = size }
        }
    }
    /// Fill state of the current tool (remembered per tool) or of the selected annotation.
    @Published var filled: Bool {
        didSet {
            if tool.usesFill { UserDefaults.standard.set(filled, forKey: Self.fillKey(tool)) }
            updateSelected { if $0.tool.usesFill { $0.filled = filled } }
        }
    }
    /// Text styling for new text, or of the selected text annotation.
    @Published var textStyle: TextStyle {
        didSet {
            UserDefaults.standard.set(try? JSONEncoder().encode(textStyle), forKey: "annotator.textStyle")
            updateSelected { if $0.tool == .text { $0.textStyle = textStyle } }
        }
    }
    /// True while the size slider is being dragged (and briefly after), so the canvas previews the size.
    @Published private(set) var isPreviewingSize = false

    @Published private(set) var annotations: [Annotation] = []
    @Published var selectedID: UUID? {
        didSet {
            guard let a = selected else { return }
            // Reflect the selected shape's style in the toolbar without recording an undo step.
            suppressStyleUpdates = true
            if a.tool.usesPalette, color != a.color { color = a.color }
            if size != a.size { size = a.size }
            if filled != a.filled { filled = a.filled }
            if a.tool == .text, textStyle != a.textStyle { textStyle = a.textStyle }
            suppressStyleUpdates = false
        }
    }
    @Published private(set) var canUndo = false
    @Published private(set) var canRedo = false

    /// Receives toolbar actions (copy, save, pin…).
    var actionHandler: ((AnnotatorAction) -> Void)?
    /// Re-renders pixelate/blur content after a change of position or strength.
    var effectRefresher: ((inout Annotation) -> Void)?

    private var undoStack: [[Annotation]] = [] { didSet { canUndo = !undoStack.isEmpty } }
    private var redoStack: [[Annotation]] = [] { didSet { canRedo = !redoStack.isEmpty } }
    private var suppressStyleUpdates = false
    private var lastStyleEdit: (id: UUID, date: Date)?
    private var sizePreviewHide: Task<Void, Never>?

    init() {
        let d = UserDefaults.standard
        let initialTool = AnnotationTool(rawValue: d.string(forKey: "annotator.tool") ?? "") ?? .arrow
        tool = initialTool
        let colorIndex = d.object(forKey: "annotator.color") as? Int ?? 0
        color = Self.palette[min(max(0, colorIndex), Self.palette.count - 1)]
        let storedSize = d.double(forKey: "annotator.size")
        size = storedSize > 0 ? CGFloat(storedSize) : 4
        filled = initialTool.usesFill ? Self.storedFill(for: initialTool) : false
        textStyle = d.data(forKey: "annotator.textStyle").flatMap { try? JSONDecoder().decode(TextStyle.self, from: $0) } ?? TextStyle()
    }

    private static func fillKey(_ tool: AnnotationTool) -> String { "annotator.filled.\(tool.rawValue)" }

    /// Arrows default to a solid head; shapes and text default to outline / no background.
    private static func storedFill(for tool: AnnotationTool) -> Bool {
        UserDefaults.standard.object(forKey: fillKey(tool)) as? Bool ?? (tool == .arrow)
    }

    var selected: Annotation? { annotations.first { $0.id == selectedID } }

    /// The tool the toolbar's style options (fill, text styling) apply to: the selected annotation's, else the active one.
    var fillTarget: AnnotationTool { selected?.tool ?? tool }

    /// Remembered fill state for new shapes of `tool`.
    func prefersFill(_ tool: AnnotationTool) -> Bool { tool.usesFill && Self.storedFill(for: tool) }

    /// Makes `tool` current and flips its remembered fill (double-click on its toolbar icon).
    func toggleFill(of tool: AnnotationTool) {
        guard tool.usesFill else { return }
        self.tool = tool
        filled.toggle()
    }

    /// Called by the size slider when a drag starts or ends; the preview lingers a moment so a single click shows it.
    func setSizeEditing(_ editing: Bool) {
        sizePreviewHide?.cancel()
        if editing {
            isPreviewingSize = true
            return
        }
        sizePreviewHide = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(700))
            guard !Task.isCancelled else { return }
            self?.isPreviewingSize = false
        }
    }

    var nextCounterNumber: Int { (annotations.filter { $0.tool == .counter }.map(\.number).max() ?? 0) + 1 }

    func add(_ a: Annotation) {
        checkpoint()
        annotations.append(a)
    }

    /// Adds part of the starting state (the captured mouse pointer) without an undo step.
    func seed(_ a: Annotation) {
        annotations.append(a)
    }

    /// Drops every annotation and the undo history (a new region is being picked).
    func reset() {
        selectedID = nil
        annotations.removeAll()
        undoStack.removeAll()
        redoStack.removeAll()
    }

    func deleteSelected() {
        guard let id = selectedID else { return }
        checkpoint()
        annotations.removeAll { $0.id == id }
        selectedID = nil
    }

    /// Records the current state for undo; call once before a group of `mutate` calls.
    func checkpoint() {
        undoStack.append(annotations)
        if undoStack.count > 200 { undoStack.removeFirst() }
        redoStack.removeAll()
    }

    /// Mutates an annotation without recording undo (use after `checkpoint`).
    func mutate(_ id: UUID, _ change: (inout Annotation) -> Void) {
        guard let i = annotations.firstIndex(where: { $0.id == id }) else { return }
        change(&annotations[i])
    }

    func hit(_ p: CGPoint) -> Annotation? { annotations.last { $0.hitTest(p) } }

    func undo() {
        guard let previous = undoStack.popLast() else { return }
        redoStack.append(annotations)
        annotations = previous
        if selected == nil { selectedID = nil }
    }

    func redo() {
        guard let next = redoStack.popLast() else { return }
        undoStack.append(annotations)
        annotations = next
    }

    func perform(_ action: AnnotatorAction) { actionHandler?(action) }

    private func updateSelected(_ change: (inout Annotation) -> Void) {
        guard !suppressStyleUpdates, let id = selectedID else { return }
        // Dragging the size slider sends many updates; keep them in one undo step.
        let now = Date()
        if lastStyleEdit?.id != id || now.timeIntervalSince(lastStyleEdit!.date) > 0.6 { checkpoint() }
        lastStyleEdit = (id, now)
        mutate(id) { a in
            change(&a)
            if a.tool.isEffect { effectRefresher?(&a) }
        }
    }
}
