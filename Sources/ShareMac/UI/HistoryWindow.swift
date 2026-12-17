import AppKit
import QuickLookThumbnailing
import SwiftUI

/// Async QuickLook thumbnail for a file, cached in memory.
struct FileThumbnail: View {
    let url: URL
    let size: CGSize

    @ViewState private var image: NSImage?
    private static let cache = NSCache<NSString, NSImage>()

    var body: some View {
        ZStack {
            if let image {
                Image(nsImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fill)
            } else {
                Rectangle().fill(.quaternary)
            }
        }
        .frame(width: size.width, height: size.height)
        .clipped()
        .task(id: url) { await load() }
    }

    private func load() async {
        let key = "\(url.path)@\(Int(size.width))x\(Int(size.height))" as NSString
        if let cached = Self.cache.object(forKey: key) {
            image = cached
            return
        }
        let request = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: size.width * 2, height: size.height * 2),
                                                   scale: NSScreen.main?.backingScaleFactor ?? 2, representationTypes: .thumbnail)
        guard let rep = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: request) else { return }
        Self.cache.setObject(rep.nsImage, forKey: key)
        image = rep.nsImage
    }
}

@MainActor
enum HistoryWindow {
    private static var window: NSWindow?

    static func show() {
        NSApp.activate()
        if let window {
            window.makeKeyAndOrderFront(nil)
            return
        }
        let hosting = NSHostingController(rootView: HistoryView())
        hosting.sceneBridgingOptions = [.toolbars, .title]
        let window = NSWindow(contentViewController: hosting)
        window.title = "Capture History"
        window.styleMask = [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView]
        window.toolbarStyle = .unified
        window.setContentSize(CGSize(width: 860, height: 600))
        window.minSize = CGSize(width: 520, height: 360)
        window.isReleasedWhenClosed = false
        window.setFrameAutosaveName("ShareMacHistory")
        window.center()
        window.makeKeyAndOrderFront(nil)
        self.window = window
    }
}

private enum HistoryFilter: String, CaseIterable, Identifiable {
    case all = "All", images = "Images", videos = "Recordings", uploads = "Uploads"
    var id: String { rawValue }
}

private struct HistoryView: View {
    @ObservedObject private var history = History.shared
    @ViewState private var search = ""
    @ViewState private var filter: HistoryFilter = .all
    @ViewState private var confirmClear = false

    private var items: [HistoryItem] {
        history.items.filter { item in
            switch filter {
            case .all: true
            case .images: item.kind == .image
            case .videos: item.kind == .video
            case .uploads: item.remoteURL != nil
            }
        }.filter { search.isEmpty || $0.matches(search) }
    }

    var body: some View {
        Group {
            if items.isEmpty {
                ContentUnavailableView {
                    Label(history.items.isEmpty ? "No Captures Yet" : "No Matches", systemImage: "photo.on.rectangle.angled")
                } description: {
                    Text(history.items.isEmpty ? "Screenshots and recordings you save with ShareMac appear here." : "Try a different search.")
                }
            } else {
                ScrollView {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 200, maximum: 280), spacing: 16)], spacing: 16) {
                        ForEach(items) { item in HistoryCard(item: item, search: search) }
                    }
                    .padding(20)
                }
            }
        }
        .frame(minWidth: 520, minHeight: 360)
        .searchable(text: $search, placement: .toolbar, prompt: "Search names, apps, windows and text")
        .toolbar {
            ToolbarItem(placement: .principal) {
                Picker("Show", selection: $filter) {
                    ForEach(HistoryFilter.allCases) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
            }
            ToolbarItem {
                Button { NSWorkspace.shared.open(Preferences.shared.saveFolder) } label: {
                    Label("Open Folder", systemImage: "folder")
                }
                .help("Open the capture folder")
            }
            ToolbarItem {
                Button { confirmClear = true } label: {
                    Label("Clear History", systemImage: "trash")
                }
                .help("Clear history (files are kept)")
                .disabled(history.items.isEmpty)
            }
        }
        .confirmationDialog("Clear the capture history?", isPresented: $confirmClear) {
            Button("Clear History", role: .destructive) { history.clear() }
        } message: {
            Text("Files stay in your capture folder.")
        }
    }
}

private struct HistoryCard: View {
    let item: HistoryItem
    /// The current search, to show the recognized text it matched.
    let search: String
    @ViewState private var hovering = false

    var body: some View {
        // An upload can outlive its local copy; the file actions only make sense while that is there.
        let hasFile = item.exists
        VStack(alignment: .leading, spacing: 8) {
            ZStack {
                Group {
                    if hasFile {
                        FileThumbnail(url: item.url, size: CGSize(width: 240, height: 150))
                    } else {
                        Rectangle().fill(.quaternary)
                        Image(systemName: "icloud")
                            .font(.system(size: 30))
                            .foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity)
                .frame(height: 150)
                .clipShape(.rect(cornerRadius: 12))
                if item.kind == .video, hasFile {
                    Image(systemName: "play.circle.fill")
                        .font(.system(size: 30))
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, .black.opacity(0.4))
                }
                if hovering {
                    GlassContainer(spacing: 6) {
                        HStack(spacing: 6) { actions(hasFile: hasFile) }
                    }
                    .frame(maxHeight: .infinity, alignment: .bottom)
                    .padding(8)
                    .transition(.opacity.combined(with: .scale(scale: 0.95)))
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    if item.remoteURL != nil {
                        Image(systemName: "link")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(.tint)
                            .help("Uploaded")
                    }
                    Text(item.title)
                        .font(.system(size: 12, weight: .medium))
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Text(details)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                if let snippet = item.textSnippet(matching: search) {
                    Label(snippet, systemImage: "text.magnifyingglass")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                } else if let source = item.source {
                    Text(source)
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            .padding(.horizontal, 4)
        }
        .padding(8)
        .glassBackground(in: .rect(cornerRadius: 18))
        .onHover { h in withAnimation(.easeOut(duration: 0.15)) { hovering = h } }
        .onTapGesture(count: 2) { open() }
        .onDrag {
            if hasFile { return NSItemProvider(contentsOf: item.url) ?? NSItemProvider() }
            return NSItemProvider(object: (item.remoteURL ?? "") as NSString)
        }
        .contextMenu {
            Button("Open") { open() }
            if hasFile {
                if item.kind == .image {
                    Button("Annotate") { AppServices.shared.openInEditor(item.url) }
                    Button("Copy Image") { copyImage() }
                    Button("Pin to Screen") { pin() }
                }
                Button("Copy File") { Clipboard.copy(fileURL: item.url) }
                Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([item.url]) }
            }
            if let text = item.text {
                Button("Copy Recognized Text") { Clipboard.copy(text) }
            }
            Divider()
            if let link = item.remoteURL {
                Button("Copy Link") { copyLink(link) }
                if let url = URL(webLink: link) {
                    Button("Open Link") { NSWorkspace.shared.open(url) }
                }
                if let deletion = item.deletionURL.flatMap(URL.init(webLink:)) {
                    Button("Open Deletion Link") { NSWorkspace.shared.open(deletion) }
                }
            }
            if hasFile {
                Button(item.remoteURL == nil ? "Upload" : "Upload Again") { Uploads.shared.upload(files: [item.url]) }
            }
            Divider()
            Button("Remove from History") { History.shared.remove(item, trashFile: false) }
            if hasFile {
                Button("Move to Trash", role: .destructive) { History.shared.remove(item, trashFile: true) }
            }
        }
    }

    private var details: String {
        let date = item.date.formatted(date: .abbreviated, time: .shortened)
        return item.width > 0 ? "\(date) · \(item.width)×\(item.height)" : date
    }

    @ViewBuilder private func actions(hasFile: Bool) -> some View {
        if hasFile {
            if item.kind == .image {
                CardButton(symbol: "doc.on.doc", help: "Copy") { copyImage() }
                CardButton(symbol: "pencil.and.scribble", help: "Annotate") { AppServices.shared.openInEditor(item.url) }
                CardButton(symbol: "pin", help: "Pin to Screen") { pin() }
            } else {
                CardButton(symbol: "play.fill", help: "Open") { open() }
            }
        }
        if let link = item.remoteURL {
            CardButton(symbol: "link", help: "Copy Link") { copyLink(link) }
        } else {
            CardButton(symbol: "folder", help: "Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([item.url]) }
        }
        if hasFile {
            CardButton(symbol: "trash", help: "Move to Trash") { History.shared.remove(item, trashFile: true) }
        } else {
            CardButton(symbol: "trash", help: "Remove from History") { History.shared.remove(item, trashFile: false) }
        }
    }

    /// Opens the file, or the link when there is no local copy.
    private func open() {
        if item.exists {
            NSWorkspace.shared.open(item.url)
        } else if let link = item.remoteURL.flatMap(URL.init(webLink:)) {
            NSWorkspace.shared.open(link)
        }
    }

    private func copyLink(_ link: String) {
        Clipboard.copy(link)
        HUD.show("Link copied", symbol: "link")
    }

    private func copyImage() {
        guard let (image, scale) = ImageExport.load(item.url) else { return }
        Clipboard.copy(image, scale: scale)
        HUD.show("Copied to clipboard", symbol: "doc.on.clipboard")
    }

    private func pin() {
        guard let (image, scale) = ImageExport.load(item.url) else { return }
        PinController.show(image: image, scale: scale, frame: nil)
    }
}

private struct CardButton: View {
    let symbol: String
    let help: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .semibold))
                .frame(width: 18, height: 18)
        }
        .glassButtonStyle()
        .buttonBorderShape(.circle)
        .help(help)
    }
}
