import AppKit

/// The app and window a capture shows. Feeds file names (`%pn`, `%t`).
struct CaptureContext {
    var appName = ""
    var windowTitle = ""
}

/// The windows on screen when a capture started, to tell afterwards what the captured area shows.
struct CaptureScene {
    /// Front to back.
    let windows: [WindowInfo]
    /// The topmost ordinary window of the app the user was in.
    let activeWindow: WindowInfo?
    /// That app, and the title of that window.
    let frontmost: CaptureContext

    /// Take it before ShareMac puts its own overlay in front.
    @MainActor
    init(windows: [WindowInfo] = ScreenCapture.visibleWindows()) {
        self.windows = windows
        let own = ProcessInfo.processInfo.processIdentifier
        // No other app in front means the capture was started from ShareMac's own menu:
        // the window right behind it is the one the user means.
        let app = NSWorkspace.shared.frontmostApplication.flatMap { $0.processIdentifier == own ? nil : $0 }
        let pid = app?.processIdentifier
        activeWindow = windows.first { $0.layer == 0 && (pid == nil || $0.ownerPID == pid) }
        frontmost = CaptureContext(appName: app?.localizedName ?? activeWindow?.ownerName ?? "",
                                   windowTitle: activeWindow?.title ?? "")
    }

    /// The topmost window under the middle of `rect` (global Cocoa coordinates), else the frontmost app.
    func context(at rect: CGRect) -> CaptureContext {
        let center = CGPoint(x: rect.midX, y: rect.midY)
        return windows.first { $0.frame.contains(center) }.map(Self.context) ?? frontmost
    }

    func context(for id: CGWindowID) -> CaptureContext {
        windows.first { $0.id == id }.map(Self.context) ?? frontmost
    }

    private static func context(_ window: WindowInfo) -> CaptureContext {
        CaptureContext(appName: window.ownerName, windowTitle: window.title)
    }
}
