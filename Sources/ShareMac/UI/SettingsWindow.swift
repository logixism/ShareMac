import AppKit
import Carbon.HIToolbox
import SwiftUI

enum SettingsTab: Hashable {
    case general, capture, recording, afterCapture, upload, shortcuts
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
    static let size = CGSize(width: 580, height: 560)
    @ObservedObject var navigation: SettingsNavigation

    var body: some View {
        TabView(selection: $navigation.tab) {
            Tab("General", systemImage: "gearshape", value: SettingsTab.general) { GeneralSettings() }
            Tab("Capture", systemImage: "camera.viewfinder", value: SettingsTab.capture) { CaptureSettings() }
            Tab("Recording", systemImage: "record.circle", value: SettingsTab.recording) { RecordingSettings() }
            Tab("After Capture", systemImage: "checklist", value: SettingsTab.afterCapture) { AfterCaptureSettings() }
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
                Toggle("Launch ShareMac at login", isOn: $prefs.launchAtLogin)
            }
            Section("Text recognition") {
                Toggle("Show recognized text in a window", isOn: $prefs.ocrShowWindow)
                Toggle("Make text in captures searchable in history", isOn: $prefs.historyIndexText)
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
            Section("Screenshot delay") {
                Picker("Wait before capturing", selection: $prefs.captureDelay) {
                    ForEach(CaptureDelay.choices, id: \.self) { Text(CaptureDelay.title($0)).tag($0) }
                }
                Toggle("Turn off after one capture", isOn: $prefs.captureDelayOnce)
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

private struct ShortcutSettings: View {
    @ObservedObject private var prefs = Preferences.shared
    /// The workflow whose editor is open.
    @ViewState private var editing: UUID?

    var body: some View {
        Form {
            Section {
                ForEach(prefs.workflows.filter(\.isBuiltIn)) { workflow in
                    LabeledContent {
                        recorder(for: workflow)
                    } label: {
                        Label(workflow.title, systemImage: workflow.action.symbol)
                    }
                }
            } footer: {
                caption("Shortcuts work system-wide. Click one, then press the new keys. ⌫ clears it, Esc cancels.")
            }
            Section {
                ForEach(prefs.workflows.filter { !$0.isBuiltIn }) { workflow in
                    LabeledContent {
                        HStack(spacing: 6) {
                            Button("Edit…") { editing = workflow.id }
                                .popover(isPresented: isEditing(workflow), arrowEdge: .trailing) {
                                    WorkflowEditor(workflow: binding(for: workflow))
                                }
                            recorder(for: workflow)
                        }
                    } label: {
                        Label(workflow.title, systemImage: workflow.action.symbol)
                    }
                }
                Menu("Add Workflow") {
                    ForEach(HotkeyAction.allCases.filter(\.hasTasks)) { action in
                        Button(action.title) { add(action) }
                    }
                }
                .fixedSize()
            } header: {
                Text("Workflows")
            } footer: {
                caption("A workflow is one more shortcut for an action, with after-capture tasks of its own: "
                        + "say, a region capture that uploads.")
            }
            Section {
                Button("Restore Default Shortcuts") { prefs.restoreDefaultShortcuts() }
            }
        }
        .formStyle(.grouped)
    }

    private func caption(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(.secondary)
    }

    private func recorder(for workflow: Workflow) -> some View {
        ShortcutRecorder(shortcut: Binding(get: { prefs.workflows.first { $0.id == workflow.id }?.shortcut },
                                           set: { prefs.setShortcut($0, for: workflow.id) }))
    }

    private func isEditing(_ workflow: Workflow) -> Binding<Bool> {
        Binding(get: { editing == workflow.id }, set: { if !$0, editing == workflow.id { editing = nil } })
    }

    /// Bound by id, not by position, so the editor survives the list changing under it.
    private func binding(for workflow: Workflow) -> Binding<Workflow> {
        Binding(get: { prefs.workflows.first { $0.id == workflow.id } ?? workflow },
                set: { updated in
                    guard let index = prefs.workflows.firstIndex(where: { $0.id == workflow.id }) else { return }
                    prefs.workflows[index] = updated
                })
    }

    /// Adds a workflow that starts with the default tasks, and opens it for editing.
    private func add(_ action: HotkeyAction) {
        let count = prefs.workflows.filter { $0.action == action }.count
        let workflow = Workflow(action: action, tasks: prefs.tasks, name: "\(action.title) \(count + 1)")
        prefs.workflows.append(workflow)
        // Once its row exists, so the popover has something to point at.
        DispatchQueue.main.async { editing = workflow.id }
    }
}

/// Popover for one of the user's workflows: its name, what it captures and what happens afterwards.
private struct WorkflowEditor: View {
    @Binding var workflow: Workflow

    var body: some View {
        Form {
            Section {
                TextField("Name", text: Binding(get: { workflow.name ?? "" }, set: { workflow.name = $0 }),
                          prompt: Text(workflow.action.title))
                Picker("Action", selection: $workflow.action) {
                    ForEach(HotkeyAction.allCases.filter(\.hasTasks)) { Text($0.title).tag($0) }
                }
            }
            Section("After capture") {
                CaptureTasksEditor(tasks: Binding(get: { workflow.tasks ?? Preferences.shared.tasks }, set: { workflow.tasks = $0 }),
                                   forRecording: workflow.action == .recordScreen)
                    // The rows differ between screenshots and recordings.
                    .id(workflow.action == .recordScreen)
            }
            Section {
                Button("Remove Workflow", role: .destructive) {
                    Preferences.shared.workflows.removeAll { $0.id == workflow.id }
                }
            }
        }
        .formStyle(.grouped)
        .frame(width: 420, height: 480)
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
