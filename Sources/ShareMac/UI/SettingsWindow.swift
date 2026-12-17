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
    @ObservedObject private var destinations = UploadDestinations.shared

    var body: some View {
        Form {
            Section("After capture") {
                Toggle("Copy image to clipboard", isOn: $prefs.copyToClipboard)
                Toggle("Save image to capture folder", isOn: $prefs.saveToFile)
                Toggle("Show floating preview", isOn: $prefs.showQuickAccess)
                Toggle("Play capture sound", isOn: $prefs.playSound)
                Toggle(isOn: $prefs.uploadAfterCapture) {
                    Text("Upload")
                    Text(destinations.canUpload ? "Screenshots and recordings; the link is copied when it is ready"
                                                : "Choose a destination in the Upload tab first")
                }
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

private struct ShortcutSettings: View {
    @ObservedObject private var prefs = Preferences.shared

    var body: some View {
        Form {
            Section {
                ForEach(HotkeyAction.allCases) { action in
                    LabeledContent {
                        ShortcutRecorder(shortcut: Binding(
                            get: { prefs.hotkeys[action] },
                            set: { prefs.hotkeys[action] = $0 }
                        ))
                    } label: {
                        Label(action.title, systemImage: action.symbol)
                    }
                }
            } footer: {
                Text("Shortcuts work system-wide. Click a shortcut, then press the new key combination. ⌫ clears it, Esc cancels.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section {
                Button("Restore Defaults") {
                    prefs.hotkeys = Dictionary(uniqueKeysWithValues: HotkeyAction.allCases.compactMap { action in
                        action.defaultShortcut.map { (action, $0) }
                    })
                }
            }
        }
        .formStyle(.grouped)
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
