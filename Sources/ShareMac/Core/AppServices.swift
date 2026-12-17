import AppKit

/// Central coordinator: hotkeys → capture workflows → after-capture actions.
@MainActor
final class AppServices: ObservableObject {
    static let shared = AppServices()

    let recorder = ScreenRecorder()
    private var previousApp: NSRunningApplication?

    func start() {
        registerHotkeys()
        Updater.shared.start()
        if !ScreenCapture.hasPermission { _ = CGRequestScreenCaptureAccess() }
    }

    func registerHotkeys() {
        let prefs = Preferences.shared
        let bindings: [(Shortcut, () -> Void)] = HotkeyAction.allCases.compactMap { action in
            guard let shortcut = prefs.hotkeys[action] else { return nil }
            return (shortcut, { [weak self] in self?.run(action) })
        }
        HotkeyCenter.shared.register(bindings)
    }

    func run(_ action: HotkeyAction, delay: Double = 0) {
        switch action {
        case .captureRegion: beginOverlay(.region, delay: delay)
        case .captureWindow: beginOverlay(.window, delay: delay)
        case .captureFullscreen: captureFullscreen(delay: delay)
        case .recordScreen:
            if recorder.isRecording { recorder.stop() } else { beginOverlay(.recordRegion, delay: delay) }
        case .recognizeText: beginOverlay(.ocrRegion, delay: delay)
        case .pickColor: beginOverlay(.colorPicker, delay: delay)
        }
    }

    // MARK: Capture flows

    private func beginOverlay(_ purpose: CanvasView.Purpose, delay: Double) {
        guard OverlaySession.current == nil, !recorder.isBusy || purpose != .recordRegion else { return }
        Task {
            if delay > 0 { await countdown(delay) }
            guard ensurePermission() else { return }
            let scene = CaptureScene(windows: purpose == .colorPicker ? [] : ScreenCapture.visibleWindows())
            do {
                let displays = try await ScreenCapture.freezeDisplays()
                rememberFrontmostApp()
                OverlaySession.begin(displays: displays, windows: scene.windows, purpose: purpose) { outcome in
                    self.handle(outcome, purpose: purpose, scene: scene)
                }
            } catch {
                report(error)
            }
        }
    }

    private func captureFullscreen(delay: Double) {
        Task {
            if delay > 0 { await countdown(delay) }
            guard ensurePermission() else { return }
            let scene = CaptureScene()
            do {
                guard let display = try await ScreenCapture.freezeDisplays(only: NSScreen.withMouse).first else { return }
                AfterCapture.process(display.image(includingCursor: Preferences.shared.showCursor), scale: display.pixelScale,
                                     context: scene.frontmost)
            } catch {
                report(error)
            }
        }
    }

    private func handle(_ outcome: OverlaySession.Outcome, purpose: CanvasView.Purpose, scene: CaptureScene) {
        switch outcome {
        case .cancelled:
            restoreFocus()

        case .color(let color):
            Clipboard.copy(color.hexString)
            HUD.show("Copied \(color.hexString)", symbol: "eyedropper", swatch: color)
            restoreFocus()

        case let .annotated(image, scale, screenRect, action):
            let context = scene.context(at: screenRect)
            switch action {
            case .done:
                AfterCapture.process(image, scale: scale, context: context)
                restoreFocus()
            case .copy:
                Sound.playShutter()
                Clipboard.copy(image, scale: scale)
                HUD.show("Copied to clipboard", symbol: "doc.on.clipboard")
                restoreFocus()
            case .saveAs:
                previousApp = nil
                ImageExport.saveAs(image, scale: scale, context: context)
            case .pin:
                PinController.show(image: image, scale: scale, frame: screenRect)
                restoreFocus()
            case .ocr:
                previousApp = nil
                recognizeText(in: image)
            case .cancel:
                restoreFocus()
            }

        case let .area(display, rect, windowID):
            let area = ScreenGeometry.global(rect, in: display.screen)
            switch purpose {
            case .window:
                restoreFocus()
                Task {
                    do {
                        if let windowID {
                            let (image, scale) = try await ScreenCapture.captureWindow(windowID)
                            AfterCapture.process(image, scale: scale, context: scene.context(for: windowID))
                        } else if let image = display.image(includingCursor: Preferences.shared.showCursor)
                            .cropped(toPoints: rect, scale: display.pixelScale) {
                            AfterCapture.process(image, scale: display.pixelScale, context: scene.context(at: area))
                        }
                    } catch {
                        report(error)
                    }
                }
            case .ocrRegion:
                previousApp = nil
                if let image = display.image.cropped(toPoints: rect, scale: display.pixelScale) { recognizeText(in: image) }
            case .recordRegion:
                restoreFocus()
                recorder.start(display: display, rect: rect, context: scene.context(at: area))
            default:
                restoreFocus()
            }
        }
    }

    func recognizeText(in image: CGImage) {
        Task {
            let result = await TextRecognition.recognize(image)
            if result.isEmpty {
                HUD.show("No text found", symbol: "text.viewfinder")
                return
            }
            Clipboard.copy(result.combined)
            if Preferences.shared.ocrShowWindow {
                TextResultWindow.show(result)
            } else {
                HUD.show("Text copied to clipboard", symbol: "text.viewfinder")
            }
        }
    }

    func openImageInEditor() {
        NSApp.activate()
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.image]
        panel.allowsMultipleSelection = false
        panel.directoryURL = Preferences.shared.saveFolder
        guard panel.runModal() == .OK, let url = panel.url else { return }
        openInEditor(url)
    }

    func openInEditor(_ url: URL) {
        guard let (image, scale) = ImageExport.load(url) else {
            HUD.show("Couldn't open \(url.lastPathComponent)", symbol: "exclamationmark.triangle")
            return
        }
        EditorWindowController.open(image: image, scale: scale, sourceURL: url)
    }

    // MARK: Helpers

    private func countdown(_ seconds: Double) async {
        var remaining = Int(seconds.rounded(.up))
        while remaining > 0 {
            HUD.show("Capturing in \(remaining)…", symbol: "timer", duration: 0.9)
            try? await Task.sleep(for: .seconds(1))
            remaining -= 1
        }
        HUD.hide()
        try? await Task.sleep(for: .milliseconds(150))
    }

    private func ensurePermission() -> Bool {
        if ScreenCapture.ensurePermission() { return true }
        NSApp.activate()
        let alert = NSAlert()
        alert.messageText = "Screen Recording Permission Needed"
        alert.informativeText = CaptureError.permissionDenied.localizedDescription
        alert.addButton(withTitle: "Open System Settings")
        alert.addButton(withTitle: "Cancel")
        if alert.runModal() == .alertFirstButtonReturn,
           let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture") {
            NSWorkspace.shared.open(url)
        }
        return false
    }

    private func rememberFrontmostApp() {
        let front = NSWorkspace.shared.frontmostApplication
        previousApp = front?.processIdentifier == ProcessInfo.processInfo.processIdentifier ? nil : front
    }

    /// Gives focus back to the app the user was in before the overlay appeared.
    private func restoreFocus() {
        previousApp?.activate()
        previousApp = nil
    }

    func report(_ error: Error) {
        NSLog("ShareMac: \(error)")
        HUD.show(error.localizedDescription, symbol: "exclamationmark.triangle", duration: 4)
    }
}
