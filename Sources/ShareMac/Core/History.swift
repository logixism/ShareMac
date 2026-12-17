import AppKit

struct HistoryItem: Codable, Identifiable, Hashable {
    enum Kind: String, Codable { case image, video }
    var id = UUID()
    var date: Date
    var path: String
    var kind: Kind
    var width: Int
    var height: Int
    /// The app and window the capture shows.
    var appName: String?
    var windowTitle: String?
    /// Text and QR codes recognized in the image, so search finds it.
    var text: String?

    var url: URL { URL(fileURLWithPath: path) }
    var exists: Bool { FileManager.default.fileExists(atPath: path) }
    var context: CaptureContext { CaptureContext(appName: appName ?? "", windowTitle: windowTitle ?? "") }

    /// "Safari — Apple", or whichever of the two is known.
    var source: String? {
        let parts = [appName, windowTitle].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " — ")
    }

    private static let searchOptions: String.CompareOptions = [.caseInsensitive, .diacriticInsensitive]

    /// True when the file name, app, window title or recognized text contains `query`.
    func matches(_ query: String) -> Bool {
        [url.lastPathComponent, appName, windowTitle, text].contains { $0?.range(of: query, options: Self.searchOptions) != nil }
    }

    /// The recognized text around the first match of `query`, to show why the item was found.
    func textSnippet(matching query: String) -> String? {
        guard let text, let match = text.range(of: query, options: Self.searchOptions) else { return nil }
        let start = text.index(match.lowerBound, offsetBy: -30, limitedBy: text.startIndex) ?? text.startIndex
        let end = text.index(match.upperBound, offsetBy: 30, limitedBy: text.endIndex) ?? text.endIndex
        let excerpt = text[start..<end].replacingOccurrences(of: "\n", with: " ")
        return (start > text.startIndex ? "…" : "") + excerpt + (end < text.endIndex ? "…" : "")
    }
}

/// Persistent list of saved captures and recordings.
@MainActor
final class History: ObservableObject {
    static let shared = History()
    @Published private(set) var items: [HistoryItem] = []
    /// Keeps history.json small even when captures are full of text.
    private static let maxTextLength = 10_000

    private let storeURL: URL = {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
            .appendingPathComponent("ShareMac", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir.appendingPathComponent("history.json")
    }()

    private init() {
        if let data = try? Data(contentsOf: storeURL) {
            let decoder = JSONDecoder()
            decoder.dateDecodingStrategy = .iso8601
            items = (try? decoder.decode([HistoryItem].self, from: data)) ?? []
        }
        items.removeAll { !$0.exists }
    }

    /// Records a saved capture. With `image`, the text in it is recognized in the background and made searchable.
    func add(url: URL, kind: HistoryItem.Kind, pixelSize: CGSize, context: CaptureContext, image: CGImage? = nil) {
        items.removeAll { $0.path == url.path }
        let item = HistoryItem(date: Date(), path: url.path, kind: kind, width: Int(pixelSize.width), height: Int(pixelSize.height),
                               appName: context.appName.isEmpty ? nil : context.appName,
                               windowTitle: context.windowTitle.isEmpty ? nil : context.windowTitle)
        items.insert(item, at: 0)
        if items.count > 500 { items.removeLast(items.count - 500) }
        persist()
        guard let image, Preferences.shared.historyIndexText else { return }
        Task {
            let result = await TextRecognition.recognize(image, priority: .utility)
            let text = ([result.text] + result.codes).filter { !$0.isEmpty }.joined(separator: "\n")
            guard !text.isEmpty, let index = items.firstIndex(where: { $0.id == item.id }) else { return }
            items[index].text = String(text.prefix(Self.maxTextLength))
            persist()
        }
    }

    /// The app and window recorded for the capture saved at `url`.
    func context(for url: URL) -> CaptureContext {
        items.first { $0.path == url.path }?.context ?? CaptureContext()
    }

    func remove(_ item: HistoryItem, trashFile: Bool) {
        items.removeAll { $0.id == item.id }
        if trashFile { try? FileManager.default.trashItem(at: item.url, resultingItemURL: nil) }
        persist()
    }

    func clear() {
        items.removeAll()
        persist()
    }

    private func persist() {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        if let data = try? encoder.encode(items) { try? data.write(to: storeURL, options: .atomic) }
    }
}
