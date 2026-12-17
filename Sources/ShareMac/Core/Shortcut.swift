import AppKit
import Carbon.HIToolbox

/// A global keyboard shortcut (virtual key code + modifiers).
struct Shortcut: Codable, Equatable, Hashable {
    var keyCode: UInt32
    var modifiers: UInt  // NSEvent.ModifierFlags raw value, device-independent subset

    init(keyCode: Int, modifiers: NSEvent.ModifierFlags) {
        self.keyCode = UInt32(keyCode)
        self.modifiers = modifiers.intersection(Self.relevant).rawValue
    }

    static let relevant: NSEvent.ModifierFlags = [.command, .option, .control, .shift]

    var modifierFlags: NSEvent.ModifierFlags { NSEvent.ModifierFlags(rawValue: modifiers) }

    var carbonModifiers: UInt32 {
        var m: UInt32 = 0
        let f = modifierFlags
        if f.contains(.command) { m |= UInt32(cmdKey) }
        if f.contains(.option) { m |= UInt32(optionKey) }
        if f.contains(.control) { m |= UInt32(controlKey) }
        if f.contains(.shift) { m |= UInt32(shiftKey) }
        return m
    }

    var displayString: String {
        var s = ""
        let f = modifierFlags
        if f.contains(.control) { s += "⌃" }
        if f.contains(.option) { s += "⌥" }
        if f.contains(.shift) { s += "⇧" }
        if f.contains(.command) { s += "⌘" }
        return s + Self.keyName(keyCode)
    }

    /// Character to show for the key, using the current keyboard layout where possible.
    static func keyName(_ code: UInt32) -> String {
        if let special = specialKeys[Int(code)] { return special }
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let ptr = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) else {
            return "#\(code)"
        }
        let data = Unmanaged<CFData>.fromOpaque(ptr).takeUnretainedValue() as Data
        var deadKeys: UInt32 = 0
        var length = 0
        var chars = [UniChar](repeating: 0, count: 4)
        let status = data.withUnsafeBytes { raw -> OSStatus in
            let layout = raw.bindMemory(to: UCKeyboardLayout.self).baseAddress!
            return UCKeyTranslate(layout, UInt16(code), UInt16(kUCKeyActionDisplay), 0,
                                  UInt32(LMGetKbdType()), OptionBits(kUCKeyTranslateNoDeadKeysBit),
                                  &deadKeys, chars.count, &length, &chars)
        }
        guard status == noErr, length > 0 else { return "#\(code)" }
        return String(utf16CodeUnits: chars, count: length).uppercased()
    }

    private static let specialKeys: [Int: String] = [
        kVK_Return: "↩", kVK_Tab: "⇥", kVK_Space: "Space", kVK_Delete: "⌫", kVK_Escape: "⎋",
        kVK_ForwardDelete: "⌦", kVK_LeftArrow: "←", kVK_RightArrow: "→", kVK_UpArrow: "↑",
        kVK_DownArrow: "↓", kVK_Home: "↖", kVK_End: "↘", kVK_PageUp: "⇞", kVK_PageDown: "⇟",
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6",
        kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11", kVK_F12: "F12",
        kVK_F13: "F13", kVK_F14: "F14", kVK_F15: "F15", kVK_F16: "F16", kVK_F17: "F17",
        kVK_F18: "F18", kVK_F19: "F19",
    ]

    static func isFunctionKey(_ code: Int) -> Bool {
        [kVK_F1, kVK_F2, kVK_F3, kVK_F4, kVK_F5, kVK_F6, kVK_F7, kVK_F8, kVK_F9, kVK_F10, kVK_F11,
         kVK_F12, kVK_F13, kVK_F14, kVK_F15, kVK_F16, kVK_F17, kVK_F18, kVK_F19].contains(code)
    }
}

/// Things a global hotkey can trigger.
enum HotkeyAction: String, CaseIterable, Codable, Identifiable {
    case captureRegion, captureWindow, captureFullscreen, captureActiveWindow, captureLastRegion
    case recordScreen, recognizeText, pickColor
    case uploadFile, uploadClipboard

    var id: String { rawValue }

    var title: String {
        switch self {
        case .captureRegion: "Capture Region"
        case .captureWindow: "Capture Window"
        case .captureFullscreen: "Capture Full Screen"
        case .captureActiveWindow: "Capture Active Window"
        case .captureLastRegion: "Capture Last Region"
        case .recordScreen: "Record Screen"
        case .recognizeText: "Capture Text (OCR)"
        case .pickColor: "Screen Color Picker"
        case .uploadFile: "Upload File"
        case .uploadClipboard: "Upload from Clipboard"
        }
    }

    var symbol: String {
        switch self {
        case .captureRegion: "rectangle.dashed"
        case .captureWindow: "macwindow"
        case .captureFullscreen: "display"
        case .captureActiveWindow: "macwindow.on.rectangle"
        case .captureLastRegion: "repeat"
        case .recordScreen: "record.circle"
        case .recognizeText: "text.viewfinder"
        case .pickColor: "eyedropper"
        case .uploadFile: "arrow.up.doc"
        case .uploadClipboard: "arrow.up.doc.on.clipboard"
        }
    }

    /// Uploads have no shortcut until the user gives them one, as in ShareX.
    var defaultShortcut: Shortcut? {
        let mods: NSEvent.ModifierFlags = [.option, .shift]
        switch self {
        case .captureRegion: return Shortcut(keyCode: kVK_ANSI_4, modifiers: mods)
        case .captureWindow: return Shortcut(keyCode: kVK_ANSI_5, modifiers: mods)
        case .captureFullscreen: return Shortcut(keyCode: kVK_ANSI_3, modifiers: mods)
        case .captureActiveWindow: return Shortcut(keyCode: kVK_ANSI_7, modifiers: mods)
        case .captureLastRegion: return Shortcut(keyCode: kVK_ANSI_1, modifiers: mods)
        case .recordScreen: return Shortcut(keyCode: kVK_ANSI_6, modifiers: mods)
        case .recognizeText: return Shortcut(keyCode: kVK_ANSI_2, modifiers: mods)
        case .pickColor: return Shortcut(keyCode: kVK_ANSI_C, modifiers: mods)
        case .uploadFile, .uploadClipboard: return nil
        }
    }

    var isUpload: Bool { self == .uploadFile || self == .uploadClipboard }

    /// Takes a still image, so the screenshot delay applies to it.
    var isScreenshot: Bool {
        switch self {
        case .captureRegion, .captureWindow, .captureFullscreen, .captureActiveWindow, .captureLastRegion: true
        case .recordScreen, .recognizeText, .pickColor, .uploadFile, .uploadClipboard: false
        }
    }

    /// Produces a capture, so after-capture tasks apply to it.
    var hasTasks: Bool { isScreenshot || self == .recordScreen }
}

/// Registers system-wide hotkeys with the Carbon event manager (no Accessibility permission needed).
@MainActor
final class HotkeyCenter {
    static let shared = HotkeyCenter()

    private var refs: [EventHotKeyRef] = []
    private var handlers: [UInt32: () -> Void] = [:]
    private var installed = false
    private var suspended = false

    func register(_ bindings: [(Shortcut, () -> Void)]) {
        unregisterAll()
        installIfNeeded()
        guard !suspended else { return }
        for (index, binding) in bindings.enumerated() {
            let id = UInt32(index + 1)
            var ref: EventHotKeyRef?
            let hotKeyID = EventHotKeyID(signature: OSType(0x53_4D_41_43), id: id)  // 'SMAC'
            let status = RegisterEventHotKey(binding.0.keyCode, binding.0.carbonModifiers, hotKeyID,
                                             GetApplicationEventTarget(), 0, &ref)
            if status == noErr, let ref {
                refs.append(ref)
                handlers[id] = binding.1
            } else {
                NSLog("ShareMac: failed to register hotkey \(binding.0.displayString) (\(status))")
            }
        }
    }

    /// Temporarily disables hotkeys (while the user records a new shortcut).
    func setSuspended(_ value: Bool) {
        suspended = value
        if value { unregisterAll() } else { AppServices.shared.registerHotkeys() }
    }

    private func unregisterAll() {
        refs.forEach { UnregisterEventHotKey($0) }
        refs.removeAll()
        handlers.removeAll()
    }

    fileprivate func fire(_ id: UInt32) { handlers[id]?() }

    private func installIfNeeded() {
        guard !installed else { return }
        installed = true
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, event, _ in
            var hotKeyID = EventHotKeyID()
            GetEventParameter(event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                              nil, MemoryLayout<EventHotKeyID>.size, nil, &hotKeyID)
            let id = hotKeyID.id
            DispatchQueue.main.async { MainActor.assumeIsolated { HotkeyCenter.shared.fire(id) } }
            return noErr
        }, 1, &spec, nil, nil)
    }
}
