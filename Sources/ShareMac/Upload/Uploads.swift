import AppKit
import UniformTypeIdentifiers

extension URL {
    /// `link` as a web address, or nil for anything that is not http(s). Links come back from
    /// servers, so only these are ever opened.
    init?(webLink link: String) {
        guard let url = URL(string: link), let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              url.host?.isEmpty == false else { return nil }
        self = url
    }
}

/// Runs uploads: finds the destination, shows progress, then does the after-upload tasks.
@MainActor
final class Uploads: ObservableObject {
    static let shared = Uploads()

    /// Uploads in flight; several can run when captures follow each other quickly.
    @Published private var batches: [UUID: Task<Void, Never>] = [:]
    var isUploading: Bool { !batches.isEmpty }

    /// One thing to upload.
    private struct Job {
        var input: UploadInput
        var kind: UploadKind
        /// The local copy, when there is one.
        var file: URL?
        /// How history lists it.
        var historyKind: HistoryItem.Kind
        var pixelSize = CGSize.zero
        var context = CaptureContext()
    }

    /// Text files up to this size go to the text destination, which gets their content.
    private static let maxTextBytes = 1 << 20

    // MARK: What to upload

    /// Uploads a capture: its saved file when there is one, else the image itself. `completion` hears
    /// whether a link came back.
    func upload(capture image: CGImage, scale: CGFloat, file: URL?, context: CaptureContext, askForDestination: Bool = false,
                completion: ((Bool) -> Void)? = nil) {
        let size = CGSize(width: image.width, height: image.height)
        if let file {
            run([job(for: file, context: context, pixelSize: size)], askForDestination: askForDestination, completion: completion)
            return
        }
        let prefs = Preferences.shared
        guard let data = ImageExport.data(image, scale: scale, format: prefs.imageFormat, quality: prefs.jpegQuality) else {
            HUD.show("Couldn't prepare the image for upload", symbol: "exclamationmark.triangle", duration: 4)
            completion?(false)
            return
        }
        let name = ImageExport.suggestedName(ext: prefs.imageFormat.fileExtension, context: context, pixelSize: size)
        let input = UploadInput(source: .data(data), fileName: remoteName(for: name, context: context, pixelSize: size),
                                mimeType: Self.mimeType(of: name), input: "")
        run([Job(input: input, kind: .image, historyKind: .image, pixelSize: size, context: context)],
            askForDestination: askForDestination, completion: completion)
    }

    /// Uploads files from disk, one after the other. Folders are left out. `askForDestination` opens the
    /// settings when there is nowhere to upload to; uploads the user did not start by hand leave it off.
    /// `completion` hears whether every file got its link.
    func upload(files: [URL], askForDestination: Bool = true, completion: ((Bool) -> Void)? = nil) {
        let files = files.filter { (try? $0.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true }
        guard !files.isEmpty else {
            HUD.show("Nothing to upload", symbol: "exclamationmark.triangle")
            completion?(false)
            return
        }
        run(files.map { job(for: $0, context: History.shared.context(for: $0)) }, askForDestination: askForDestination,
            completion: completion)
    }

    func chooseFiles() {
        NSApp.activate()
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.canChooseDirectories = false
        panel.prompt = "Upload"
        panel.message = "Choose files to upload"
        guard panel.runModal() == .OK else { return }
        upload(files: panel.urls)
    }

    /// Uploads what is on the clipboard: copied files, an image, or text. A web address is shortened
    /// instead when a URL shortener is set up.
    func uploadClipboard() {
        let pasteboard = NSPasteboard.general
        if let files = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
           !files.isEmpty {
            upload(files: files)
        } else if let image = Self.imageData(on: pasteboard) {
            let name = ImageExport.suggestedName(ext: "png", pixelSize: .zero)
            let input = UploadInput(source: .data(image), fileName: remoteName(for: name), mimeType: "image/png", input: "")
            run([Job(input: input, kind: .image, historyKind: .image)], askForDestination: true)
        } else if let text = pasteboard.string(forType: .string), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if URL(webLink: trimmed) != nil, let shortener = UploadDestinations.shared.destination(for: .urlShortener) {
                shorten(trimmed, with: shortener)
            } else {
                let name = ImageExport.suggestedName(ext: "txt", pixelSize: .zero)
                let input = UploadInput(source: .data(Data(text.utf8)), fileName: remoteName(for: name), mimeType: "text/plain",
                                        input: text)
                run([Job(input: input, kind: .text, historyKind: .file)], askForDestination: true)
            }
        } else {
            HUD.show("Nothing on the clipboard to upload", symbol: "exclamationmark.triangle")
        }
    }

    func cancelAll() {
        batches.values.forEach { $0.cancel() }
    }

    // MARK: Running

    private func run(_ jobs: [Job], askForDestination: Bool, completion: ((Bool) -> Void)? = nil) {
        let destinations = UploadDestinations.shared
        if let kind = jobs.map(\.kind).first(where: { destinations.destination(for: $0) == nil }) {
            HUD.show("Choose where \(kind.title.lowercased()) are uploaded in Settings › Upload",
                     symbol: "exclamationmark.triangle", duration: 4)
            if askForDestination { SettingsWindow.show(.upload) }
            completion?(false)
            return
        }
        let id = UUID()
        batches[id] = Task {
            defer { batches[id] = nil }
            var links: [String] = []
            var failure: String?
            for (index, job) in jobs.enumerated() {
                guard let destination = destinations.destination(for: job.kind) else { break }
                let title = jobs.count > 1 ? "Uploading \(index + 1) of \(jobs.count)…" : "Uploading…"
                let meter = HUD.showProgress(title, symbol: "arrow.up.circle")
                do {
                    var result = try await destinations.upload(job.input, to: destination) { fraction in
                        Task { @MainActor in meter.fraction = fraction }
                    }
                    try Task.checkCancellation()
                    if Preferences.shared.shortenLinkAfterUpload,
                       let shortener = destinations.destination(for: .urlShortener) {
                        do {
                            result.url = try await destinations.upload(Self.shortenInput(result.url), to: shortener).url
                        } catch {
                            NSLog("ShareMac: couldn't shorten \(result.url): \(error)")
                            failure = "The link could not be shortened"
                        }
                    }
                    History.shared.recordUpload(result, file: job.file, kind: job.historyKind, pixelSize: job.pixelSize,
                                                context: job.context)
                    links.append(result.url)
                } catch {
                    if Task.isCancelled || (error as? URLError)?.code == .cancelled {
                        HUD.show("Upload cancelled", symbol: "xmark.circle")
                        completion?(false)
                        return
                    }
                    NSLog("ShareMac: upload of \(job.input.fileName) failed: \(error)")
                    failure = error.localizedDescription
                    break
                }
            }
            finish(links: links, of: jobs.count, failure: failure)
            completion?(links.count == jobs.count)
        }
    }

    /// The after-upload tasks, then one message that says how it went.
    private func finish(links: [String], of count: Int, failure: String?) {
        guard !links.isEmpty else {
            HUD.show("Upload failed: \(failure ?? "no link came back")", symbol: "exclamationmark.triangle", duration: 5)
            return
        }
        let prefs = Preferences.shared
        if prefs.copyLinkAfterUpload { Clipboard.copy(links.joined(separator: "\n")) }
        if prefs.openLinkAfterUpload { links.compactMap(URL.init(webLink:)).forEach { NSWorkspace.shared.open($0) } }
        if prefs.showQRAfterUpload { QRCodeWindow.show(links[0]) }
        let done = count > 1 ? "Uploaded \(links.count) of \(count)" : "Uploaded"
        let copied = prefs.copyLinkAfterUpload ? (links.count > 1 ? ", links copied" : ", link copied") : ""
        if let failure {
            HUD.show("\(done)\(copied). \(failure)", symbol: "exclamationmark.triangle", duration: 5)
        } else {
            HUD.show(done + copied, symbol: "link")
        }
    }

    private func shorten(_ link: String, with shortener: UploadDestination) {
        let id = UUID()
        batches[id] = Task {
            defer { batches[id] = nil }
            HUD.show("Shortening…", symbol: "link", duration: 60)
            do {
                let short = try await UploadDestinations.shared.upload(Self.shortenInput(link), to: shortener).url
                Clipboard.copy(short)
                HUD.show("Short link copied", symbol: "link")
            } catch {
                guard !Task.isCancelled else {
                    HUD.hide()
                    return
                }
                NSLog("ShareMac: couldn't shorten \(link): \(error)")
                HUD.show("Couldn't shorten the link: \(error.localizedDescription)", symbol: "exclamationmark.triangle", duration: 5)
            }
        }
    }

    // MARK: Building jobs

    private func job(for file: URL, context: CaptureContext, pixelSize: CGSize = .zero) -> Job {
        let type = UTType(filenameExtension: file.pathExtension)
        var kind = UploadKind.file
        var historyKind = HistoryItem.Kind.file
        var text = ""
        if type?.conforms(to: .image) == true {
            kind = .image
            historyKind = .image
        } else if type?.conforms(to: .movie) == true {
            historyKind = .video
        } else if type?.conforms(to: .text) == true,
                  let size = (try? file.resourceValues(forKeys: [.fileSizeKey]))?.fileSize, size <= Self.maxTextBytes,
                  let content = try? String(contentsOf: file, encoding: .utf8), !content.isEmpty {
            // Text destinations (pastebins) take the content itself.
            kind = .text
            text = content
        }
        let name = remoteName(for: file.lastPathComponent, context: context, pixelSize: pixelSize)
        return Job(input: UploadInput(source: .file(file), fileName: name, mimeType: Self.mimeType(of: name), input: text),
                   kind: kind, file: file, historyKind: historyKind, pixelSize: pixelSize, context: context)
    }

    /// The name the file gets on the server: from the upload name pattern when one is set, else its own.
    private func remoteName(for name: String, context: CaptureContext = CaptureContext(), pixelSize: CGSize = .zero) -> String {
        let prefs = Preferences.shared
        guard !prefs.uploadNamePattern.trimmingCharacters(in: .whitespaces).isEmpty else { return name }
        let values = NamePattern.Values(context: context, pixelSize: pixelSize, index: prefs.nameIndex)
        let base = NamePattern.fileName(prefs.uploadNamePattern, values)
        let ext = (name as NSString).pathExtension
        return ext.isEmpty ? base : "\(base).\(ext)"
    }

    private static func shortenInput(_ link: String) -> UploadInput {
        UploadInput(source: .none, fileName: "", mimeType: "", input: link)
    }

    private static func mimeType(of name: String) -> String {
        UTType(filenameExtension: (name as NSString).pathExtension)?.preferredMIMEType ?? "application/octet-stream"
    }

    /// The image on the pasteboard as PNG data.
    private static func imageData(on pasteboard: NSPasteboard) -> Data? {
        if let png = pasteboard.data(forType: .png) { return png }
        guard let tiff = pasteboard.data(forType: .tiff) else { return nil }
        return NSBitmapImageRep(data: tiff)?.representation(using: .png, properties: [:])
    }
}
