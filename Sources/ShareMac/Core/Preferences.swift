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

    // After capture tasks
    @Published var copyToClipboard: Bool { didSet { defaults.set(copyToClipboard, forKey: "copyToClipboard") } }
    @Published var saveToFile: Bool { didSet { defaults.set(saveToFile, forKey: "saveToFile") } }
    @Published var showQuickAccess: Bool { didSet { defaults.set(showQuickAccess, forKey: "showQuickAccess") } }
    @Published var playSound: Bool { didSet { defaults.set(playSound, forKey: "playSound") } }
    @Published var uploadAfterCapture: Bool { didSet { defaults.set(uploadAfterCapture, forKey: "uploadAfterCapture") } }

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
    @Published var fileNamePattern: String { didSet { defaults.set(fileNamePattern, forKey: "fileNamePattern") } }
    @Published var subfolderPattern: String { didSet { defaults.set(subfolderPattern, forKey: "subfolderPattern") } }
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

    // Hotkeys
    @Published var hotkeys: [HotkeyAction: Shortcut] {
        didSet {
            let encoded = HotkeyAction.allCases.reduce(into: [String: Data]()) { result, action in
                // An empty blob marks a shortcut the user cleared on purpose.
                result[action.rawValue] = hotkeys[action].flatMap { try? JSONEncoder().encode($0) } ?? Data()
            }
            defaults.set(encoded, forKey: "hotkeys")
            AppServices.shared.registerHotkeys()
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
            "copyToClipboard": true, "saveToFile": true, "showQuickAccess": true, "playSound": true,
            "uploadAfterCapture": false, "copyLinkAfterUpload": true, "openLinkAfterUpload": false,
            "showQRAfterUpload": false, "shortenLinkAfterUpload": false, "uploadNamePattern": "",
            "showCursor": false, "windowShadow": true, "showMagnifier": true, "showCrosshair": true,
            "captureDelay": 0, "captureDelayOnce": true,
            "imageFormat": ImageFormat.png.rawValue, "jpegQuality": 0.9,
            "fileNamePattern": NamePattern.defaultFileName, "subfolderPattern": "", "nameIndex": 1,
            "recordingFormat": RecordingFormat.mp4.rawValue, "recordingFPS": 60,
            "recordSystemAudio": false, "recordMicrophone": false, "recordCursor": true,
            "ocrShowWindow": true, "historyIndexText": true,
        ])
        copyToClipboard = defaults.bool(forKey: "copyToClipboard")
        saveToFile = defaults.bool(forKey: "saveToFile")
        showQuickAccess = defaults.bool(forKey: "showQuickAccess")
        playSound = defaults.bool(forKey: "playSound")
        uploadAfterCapture = defaults.bool(forKey: "uploadAfterCapture")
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
        subfolderPattern = defaults.string(forKey: "subfolderPattern") ?? ""
        recordingFormat = RecordingFormat(rawValue: defaults.string(forKey: "recordingFormat") ?? "") ?? .mp4
        recordingFPS = defaults.integer(forKey: "recordingFPS")
        recordSystemAudio = defaults.bool(forKey: "recordSystemAudio")
        recordMicrophone = defaults.bool(forKey: "recordMicrophone")
        recordCursor = defaults.bool(forKey: "recordCursor")
        ocrShowWindow = defaults.bool(forKey: "ocrShowWindow")
        historyIndexText = defaults.bool(forKey: "historyIndexText")
        let stored = defaults.dictionary(forKey: "hotkeys") as? [String: Data] ?? [:]
        var keys: [HotkeyAction: Shortcut] = [:]
        for action in HotkeyAction.allCases {
            if let data = stored[action.rawValue] {
                if let shortcut = try? JSONDecoder().decode(Shortcut.self, from: data) { keys[action] = shortcut }
            } else {
                keys[action] = action.defaultShortcut
            }
        }
        hotkeys = keys
        launchAtLogin = SMAppService.mainApp.status == .enabled
    }

    var saveFolder: URL { URL(fileURLWithPath: (saveFolderPath as NSString).expandingTildeInPath, isDirectory: true) }

    func shortcut(for action: HotkeyAction) -> Shortcut? { hotkeys[action] }
}
