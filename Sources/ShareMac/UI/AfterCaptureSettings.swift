import AppKit
import SwiftUI

/// Settings › After Capture: the default tasks, and how saved files are named and encoded.
struct AfterCaptureSettings: View {
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            Section {
                CaptureTasksEditor(tasks: $prefs.tasks)
            }
            Section("Saved files") {
                LabeledContent("Folder") {
                    HStack {
                        Text((prefs.saveFolderPath as NSString).abbreviatingWithTildeInPath)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .foregroundStyle(.secondary)
                        Button("Choose…") { chooseFolder() }
                    }
                }
                PatternField(title: "Name", text: $prefs.fileNamePattern, prompt: NamePattern.defaultFileName,
                             detail: nameExample, allowsFolders: true)
                Picker("Format", selection: $prefs.imageFormat) {
                    ForEach(ImageFormat.allCases) { Text($0.title).tag($0) }
                }
                if prefs.imageFormat != .png {
                    LabeledContent("Quality") {
                        Slider(value: $prefs.jpegQuality, in: 0.4...1) { Text("Quality") }
                            .labelsHidden()
                    }
                }
            }
        }
        .formStyle(.grouped)
    }

    /// What the name pattern gives a capture of a Safari window, as a path below the capture folder.
    private var nameExample: String {
        let values = NamePattern.Values(context: CaptureContext(appName: "Safari", windowTitle: "Apple"),
                                        pixelSize: CGSize(width: 1920, height: 1080), index: prefs.nameIndex)
        let path = NamePattern.path(prefs.fileNamePattern, values)
        return (path.folders + ["\(path.name).\(prefs.imageFormat.fileExtension)"]).joined(separator: "/")
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = prefs.saveFolder
        if panel.runModal() == .OK, let url = panel.url { prefs.saveFolderPath = url.path }
    }
}

/// The rows that edit a set of after-capture tasks: the defaults, or the set of one workflow.
/// The everyday tasks are always there; the rest sit behind "More tasks".
struct CaptureTasksEditor: View {
    @Binding private var tasks: CaptureTasks
    /// A recording has no image and is always saved, so the tasks that are about those are left out.
    private let forRecording: Bool
    @ObservedObject private var destinations = UploadDestinations.shared
    @ViewState private var showsMore: Bool

    init(tasks: Binding<CaptureTasks>, forRecording: Bool = false) {
        _tasks = tasks
        self.forRecording = forRecording
        // Open when one of them is in use, so nothing that runs is out of sight.
        _showsMore = ViewState(initialValue: !Self.extras(of: tasks.wrappedValue, forRecording: forRecording).isEmpty)
    }

    var body: some View {
        Picker(selection: clipboard) {
            ForEach(CaptureTasks.ClipboardContent.allCases.filter { !forRecording || $0 != .image }) { content in
                Text(content.title).tag(content)
            }
        } label: {
            Text("Copy to clipboard")
            if !forRecording, !tasks.save, tasks.clipboard.needsFile { Text("Needs Save to capture folder") }
        }
        if !forRecording {
            Toggle("Save to capture folder", isOn: $tasks.save)
        }
        Toggle(isOn: $tasks.upload) {
            Text("Upload")
            if !destinations.canUpload { Text("Add a destination in the Upload tab first") }
        }
        Toggle("Show floating preview", isOn: $tasks.showPreview)
        Toggle("Play sound", isOn: $tasks.playSound)
        Button { showsMore.toggle() } label: {
            let extras = Self.extras(of: tasks, forRecording: forRecording)
            LabeledContent("More tasks") {
                HStack(spacing: 6) {
                    Text(extras.isEmpty ? "None" : extras.joined(separator: ", "))
                    Image(systemName: "chevron.right")
                        .font(.caption.weight(.semibold))
                        .rotationEffect(.degrees(showsMore ? 90 : 0))
                }
                .foregroundStyle(.secondary)
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        if showsMore {
            if !forRecording {
                Toggle(isOn: $tasks.openInEditor) {
                    Text("Open in editor")
                    Text("The other tasks wait until you press Done")
                }
                Toggle("Pin to screen", isOn: $tasks.pin)
                Toggle("Recognize text", isOn: $tasks.recognizeText)
            }
            Group {
                Toggle("Show in Finder", isOn: $tasks.showInFinder)
                Toggle(isOn: $tasks.runScript) {
                    Text("Run a script")
                    Text("Before the upload; \"$1\" is the file")
                }
                if tasks.runScript {
                    LabeledContent("Command") {
                        TextField("Command", text: $tasks.script, prompt: Text("pngquant --force --ext .png \"$1\""))
                            .labelsHidden()
                            .font(.system(.body, design: .monospaced))
                            .autocorrectionDisabled()
                    }
                }
                Toggle(isOn: $tasks.deleteFile) {
                    Text("Delete the file afterwards")
                    Text("After the upload, when there is one")
                }
            }
            .disabled(!forRecording && !tasks.save)
        }
    }

    /// For a recording "the image" already means its file, so the picker shows it as that.
    private var clipboard: Binding<CaptureTasks.ClipboardContent> {
        Binding(get: { forRecording && tasks.clipboard == .image ? .file : tasks.clipboard }, set: { tasks.clipboard = $0 })
    }

    /// Short names of the tasks behind "More tasks" that will run.
    private static func extras(of tasks: CaptureTasks, forRecording: Bool) -> [String] {
        var names: [String] = []
        if !forRecording {
            if tasks.openInEditor { names.append("Editor") }
            if tasks.pin { names.append("Pin") }
            if tasks.recognizeText { names.append("Text") }
        }
        if forRecording || tasks.save {
            if tasks.showInFinder { names.append("Finder") }
            if tasks.scriptCommand != nil { names.append("Script") }
            if tasks.deleteFile { names.append("Delete") }
        }
        return names
    }
}

/// Text field for a name pattern, with a menu that lists the codes and inserts them.
struct PatternField: View {
    let title: String
    @Binding var text: String
    let prompt: String
    /// Shown under the title: an example of what the pattern gives.
    var detail: String?
    /// The pattern may name subfolders, so the menu offers the slash too.
    var allowsFolders = false

    var body: some View {
        LabeledContent {
            HStack(spacing: 6) {
                TextField(title, text: $text, prompt: Text(prompt))
                    .labelsHidden()
                    .autocorrectionDisabled()
                Menu {
                    if allowsFolders {
                        Button("/   Subfolder") { text += "/" }
                        Divider()
                    }
                    ForEach(NamePattern.tokens) { token in
                        Button("\(token.code)   \(token.help)") { text += token.code }
                    }
                } label: {
                    Image(systemName: "plus.circle")
                }
                .menuStyle(.borderlessButton)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("Insert a code such as the date or the window title")
            }
        } label: {
            Text(title)
            if let detail {
                Text(detail)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
        }
    }
}
