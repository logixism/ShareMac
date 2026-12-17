import AppKit
import SwiftUI

/// Content of the menu bar extra: the ShareMac "main window".
struct MenuPanelView: View {
    @ObservedObject private var prefs = Preferences.shared
    @ObservedObject private var history = History.shared
    @ObservedObject private var recorder = AppServices.shared.recorder
    @Environment(\.dismiss) private var dismiss

    private let columns = [GridItem(.flexible(), spacing: 10), GridItem(.flexible(), spacing: 10), GridItem(.flexible(), spacing: 10)]

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header

            GlassContainer(spacing: 10) {
                LazyVGrid(columns: columns, spacing: 10) {
                    ForEach(HotkeyAction.allCases) { action in
                        CaptureTile(action: action,
                                    shortcut: prefs.hotkeys[action]?.displayString,
                                    isRecording: action == .recordScreen && recorder.isRecording) {
                            run(action)
                        }
                    }
                }
            }

            HStack(spacing: 8) {
                Label("Screenshot delay", systemImage: "timer")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Spacer()
                Picker("Screenshot delay", selection: $prefs.captureDelay) {
                    ForEach(CaptureDelay.choices, id: \.self) { Text(CaptureDelay.shortTitle($0)).tag($0) }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .fixedSize()
                .help("Wait before a screenshot is taken, from here or from a shortcut")
            }

            if !history.items.isEmpty { recent }

            Divider()

            HStack(spacing: 8) {
                Button { close { AppServices.shared.openImageInEditor() } } label: {
                    Label("Annotate Image…", systemImage: "photo.badge.plus")
                }
                Button { close { HistoryWindow.show() } } label: {
                    Label("History", systemImage: "clock.arrow.circlepath")
                }
                Spacer()
                Button { NSApp.terminate(nil) } label: {
                    Image(systemName: "power")
                }
                .help("Quit ShareMac")
                .buttonBorderShape(.circle)
            }
            .glassButtonStyle()
            .controlSize(.small)
        }
        .padding(16)
        .frame(width: 380)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .frame(width: 34, height: 34)
            VStack(alignment: .leading, spacing: 1) {
                Text("ShareMac").font(.headline)
                Text(recorder.isRecording ? "Recording…" : "Capture, annotate, share")
                    .font(.caption)
                    .foregroundStyle(recorder.isRecording ? AnyShapeStyle(.red) : AnyShapeStyle(.secondary))
            }
            Spacer()
            Button { close { SettingsWindow.show() } } label: {
                Image(systemName: "gearshape")
                    .frame(width: 18, height: 18)
            }
            .glassButtonStyle()
            .buttonBorderShape(.circle)
            .help("Settings")
        }
    }

    private var recent: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Recent").font(.subheadline.weight(.semibold))
                Spacer()
                Button("Show All") { close { HistoryWindow.show() } }
                    .buttonStyle(.plain)
                    .font(.caption)
                    .foregroundStyle(.tint)
            }
            HStack(spacing: 8) {
                ForEach(history.items.prefix(4)) { item in
                    RecentThumb(item: item) { close { open(item) } }
                }
                Spacer(minLength: 0)
            }
        }
    }

    private func run(_ action: HotkeyAction) {
        // Let the panel disappear before the screen is frozen.
        close { AppServices.shared.run(action) }
    }

    private func close(then action: @escaping () -> Void) {
        dismiss()
        DispatchQueue.main.async {
            // Belt and braces: make sure the menu bar panel is gone before the screen is frozen.
            for window in NSApp.windows where window.isVisible && window.className.contains("MenuBarExtra") {
                window.orderOut(nil)
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25, execute: action)
    }

    private func open(_ item: HistoryItem) {
        if item.kind == .image { AppServices.shared.openInEditor(item.url) } else { NSWorkspace.shared.open(item.url) }
    }
}

private struct CaptureTile: View {
    let action: HotkeyAction
    let shortcut: String?
    let isRecording: Bool
    let perform: () -> Void

    var body: some View {
        Button(action: perform) {
            VStack(spacing: 5) {
                Image(systemName: isRecording ? "stop.circle.fill" : action.symbol)
                    .font(.system(size: 20, weight: .medium))
                    .foregroundStyle(isRecording ? AnyShapeStyle(.red) : AnyShapeStyle(.primary))
                    .frame(height: 24)
                Text(isRecording ? "Stop Recording" : action.shortTitle)
                    .font(.system(size: 11, weight: .medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Text(shortcut ?? " ")
                    .font(.system(size: 10, design: .rounded))
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 70)
        }
        .glassButtonStyle()
        .buttonBorderShape(.roundedRectangle(radius: 16))
        .help(action.title)
    }
}

private struct RecentThumb: View {
    let item: HistoryItem
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            ZStack {
                FileThumbnail(url: item.url, size: CGSize(width: 80, height: 54))
                if item.kind == .video {
                    Image(systemName: "play.fill")
                        .font(.caption)
                        .foregroundStyle(.white)
                        .shadow(radius: 2)
                }
            }
            .clipShape(.rect(cornerRadius: 9))
            .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(.primary.opacity(0.12)))
        }
        .buttonStyle(.plain)
        .onDrag { NSItemProvider(contentsOf: item.url) ?? NSItemProvider() }
        .help(item.url.lastPathComponent)
    }
}

extension HotkeyAction {
    var shortTitle: String {
        switch self {
        case .captureRegion: "Region"
        case .captureWindow: "Window"
        case .captureFullscreen: "Full Screen"
        case .captureActiveWindow: "Active Window"
        case .captureLastRegion: "Last Region"
        case .recordScreen: "Record"
        case .recognizeText: "Text (OCR)"
        case .pickColor: "Color Picker"
        }
    }
}
