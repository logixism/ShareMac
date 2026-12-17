import AppKit
import ServiceManagement
import UniformTypeIdentifiers

/// The area of the most recent region capture, for "Capture Last Region".
struct LastRegion: Codable {
    var displayID: CGDirectDisplayID
    /// In the display's top-left-origin points.
    var rect: CGRect
}

/// The screenshot delays on offer, in seconds; 0 is off.
enum CaptureDelay {
    static let choices = [0, 3, 5, 10]

    static func shortTitle(_ seconds: Int) -> String { seconds == 0 ? "Off" : "\(seconds)s" }
    static func title(_ seconds: Int) -> String { seconds == 0 ? "None" : "\(seconds) seconds" }
}

enum ImageFormat: String, CaseIterable, Codable, Identifiable {
    case png, jpeg, heic
    var id: String { rawValue }
    var title: String { rawValue.uppercased() }
    var utType: UTType {
        switch self {
        case .png: .png
        case .jpeg: .jpeg
        case .heic: .heic
        }
    }
    var fileExtension: String { utType.preferredFilenameExtension ?? rawValue }
}

enum RecordingFormat: String, CaseIterable, Codable, Identifiable {
    case mp4, gif
    var id: String { rawValue }
    var title: String { rawValue.uppercased() }
}

/// User settings, persisted in UserDefaults.
@MainActor
final class Preferences: ObservableObject {
    static let shared = Preferences()
    private let defaults = UserDefaults.standard

    /// The default after-capture tasks; a workflow can have its own.
    @Published var tasks: CaptureTasks { didSet { if tasks != oldValue { save(tasks, forKey: "captureTasks") } } }

    // After upload tasks
    @Published var copyLinkAfterUpload: Bool { didSet { defaults.set(copyLinkAfterUpload, forKey: "copyLinkAfterUpload") } }
    @Published var openLinkAfterUpload: Bool { didSet { defaults.set(openLinkAfterUpload, forKey: "openLinkAfterUpload") } }
    @Published var showQRAfterUpload: Bool { didSet { defaults.set(showQRAfterUpload, forKey: "showQRAfterUpload") } }
    @Published var shortenLinkAfterUpload: Bool { didSet { defaults.set(shortenLinkAfterUpload, forKey: "shortenLinkAfterUpload") } }
    /// Name pattern for the file on the server; empty keeps the file's own name.
    @Published var uploadNamePattern: String { didSet { defaults.set(uploadNamePattern, forKey: "uploadNamePattern") } }

    // Capture
    @Published var showCursor: Bool { didSet { defaults.set(showCursor, forKey: "showCursor") } }
    @Published var windowShadow: Bool { didSet { defaults.set(windowShadow, forKey: "windowShadow") } }
    @Published var showMagnifier: Bool { didSet { defaults.set(showMagnifier, forKey: "showMagnifier") } }
    @Published var showCrosshair: Bool { didSet { defaults.set(showCrosshair, forKey: "showCrosshair") } }
    /// Seconds to wait before a screenshot; 0 is off.
    @Published var captureDelay: Int { didSet { defaults.set(captureDelay, forKey: "captureDelay") } }
    /// Turn the delay off again after one capture.
    @Published var captureDelayOnce: Bool { didSet { defaults.set(captureDelayOnce, forKey: "captureDelayOnce") } }
    var lastRegion: LastRegion? {
        get { defaults.data(forKey: "lastRegion").flatMap { try? JSONDecoder().decode(LastRegion.self, from: $0) } }
        set { defaults.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: "lastRegion") }
    }

    // Files
    @Published var imageFormat: ImageFormat { didSet { defaults.set(imageFormat.rawValue, forKey: "imageFormat") } }
    @Published var jpegQuality: Double { didSet { defaults.set(jpegQuality, forKey: "jpegQuality") } }
    @Published var saveFolderPath: String { didSet { defaults.set(saveFolderPath, forKey: "saveFolderPath") } }
    /// Pattern for a capture's name; slashes in it start subfolders of the capture folder.
    @Published var fileNamePattern: String { didSet { defaults.set(fileNamePattern, forKey: "fileNamePattern") } }
    /// Value of `%i` for the next capture.
    var nameIndex: Int {
        get { defaults.integer(forKey: "nameIndex") }
        set { defaults.set(newValue, forKey: "nameIndex") }
    }

    // Recording
    @Published var recordingFormat: RecordingFormat { didSet { defaults.set(recordingFormat.rawValue, forKey: "recordingFormat") } }
    @Published var recordingFPS: Int { didSet { defaults.set(recordingFPS, forKey: "recordingFPS") } }
    @Published var recordSystemAudio: Bool { didSet { defaults.set(recordSystemAudio, forKey: "recordSystemAudio") } }
    @Published var recordMicrophone: Bool { didSet { defaults.set(recordMicrophone, forKey: "recordMicrophone") } }
    @Published var recordCursor: Bool { didSet { defaults.set(recordCursor, forKey: "recordCursor") } }

    // OCR
    @Published var ocrShowWindow: Bool { didSet { defaults.set(ocrShowWindow, forKey: "ocrShowWindow") } }
    @Published var historyIndexText: Bool { didSet { defaults.set(historyIndexText, forKey: "historyIndexText") } }

    /// The capture actions with their shortcuts: one built-in workflow per action, then the user's own.
    @Published var workflows: [Workflow] {
        didSet {
            guard workflows != oldValue else { return }
            save(workflows, forKey: "workflows")
            // A change of tasks or of a name leaves the registered keys as they are.
            if workflows.map(\.id) != oldValue.map(\.id) || workflows.map(\.shortcut) != oldValue.map(\.shortcut) {
                AppServices.shared.registerHotkeys()
            }
        }
    }

    @Published var launchAtLogin: Bool {
        didSet {
            guard launchAtLogin != (SMAppService.mainApp.status == .enabled) else { return }
            do {
                if launchAtLogin { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            } catch {
                NSLog("ShareMac: launch at login failed: \(error)")
            }
        }
    }

    private init() {
        defaults.register(defaults: [
            // The first five are the switches earlier versions kept one by one; `tasks` starts from them.
            "copyToClipboard": true, "saveToFile": true, "showQuickAccess": true, "playSound": true,
            "uploadAfterCapture": false, "copyLinkAfterUpload": true, "openLinkAfterUpload": false,
            "showQRAfterUpload": false, "shortenLinkAfterUpload": false, "uploadNamePattern": "",
            "showCursor": false, "windowShadow": true, "showMagnifier": true, "showCrosshair": true,
            "captureDelay": 0, "captureDelayOnce": true,
            "imageFormat": ImageFormat.png.rawValue, "jpegQuality": 0.9,
            "fileNamePattern": NamePattern.defaultFileName, "nameIndex": 1,
            "recordingFormat": RecordingFormat.mp4.rawValue, "recordingFPS": 60,
            "recordSystemAudio": false, "recordMicrophone": false, "recordCursor": true,
            "ocrShowWindow": true, "historyIndexText": true,
        ])
        tasks = Self.storedTasks(in: defaults)
        copyLinkAfterUpload = defaults.bool(forKey: "copyLinkAfterUpload")
        openLinkAfterUpload = defaults.bool(forKey: "openLinkAfterUpload")
        showQRAfterUpload = defaults.bool(forKey: "showQRAfterUpload")
        shortenLinkAfterUpload = defaults.bool(forKey: "shortenLinkAfterUpload")
        uploadNamePattern = defaults.string(forKey: "uploadNamePattern") ?? ""
        showCursor = defaults.bool(forKey: "showCursor")
        windowShadow = defaults.bool(forKey: "windowShadow")
        showMagnifier = defaults.bool(forKey: "showMagnifier")
        showCrosshair = defaults.bool(forKey: "showCrosshair")
        captureDelay = defaults.integer(forKey: "captureDelay")
        captureDelayOnce = defaults.bool(forKey: "captureDelayOnce")
        imageFormat = ImageFormat(rawValue: defaults.string(forKey: "imageFormat") ?? "") ?? .png
        jpegQuality = defaults.double(forKey: "jpegQuality")
        let pictures = FileManager.default.urls(for: .picturesDirectory, in: .userDomainMask).first!
        saveFolderPath = defaults.string(forKey: "saveFolderPath") ?? pictures.appendingPathComponent("ShareMac").path
        fileNamePattern = defaults.string(forKey: "fileNamePattern") ?? NamePattern.defaultFileName
        recordingFormat = RecordingFormat(rawValue: defaults.string(forKey: "recordingFormat") ?? "") ?? .mp4
        recordingFPS = defaults.integer(forKey: "recordingFPS")
        recordSystemAudio = defaults.bool(forKey: "recordSystemAudio")
        recordMicrophone = defaults.bool(forKey: "recordMicrophone")
        recordCursor = defaults.bool(forKey: "recordCursor")
        ocrShowWindow = defaults.bool(forKey: "ocrShowWindow")
        historyIndexText = defaults.bool(forKey: "historyIndexText")
        workflows = Self.storedWorkflows(in: defaults)
        launchAtLogin = SMAppService.mainApp.status == .enabled
    }

    var saveFolder: URL { URL(fileURLWithPath: (saveFolderPath as NSString).expandingTildeInPath, isDirectory: true) }

    /// The built-in workflow of `action`: what its menu tile runs.
    func workflow(for action: HotkeyAction) -> Workflow {
        workflows.first { $0.isBuiltIn && $0.action == action } ?? Workflow(action: action, isBuiltIn: true)
    }

    /// Gives a workflow its shortcut, and takes that shortcut away from any other workflow.
    func setShortcut(_ shortcut: Shortcut?, for id: UUID) {
        var updated = workflows
        for index in updated.indices {
            if updated[index].id == id {
                updated[index].shortcut = shortcut
            } else if shortcut != nil, updated[index].shortcut == shortcut {
                updated[index].shortcut = nil
            }
        }
        workflows = updated
    }

    /// Puts the built-in workflows back on their default shortcuts; the user's own keep theirs unless they clash.
    func restoreDefaultShortcuts() {
        var updated = workflows
        let defaultKeys = Set(HotkeyAction.allCases.compactMap(\.defaultShortcut))
        for index in updated.indices {
            if updated[index].isBuiltIn {
                updated[index].shortcut = updated[index].action.defaultShortcut
            } else if let shortcut = updated[index].shortcut, defaultKeys.contains(shortcut) {
                updated[index].shortcut = nil
            }
        }
        workflows = updated
    }

    private func save<T: Encodable>(_ value: T, forKey key: String) {
        defaults.set(try? JSONEncoder().encode(value), forKey: key)
    }

    /// The saved default tasks, or the five switches earlier versions kept one by one.
    private static func storedTasks(in defaults: UserDefaults) -> CaptureTasks {
        if let data = defaults.data(forKey: "captureTasks"), let tasks = try? JSONDecoder().decode(CaptureTasks.self, from: data) {
            return tasks
        }
        return CaptureTasks(clipboard: defaults.bool(forKey: "copyToClipboard") ? .image : .nothing,
                            save: defaults.bool(forKey: "saveToFile"),
                            upload: defaults.bool(forKey: "uploadAfterCapture"),
                            showPreview: defaults.bool(forKey: "showQuickAccess"),
                            playSound: defaults.bool(forKey: "playSound"))
    }

    /// The saved workflows, or the per-action shortcuts earlier versions kept under "hotkeys". Every
    /// action ends up with its built-in workflow, including actions this version added.
    private static func storedWorkflows(in defaults: UserDefaults) -> [Workflow] {
        var stored: [Workflow] = []
        if let data = defaults.data(forKey: "workflows"),
           let saved = try? JSONDecoder().decode([Lossy<Workflow>].self, from: data) {
            stored = saved.compactMap(\.value)
        } else if let legacy = defaults.dictionary(forKey: "hotkeys") as? [String: Data] {
            stored = HotkeyAction.allCases.compactMap { action in
                // An empty blob marks a shortcut the user cleared on purpose.
                legacy[action.rawValue].map {
                    Workflow(action: action, shortcut: try? JSONDecoder().decode(Shortcut.self, from: $0), isBuiltIn: true)
                }
            }
        }
        var taken = Set(stored.compactMap(\.shortcut))
        let builtIn = HotkeyAction.allCases.map { action in
            if var existing = stored.first(where: { $0.isBuiltIn && $0.action == action }) {
                // The built-in workflows always run the default tasks; only the user's own carry a set.
                existing.tasks = nil
                return existing
            }
            // A new action only gets its default shortcut if the user has not given it to something else.
            let shortcut = action.defaultShortcut.flatMap { taken.insert($0).inserted ? $0 : nil }
            return Workflow(action: action, shortcut: shortcut, isBuiltIn: true)
        }
        return builtIn + stored.filter { !$0.isBuiltIn }
    }
}

/// Decodes to nil instead of failing, so one entry a newer version wrote does not cost the whole list.
private struct Lossy<Value: Decodable>: Decodable {
    let value: Value?

    init(from decoder: Decoder) throws {
        value = try? Value(from: decoder)
    }
}
