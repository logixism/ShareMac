import AppKit
import SwiftUI

@main
struct ShareMacApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate

    var body: some Scene {
        MenuBarExtra {
            MenuPanelView()
        } label: {
            MenuBarLabel()
        }
        .menuBarExtraStyle(.window)
    }
}

private struct MenuBarLabel: View {
    @ObservedObject private var recorder = AppServices.shared.recorder

    var body: some View {
        Group {
            if recorder.isRecording {
                Image(systemName: "record.circle")
            } else {
                Image(nsImage: menuBarGlyph)
            }
        }
        .accessibilityLabel("ShareMac")
    }
}

/// The app icon reduced to a template image: the Mac pointer folded into a paper plane,
/// trailing a loop-de-loop. Same geometry as Resources/AppIcon.icon, sized for a 16 pt bar item.
private let menuBarGlyph: NSImage = {
    let image = NSImage(size: NSSize(width: 16.2, height: 16), flipped: true) { _ in
        let pointer = NSBezierPath()
        let outline: [NSPoint] = [
            NSPoint(x: 13.66, y: 1.95), NSPoint(x: 6.13, y: 5.95), NSPoint(x: 8.77, y: 6.9),
            NSPoint(x: 6.58, y: 9.66), NSPoint(x: 7.75, y: 10.59), NSPoint(x: 9.91, y: 7.93),
            NSPoint(x: 11.15, y: 10.26),
        ]
        pointer.move(to: outline[0])
        outline.dropFirst().forEach { pointer.line(to: $0) }
        pointer.close()
        pointer.lineJoinStyle = .round
        pointer.lineWidth = 0.56
        pointer.fill()
        pointer.stroke()

        // Prolate cycloid (x = t − d·sin t, y = 1 − d·cos t): one self-crossing loop,
        // rotated and scaled so it runs from the lower left into the plane's tail.
        let d = 2.5, range = 3.2987
        let loop = NSBezierPath()
        for i in 0...120 {
            let t = -range + 2 * range * Double(i) / 120
            let x = t - d * sin(t), y = 1 - d * cos(t)
            let p = NSPoint(x: 0.6456 * x + 0.5811 * y + 2.4, y: -0.5811 * x + 0.6456 * y + 10.3623)
            i == 0 ? loop.move(to: p) : loop.line(to: p)
        }
        loop.lineWidth = 1.1
        loop.lineCapStyle = .round
        loop.lineJoinStyle = .round
        loop.stroke()
        return true
    }
    image.isTemplate = true
    return image
}()

final class AppDelegate: NSObject, NSApplicationDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        MainActor.assumeIsolated {
            AppServices.shared.start()
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        MainActor.assumeIsolated { SettingsWindow.show() }
        return false
    }
}
