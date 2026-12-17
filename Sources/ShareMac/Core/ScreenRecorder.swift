import AppKit
import AVFoundation
import ScreenCaptureKit
import SwiftUI
import UniformTypeIdentifiers

/// Records a display or a region of it to MP4 (optionally converted to GIF) with ScreenCaptureKit.
@MainActor
final class ScreenRecorder: NSObject, ObservableObject {
    enum State { case idle, starting, recording, finishing }

    @Published private(set) var state: State = .idle
    @Published private(set) var startDate: Date?

    var isRecording: Bool { state == .recording }
    var isBusy: Bool { state != .idle }

    private var stream: SCStream?
    private var recordingOutput: SCRecordingOutput?
    private var movieURL: URL?
    private var pixelSize: CGSize = .zero
    private var context = CaptureContext()
    private var tasks = CaptureTasks()
    private var discard = false
    private var finalized = false
    private let frameSink = FrameSink()
    private let sampleQueue = DispatchQueue(label: "ShareMac.recording")
    private var hud: GlassPanel?
    private var frameWindow: NSWindow?

    func start(display: FrozenDisplay, rect: CGRect, context: CaptureContext, tasks: CaptureTasks) {
        guard state == .idle else { return }
        state = .starting
        self.context = context
        self.tasks = tasks
        Task {
            do {
                try await begin(display: display, rect: rect)
            } catch {
                cleanup()
                AppServices.shared.report(error)
            }
        }
    }

    private func begin(display: FrozenDisplay, rect: CGRect) async throws {
        let prefs = Preferences.shared
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
        guard let scDisplay = content.displays.first(where: { $0.displayID == display.display.displayID }) else {
            throw CaptureError.noDisplay
        }
        // Exclude ShareMac itself so the recording HUD and frame never show up in the video.
        let me = content.applications.filter { $0.processID == ProcessInfo.processInfo.processIdentifier }
        let filter = SCContentFilter(display: scDisplay, excludingApplications: me, exceptingWindows: [])
        let scale = CGFloat(filter.pointPixelScale)
        let isFullScreen = rect.size == display.frame.size

        let config = SCStreamConfiguration()
        if !isFullScreen { config.sourceRect = rect }
        let width = Int((rect.width * scale).rounded()) & ~1
        let height = Int((rect.height * scale).rounded()) & ~1
        config.width = max(2, width)
        config.height = max(2, height)
        config.minimumFrameInterval = CMTime(value: 1, timescale: CMTimeScale(max(1, prefs.recordingFPS)))
        config.showsCursor = prefs.recordCursor
        config.queueDepth = 6
        let wantsAudio = prefs.recordingFormat == .mp4
        config.capturesAudio = wantsAudio && prefs.recordSystemAudio
        config.captureMicrophone = wantsAudio && prefs.recordMicrophone
        pixelSize = CGSize(width: config.width, height: config.height)

        let url = FileManager.default.temporaryDirectory.appendingPathComponent("ShareMac-\(UUID().uuidString).mp4")
        let outputConfig = SCRecordingOutputConfiguration()
        outputConfig.outputURL = url
        outputConfig.outputFileType = .mp4
        outputConfig.videoCodecType = .h264
        let output = SCRecordingOutput(configuration: outputConfig, delegate: self)

        let stream = SCStream(filter: filter, configuration: config, delegate: self)
        try stream.addStreamOutput(frameSink, type: .screen, sampleHandlerQueue: sampleQueue)
        try stream.addRecordingOutput(output)
        try await stream.startCapture()

        self.stream = stream
        self.recordingOutput = output
        self.movieURL = url
        discard = false
        finalized = false
        startDate = Date()
        state = .recording
        if tasks.playSound { Sound.playBeginRecord() }
        showChrome(around: ScreenGeometry.global(rect, in: display.screen), on: display.screen, fullScreen: isFullScreen)
    }

    func stop(discard: Bool = false) {
        guard state == .recording, let stream else { return }
        self.discard = discard
        state = .finishing
        hideChrome()
        Task {
            do { try await stream.stopCapture() } catch { NSLog("ShareMac: stopCapture failed: \(error)") }
            // The recording output reports completion through its delegate; don't wait forever for it.
            try? await Task.sleep(for: .seconds(3))
            finishRecording()
        }
    }

    private func finishRecording() {
        guard !finalized, state == .finishing else { return }
        finalized = true
        let url = movieURL
        let discard = discard
        let size = pixelSize
        let context = context
        let tasks = tasks
        cleanup()
        guard let url else { return }
        if discard {
            try? FileManager.default.removeItem(at: url)
            HUD.show("Recording discarded", symbol: "trash")
            return
        }
        if tasks.playSound { Sound.playEndRecord() }
        Task { await deliver(movie: url, pixelSize: size, context: context, tasks: tasks) }
    }

    /// Moves the recording into the capture folder (as a GIF if that is the format), then runs its tasks.
    private func deliver(movie: URL, pixelSize: CGSize, context: CaptureContext, tasks: CaptureTasks) async {
        let prefs = Preferences.shared
        do {
            let final = try ImageExport.captureURL(ext: prefs.recordingFormat.rawValue, context: context, pixelSize: pixelSize)
            switch prefs.recordingFormat {
            case .mp4:
                try FileManager.default.moveItem(at: movie, to: final)
            case .gif:
                HUD.show("Creating GIF…", symbol: "hourglass", duration: 30)
                try await GIFConverter.convert(movie, to: final)
                try? FileManager.default.removeItem(at: movie)
                HUD.hide()
            }
            History.shared.add(url: final, kind: .video, pixelSize: pixelSize, context: context)
            AfterCapture.process(recording: final, context: context, tasks: tasks)
        } catch {
            AppServices.shared.report(error)
        }
    }

    private func cleanup() {
        stream = nil
        recordingOutput = nil
        movieURL = nil
        startDate = nil
        state = .idle
        hideChrome()
    }

    // MARK: HUD + frame

    private func showChrome(around rect: CGRect, on screen: NSScreen, fullScreen: Bool) {
        if !fullScreen {
            let frame = NSWindow(contentRect: rect.insetBy(dx: -3, dy: -3), styleMask: .borderless, backing: .buffered, defer: false)
            frame.isOpaque = false
            frame.backgroundColor = .clear
            frame.ignoresMouseEvents = true
            frame.hasShadow = false
            frame.level = .statusBar
            frame.isReleasedWhenClosed = false
            frame.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
            frame.contentView = RecordingFrameView()
            frame.orderFrontRegardless()
            frameWindow = frame
        }

        let panel = GlassPanel(rootView: RecordingHUDView(recorder: self))
        panel.level = .statusBar
        let size = panel.frame.size
        let visible = screen.visibleFrame
        var origin = CGPoint(x: rect.midX - size.width / 2, y: rect.maxY + 6)
        if origin.y + size.height > visible.maxY { origin.y = rect.minY - size.height - 6 }
        if origin.y < visible.minY || fullScreen { origin.y = visible.maxY - size.height - 8 }
        origin.x = min(max(visible.minX + 8, origin.x), visible.maxX - size.width - 8)
        panel.setFrameOrigin(origin)
        panel.orderFrontRegardless()
        hud = panel
    }

    private func hideChrome() {
        frameWindow?.orderOut(nil)
        frameWindow = nil
        hud?.orderOut(nil)
        hud = nil
    }
}

extension ScreenRecorder: SCStreamDelegate, SCRecordingOutputDelegate {
    nonisolated func stream(_ stream: SCStream, didStopWithError error: Error) {
        Task { @MainActor in
            guard self.state != .idle else { return }
            if self.state == .recording {
                self.state = .finishing
                self.hideChrome()
                AppServices.shared.report(error)
            }
            self.finishRecording()
        }
    }

    nonisolated func recordingOutputDidFinishRecording(_ recordingOutput: SCRecordingOutput) {
        Task { @MainActor in self.finishRecording() }
    }

    nonisolated func recordingOutput(_ recordingOutput: SCRecordingOutput, didFailWithError error: Error) {
        Task { @MainActor in
            AppServices.shared.report(error)
            self.discard = true
            if self.state == .recording { self.state = .finishing }
            self.finishRecording()
        }
    }
}

/// SCStream requires at least one stream output; frames are written by SCRecordingOutput.
private final class FrameSink: NSObject, SCStreamOutput {
    func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer, of type: SCStreamOutputType) {}
}

private final class RecordingFrameView: NSView {
    override func draw(_ dirtyRect: NSRect) {
        let path = NSBezierPath(rect: bounds.insetBy(dx: 1.5, dy: 1.5))
        path.lineWidth = 2
        path.setLineDash([6, 4], count: 2, phase: 0)
        NSColor.systemRed.withAlphaComponent(0.9).setStroke()
        path.stroke()
    }
}

private struct RecordingHUDView: View {
    @ObservedObject var recorder: ScreenRecorder
    @ViewState private var pulse = false

    var body: some View {
        GlassContainer(spacing: 8) {
            HStack(spacing: 8) {
                HStack(spacing: 8) {
                    Circle()
                        .fill(.red)
                        .frame(width: 10, height: 10)
                        .opacity(pulse ? 0.35 : 1)
                        .animation(.easeInOut(duration: 0.8).repeatForever(), value: pulse)
                        .onAppear { pulse = true }
                    if let start = recorder.startDate {
                        Text(start, style: .timer)
                            .font(.system(.body, design: .rounded).monospacedDigit().weight(.semibold))
                            .frame(minWidth: 44, alignment: .leading)
                    }
                }
                .padding(.horizontal, 14)
                .frame(height: 38)
                .glassBackground(in: .capsule)

                Button { recorder.stop() } label: {
                    Label("Stop", systemImage: "stop.fill")
                        .font(.body.weight(.semibold))
                        .padding(.horizontal, 6)
                        .frame(height: 26)
                }
                .glassProminentButtonStyle()
                .tint(.red)
                .help("Stop and save the recording")

                Button { recorder.stop(discard: true) } label: {
                    Image(systemName: "xmark")
                        .font(.body.weight(.semibold))
                        .frame(width: 26, height: 26)
                }
                .glassButtonStyle()
                .buttonBorderShape(.circle)
                .help("Discard recording")
            }
        }
        .padding(12)
        .fixedSize()
    }
}

/// Converts a movie into a looping GIF.
enum GIFConverter {
    static func convert(_ movie: URL, to gif: URL, fps: Double = 15, maxDimension: CGFloat = 960) async throws {
        let asset = AVURLAsset(url: movie)
        let duration = try await asset.load(.duration).seconds
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        generator.requestedTimeToleranceBefore = .zero
        generator.requestedTimeToleranceAfter = .zero
        generator.maximumSize = CGSize(width: maxDimension, height: maxDimension)
        let count = max(1, Int(duration * fps))
        guard let dest = CGImageDestinationCreateWithURL(gif as CFURL, UTType.gif.identifier as CFString, count, nil) else {
            throw CocoaError(.fileWriteUnknown)
        }
        CGImageDestinationSetProperties(dest, [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: 0]] as CFDictionary)
        let frameProps = [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFDelayTime: 1 / fps]] as CFDictionary
        for i in 0..<count {
            let time = CMTime(seconds: Double(i) / fps, preferredTimescale: 600)
            let (image, _) = try await generator.image(at: time)
            CGImageDestinationAddImage(dest, image, frameProps)
        }
        guard CGImageDestinationFinalize(dest) else { throw CocoaError(.fileWriteUnknown) }
    }
}
