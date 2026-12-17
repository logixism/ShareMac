import AppKit
import Carbon.HIToolbox
import SwiftUI

enum SettingsTab: Hashable {
    case general, capture, recording, upload, shortcuts
}

/// Which tab the settings window shows, so other parts of the app can send the user to one.
@MainActor
final class SettingsNavigation: ObservableObject {
    @Published var tab = SettingsTab.general
}

@MainActor
enum SettingsWindow {
    private static var window: NSWindow?
    private static let navigation = SettingsNavigation()

    /// Opens the settings; on `tab` when one is given, else where the user left them.
    static func show(_ tab: SettingsTab? = nil) {
        NSApp.activate()
        if let tab { navigation.tab = tab }
        if let window {
            window.makeKeyAndOrderFront(nil)
            return
        }
        let hosting = NSHostingController(rootView: SettingsView(navigation: navigation))
        // Fixed size: letting SwiftUI drive the window size (preferredContentSize) makes the
        // tabbed grouped forms fight AppKit's constraint pass until AppKit throws.
        hosting.sizingOptions = []
        let window = NSWindow(contentViewController: hosting)
        window.title = "ShareMac Settings"
        window.styleMask = [.titled, .closable, .miniaturizable]
        window.setContentSize(SettingsView.size)
        window.isReleasedWhenClosed = false
        window.center()
        window.makeKeyAndOrderFront(nil)
        self.window = window
    }
}

struct SettingsView: View {
    static let size = CGSize(width: 540, height: 560)
    @ObservedObject var navigation: SettingsNavigation

    var body: some View {
        TabView(selection: $navigation.tab) {
            Tab("General", systemImage: "gearshape", value: SettingsTab.general) { GeneralSettings() }
            Tab("Capture", systemImage: "camera.viewfinder", value: SettingsTab.capture) { CaptureSettings() }
            Tab("Recording", systemImage: "record.circle", value: SettingsTab.recording) { RecordingSettings() }
            Tab("Upload", systemImage: "arrow.up.circle", value: SettingsTab.upload) { UploadSettings() }
            Tab("Shortcuts", systemImage: "keyboard", value: SettingsTab.shortcuts) { ShortcutSettings() }
        }
        .padding(.top, 8)
        .frame(width: Self.size.width, height: Self.size.height)
    }
}

private struct GeneralSettings: View {
    @ObservedObject private var prefs = Preferences.shared
    @ObservedObject private var updater = Updater.shared

    var body: some View {
        Form {
            Section {
                CaptureTasksEditor(tasks: $prefs.tasks)
            } header: {
                Text("After capture")
            } footer: {
                Text("These are the default tasks. A shortcut can have its own: see the Shortcuts tab.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Text recognition") {
                Toggle("Show recognized text in a window", isOn: $prefs.ocrShowWindow)
                Toggle("Make text in captures searchable in history", isOn: $prefs.historyIndexText)
            }
            Section("Files") {
                LabeledContent("Capture folder") {
                    HStack {
                        Text((prefs.saveFolderPath as NSString).abbreviatingWithTildeInPath)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .foregroundStyle(.secondary)
                        Button("Choose…") { chooseFolder() }
                    }
                }
                PatternField(title: "Subfolder", text: $prefs.subfolderPattern, prompt: "None")
                PatternField(title: "File name", text: $prefs.fileNamePattern, prompt: NamePattern.defaultFileName)
                Text(namePreview)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .help("What a capture of a Safari window would be called")
                Picker("Image format", selection: $prefs.imageFormat) {
                    ForEach(ImageFormat.allCases) { Text($0.title).tag($0) }
                }
                if prefs.imageFormat != .png {
                    LabeledContent("Quality") {
                        Slider(value: $prefs.jpegQuality, in: 0.4...1) { Text("Quality") }
                            .labelsHidden()
                    }
                }
            }
            Section {
                Toggle("Launch ShareMac at login", isOn: $prefs.launchAtLogin)
            }
            Section("Updates") {
                Toggle("Check for updates automatically", isOn: $updater.automaticallyChecks)
                Toggle("Download and install updates automatically", isOn: $updater.automaticallyInstalls)
                    .disabled(!updater.automaticallyChecks)
                LabeledContent("Version \(Updater.currentVersion)") {
                    Button("Check for Updates…") { updater.checkForUpdates() }
                        .disabled(!updater.canCheckForUpdates)
                }
            }
        }
        .formStyle(.grouped)
    }

    /// Path below the capture folder that the current patterns give an example capture.
    private var namePreview: String {
        let values = NamePattern.Values(context: CaptureContext(appName: "Safari", windowTitle: "Apple"),
                                        pixelSize: CGSize(width: 1920, height: 1080), index: prefs.nameIndex)
        let name = "\(NamePattern.fileName(prefs.fileNamePattern, values)).\(prefs.imageFormat.fileExtension)"
        return (NamePattern.folders(prefs.subfolderPattern, values) + [name]).joined(separator: "/")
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

/// Text field for a name pattern, with a menu that lists the codes and inserts them.
struct PatternField: View {
    let title: String
    @Binding var text: String
    let prompt: String

    var body: some View {
        LabeledContent(title) {
            HStack(spacing: 6) {
                TextField(title, text: $text, prompt: Text(prompt))
                    .labelsHidden()
                Menu {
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
        }
    }
}

private struct CaptureSettings: View {
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            Section("Region capture") {
                Toggle("Show magnifier", isOn: $prefs.showMagnifier)
                Toggle("Show crosshair", isOn: $prefs.showCrosshair)
                Toggle(isOn: $prefs.showCursor) {
                    Text("Include mouse pointer")
                    Text("Added as an annotation you can move or delete (M adds one anywhere)")
                }
            }
            Section("Window capture") {
                Toggle("Include window shadow", isOn: $prefs.windowShadow)
            }
            Section {
                Picker("Wait before a screenshot", selection: $prefs.captureDelay) {
                    ForEach(CaptureDelay.choices, id: \.self) { Text(CaptureDelay.title($0)).tag($0) }
                }
                Toggle("Turn the delay off after one capture", isOn: $prefs.captureDelayOnce)
            } header: {
                Text("Delay")
            } footer: {
                Text("Applies to region, window, full-screen, active-window and last-region captures, from the menu or a shortcut.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Annotator keys") {
                Text(AnnotationTool.allCases.map { "\(String($0.key).uppercased()) \($0.title)" }.joined(separator: " · "))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Text("↩ Done · ⌘C Copy · ⌘S Save As · ⌘Z Undo · ⌫ Delete · Space Full screen · Right-click Reselect · Esc Cancel")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

private struct RecordingSettings: View {
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            Section("Output") {
                Picker("Format", selection: $prefs.recordingFormat) {
                    ForEach(RecordingFormat.allCases) { Text($0.title).tag($0) }
                }
                .pickerStyle(.segmented)
                Picker("Frame rate", selection: $prefs.recordingFPS) {
                    ForEach([15, 24, 30, 60], id: \.self) { Text("\($0) fps").tag($0) }
                }
            }
            Section("Content") {
                Toggle("Show mouse pointer", isOn: $prefs.recordCursor)
                Toggle("Record system audio", isOn: $prefs.recordSystemAudio)
                    .disabled(prefs.recordingFormat == .gif)
                Toggle("Record microphone", isOn: $prefs.recordMicrophone)
                    .disabled(prefs.recordingFormat == .gif)
            }
        }
        .formStyle(.grouped)
    }
}

/// The rows that edit a set of after-capture tasks: the defaults, or the set of one workflow.
struct CaptureTasksEditor: View {
    @Binding var tasks: CaptureTasks
    /// A recording has no image and is always saved, so the tasks that are about those are left out.
    var forRecording = false
    @ObservedObject private var destinations = UploadDestinations.shared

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
            Text(destinations.canUpload ? "The link is copied when it is ready" : "Choose a destination in the Upload tab first")
        }
        Toggle("Show floating preview", isOn: $tasks.showPreview)
        if !forRecording {
            Toggle(isOn: $tasks.openInEditor) {
                Text("Open in editor")
                Text("For captures that skip the annotation overlay. The other tasks run when you press Done.")
            }
            Toggle("Pin to screen", isOn: $tasks.pin)
            Toggle(isOn: $tasks.recognizeText) {
                Text("Recognize text")
                Text("Copies the text it finds")
            }
        }
        Group {
            Toggle("Show in Finder", isOn: $tasks.showInFinder)
            Toggle(isOn: $tasks.runScript) {
                Text("Run a script")
                Text("A shell command, run before the upload. \"$1\" is the file.")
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
                Text("Once it is uploaded, or right after the other tasks when nothing is uploaded")
            }
        }
        .disabled(!forRecording && !tasks.save)
        Toggle("Play capture sound", isOn: $tasks.playSound)
    }

    /// For a recording "the image" already means its file, so the picker shows it as that.
    private var clipboard: Binding<CaptureTasks.ClipboardContent> {
        Binding(get: { forRecording && tasks.clipboard == .image ? .file : tasks.clipboard }, set: { tasks.clipboard = $0 })
    }
}

private struct ShortcutSettings: View {
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            Section {
                ForEach(prefs.workflows) { workflow in
                    WorkflowRow(workflow: binding(for: workflow))
                }
            } footer: {
                Text("Shortcuts work system-wide. Click a shortcut, then press the new key combination. ⌫ clears it, Esc cancels. "
                     + "The slider button gives a shortcut its own after-capture tasks.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section {
                LabeledContent {
                    Menu("Add") {
                        ForEach(HotkeyAction.allCases.filter(\.hasTasks)) { action in
                            Button(action.title) { add(action) }
                        }
                    }
                    .fixedSize()
                } label: {
                    Text("Another workflow")
                    Text("A second shortcut for an action, with tasks of its own: say, a region capture that uploads")
                }
                Button("Restore Default Shortcuts") { prefs.restoreDefaultShortcuts() }
            }
        }
        .formStyle(.grouped)
    }

    /// Bound by id, not by position, so a row survives the list changing under it.
    private func binding(for workflow: Workflow) -> Binding<Workflow> {
        Binding(get: { prefs.workflows.first { $0.id == workflow.id } ?? workflow },
                set: { updated in
                    guard let index = prefs.workflows.firstIndex(where: { $0.id == workflow.id }) else { return }
                    prefs.workflows[index] = updated
                })
    }

    private func add(_ action: HotkeyAction) {
        let count = prefs.workflows.filter { $0.action == action }.count
        prefs.workflows.append(Workflow(action: action, tasks: prefs.tasks, name: "\(action.title) \(count + 1)"))
    }
}

/// One workflow: its shortcut, a button for its tasks and, for the user's own, a way to remove it.
private struct WorkflowRow: View {
    @Binding var workflow: Workflow
    @ViewState private var editing = false

    var body: some View {
        LabeledContent {
            HStack(spacing: 6) {
                if workflow.action.hasTasks {
                    Button { editing = true } label: {
                        Image(systemName: "slider.horizontal.3")
                            .foregroundStyle(workflow.tasks == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.tint))
                    }
                    .buttonStyle(.borderless)
                    .help(workflow.tasks == nil ? "Uses the default after-capture tasks" : "Has its own after-capture tasks")
                    .popover(isPresented: $editing, arrowEdge: .trailing) { WorkflowEditor(workflow: $workflow) }
                }
                ShortcutRecorder(shortcut: Binding(
                    get: { workflow.shortcut },
                    set: { Preferences.shared.setShortcut($0, for: workflow.id) }
                ))
                if !workflow.isBuiltIn {
                    Button { Preferences.shared.workflows.removeAll { $0.id == workflow.id } } label: {
                        Image(systemName: "minus.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("Remove this workflow")
                }
            }
        } label: {
            Label {
                Text(workflow.title)
                if workflow.tasks != nil { Text("Own tasks") }
            } icon: {
                Image(systemName: workflow.action.symbol)
            }
        }
    }
}

/// Popover that names a workflow and chooses between the default tasks and a set of its own.
private struct WorkflowEditor: View {
    @Binding var workflow: Workflow
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            if !workflow.isBuiltIn {
                TextField("Name", text: Binding(get: { workflow.name ?? "" }, set: { workflow.name = $0 }),
                          prompt: Text(workflow.action.title))
            }
            Section {
                // Its own set starts as a copy of the defaults.
                Toggle("Use the default tasks", isOn: Binding(get: { workflow.tasks == nil },
                                                              set: { workflow.tasks = $0 ? nil : prefs.tasks }))
            }
            if workflow.tasks != nil {
                Section("After capture") {
                    CaptureTasksEditor(tasks: Binding(get: { workflow.tasks ?? prefs.tasks }, set: { workflow.tasks = $0 }),
                                       forRecording: workflow.action == .recordScreen)
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 420, height: workflow.tasks == nil ? 150 : 520)
    }
}

/// Click-to-record global shortcut field.
struct ShortcutRecorder: View {
    @Binding var shortcut: Shortcut?
    @ViewState private var recording = false
    @ViewState private var monitor: Any?

    var body: some View {
        HStack(spacing: 6) {
            Button { recording ? stop() : start() } label: {
                Text(recording ? "Press keys…" : (shortcut?.displayString ?? "Not Set"))
                    .font(.system(size: 12, weight: .medium, design: .rounded))
                    .foregroundStyle(recording ? AnyShapeStyle(.tint) : AnyShapeStyle(.primary))
                    .frame(minWidth: 96)
            }
            .glassButtonStyle()
            if shortcut != nil, !recording {
                Button { shortcut = nil } label: { Image(systemName: "xmark") }
                    .glassButtonStyle()
                    .buttonBorderShape(.circle)
                    .controlSize(.small)
                    .help("Clear shortcut")
            }
        }
        .onDisappear { stop() }
    }

    private func start() {
        recording = true
        HotkeyCenter.shared.setSuspended(true)
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            let code = Int(event.keyCode)
            let mods = event.modifierFlags.intersection(Shortcut.relevant)
            if code == kVK_Escape, mods.isEmpty {
                stop()
            } else if (code == kVK_Delete || code == kVK_ForwardDelete), mods.isEmpty {
                shortcut = nil
                stop()
            } else if mods.isEmpty, !Shortcut.isFunctionKey(code) {
                NSSound.beep()
            } else {
                shortcut = Shortcut(keyCode: code, modifiers: mods)
                stop()
            }
            return nil
        }
    }

    private func stop() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        guard recording else { return }
        recording = false
        HotkeyCenter.shared.setSuspended(false)
    }
}
