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
        let bindings: [(Shortcut, () -> Void)] = Preferences.shared.workflows.compactMap { workflow in
            guard let shortcut = workflow.shortcut else { return nil }
            let id = workflow.id
            // Looked up when the key is pressed, so a change of tasks needs no new registration.
            return (shortcut, { [weak self] in
                guard let current = Preferences.shared.workflows.first(where: { $0.id == id }) else { return }
                self?.run(current)
            })
        }
        HotkeyCenter.shared.register(bindings)
    }

    /// Runs the built-in workflow of `action`, as its menu tile does.
    func run(_ action: HotkeyAction) {
        run(Preferences.shared.workflow(for: action))
    }

    func run(_ workflow: Workflow) {
        let action = workflow.action
        let tasks = workflow.tasks ?? Preferences.shared.tasks
        let delay = action.isScreenshot ? takeDelay() : 0
        switch action {
        case .captureRegion: beginOverlay(.region, delay: delay, tasks: tasks)
        case .captureWindow: beginOverlay(.window, delay: delay, tasks: tasks)
        case .captureFullscreen: captureFullscreen(delay: delay, tasks: tasks)
        case .captureActiveWindow: captureActiveWindow(delay: delay, tasks: tasks)
        case .captureLastRegion: captureLastRegion(delay: delay, tasks: tasks)
        case .recordScreen:
            if recorder.isRecording { recorder.stop() } else { beginOverlay(.recordRegion, delay: 0, tasks: tasks) }
        case .recognizeText: beginOverlay(.ocrRegion, delay: 0, tasks: tasks)
        case .pickColor: beginOverlay(.colorPicker, delay: 0, tasks: tasks)
        case .uploadFile: Uploads.shared.chooseFiles()
        case .uploadClipboard: Uploads.shared.uploadClipboard()
        }
    }

    /// The screenshot delay to use now. A delay set for one capture only turns itself off here.
    private func takeDelay() -> Double {
        let prefs = Preferences.shared
        let delay = Double(prefs.captureDelay)
        if prefs.captureDelayOnce, delay > 0 { prefs.captureDelay = 0 }
        return delay
    }

    // MARK: Capture flows

    private func beginOverlay(_ purpose: CanvasView.Purpose, delay: Double, tasks: CaptureTasks) {
        guard OverlaySession.current == nil, !recorder.isBusy || purpose != .recordRegion else { return }
        Task {
            if delay > 0 { await countdown(delay) }
            guard ensurePermission() else { return }
            let scene = CaptureScene(windows: purpose == .colorPicker ? [] : ScreenCapture.visibleWindows())
            do {
                let displays = try await ScreenCapture.freezeDisplays()
                rememberFrontmostApp()
                OverlaySession.begin(displays: displays, windows: scene.windows, purpose: purpose) { outcome in
                    self.handle(outcome, purpose: purpose, scene: scene, tasks: tasks)
                }
            } catch {
                report(error)
            }
        }
    }

    /// Runs a capture that needs no overlay: countdown, permission check, error reporting.
    private func capture(delay: Double, _ body: @escaping @MainActor (CaptureScene) async throws -> Void) {
        Task {
            if delay > 0 { await countdown(delay) }
            guard ensurePermission() else { return }
            do {
                try await body(CaptureScene())
            } catch {
                report(error)
            }
        }
    }

    private func captureFullscreen(delay: Double, tasks: CaptureTasks) {
        capture(delay: delay) { scene in
            guard let display = try await ScreenCapture.freezeDisplays(only: NSScreen.withMouse).first else { return }
            AfterCapture.process(display.image(includingCursor: Preferences.shared.showCursor), scale: display.pixelScale,
                                 context: scene.frontmost, tasks: tasks)
        }
    }

    private func captureActiveWindow(delay: Double, tasks: CaptureTasks) {
        capture(delay: delay) { scene in
            guard let window = scene.activeWindow else { throw CaptureError.noActiveWindow }
            let (image, scale) = try await ScreenCapture.captureWindow(window.id)
            AfterCapture.process(image, scale: scale, context: scene.context(for: window.id), tasks: tasks)
        }
    }

    /// Captures the area of the last region capture again, without the overlay (ShareX "Last region").
    private func captureLastRegion(delay: Double, tasks: CaptureTasks) {
        guard let region = Preferences.shared.lastRegion,
              let screen = NSScreen.screens.first(where: { $0.displayID == region.displayID }) else {
            // Nothing to repeat yet, or that display is gone: let the user pick a region.
            beginOverlay(.region, delay: delay, tasks: tasks)
            return
        }
        capture(delay: delay) { scene in
            guard let display = try await ScreenCapture.freezeDisplays(only: screen).first,
                  let image = display.image(includingCursor: Preferences.shared.showCursor)
                      .cropped(toPoints: region.rect, scale: display.pixelScale) else { return }
            AfterCapture.process(image, scale: display.pixelScale,
                                 context: scene.context(at: ScreenGeometry.global(region.rect, in: screen)), tasks: tasks)
        }
    }

    private func rememberRegion(_ screenRect: CGRect) {
        let center = CGPoint(x: screenRect.midX, y: screenRect.midY)
        guard let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }), let id = screen.displayID else { return }
        Preferences.shared.lastRegion = LastRegion(displayID: id, rect: ScreenGeometry.local(screenRect, in: screen))
    }

    private func handle(_ outcome: OverlaySession.Outcome, purpose: CanvasView.Purpose, scene: CaptureScene, tasks: CaptureTasks) {
        switch outcome {
        case .cancelled:
            restoreFocus()

        case .color(let color):
            Clipboard.copy(color.hexString)
            HUD.show("Copied \(color.hexString)", symbol: "eyedropper", swatch: color)
            restoreFocus()

        case let .annotated(image, scale, screenRect, action):
            rememberRegion(screenRect)
            let context = scene.context(at: screenRect)
            switch action {
            case .done:
                // The capture was annotated in place; it does not go through the editor as well.
                AfterCapture.process(image, scale: scale, context: context, tasks: tasks.afterAnnotation)
                restoreFocus()
            case .copy:
                if tasks.playSound { Sound.playShutter() }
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
                            AfterCapture.process(image, scale: scale, context: scene.context(for: windowID), tasks: tasks)
                        } else if let image = display.image(includingCursor: Preferences.shared.showCursor)
                            .cropped(toPoints: rect, scale: display.pixelScale) {
                            AfterCapture.process(image, scale: display.pixelScale, context: scene.context(at: area), tasks: tasks)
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
                recorder.start(display: display, rect: rect, context: scene.context(at: area), tasks: tasks)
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
