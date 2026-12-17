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
    /// The app the user was in, and its topmost window.
    let frontmost: CaptureContext

    /// Take it before ShareMac puts its own overlay in front.
    @MainActor
    init(windows: [WindowInfo] = ScreenCapture.visibleWindows()) {
        self.windows = windows
        let own = ProcessInfo.processInfo.processIdentifier
        if let app = NSWorkspace.shared.frontmostApplication, app.processIdentifier != own {
            let window = windows.first { $0.ownerPID == app.processIdentifier && $0.layer == 0 }
            frontmost = CaptureContext(appName: app.localizedName ?? window?.ownerName ?? "", windowTitle: window?.title ?? "")
        } else {
            // Started from ShareMac's own menu: the app right behind it is the one the user means.
            frontmost = windows.first { $0.layer == 0 }.map(Self.context) ?? CaptureContext()
        }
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
