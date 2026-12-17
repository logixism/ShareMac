import Foundation

/// Where an upload goes: the S3-compatible bucket, or one of the imported custom uploaders.
enum UploadDestination: Hashable, Codable {
    case s3
    case custom(UUID)
}

extension UploadKind {
    /// What the destination picker for this kind is called.
    var title: String {
        switch self {
        case .image: "Images"
        case .text: "Text"
        case .file: "Files and recordings"
        case .urlShortener: "URL shortener"
        }
    }
}

extension S3Config {
    /// Enough is filled in to try an upload.
    var isConfigured: Bool { !endpoint.isEmpty && !bucket.isEmpty && !accessKeyID.isEmpty }
}

/// The user's upload destinations, and which one each kind of upload uses.
@MainActor
final class UploadDestinations: ObservableObject {
    static let shared = UploadDestinations()

    /// An imported ShareX custom uploader (`.sxcu`).
    struct Custom: Identifiable, Codable, Equatable {
        var id = UUID()
        var uploader: CustomUploader
    }

    struct Selection: Codable, Equatable {
        var image: UploadDestination?
        var text: UploadDestination?
        var file: UploadDestination?
        var urlShortener: UploadDestination?

        subscript(kind: UploadKind) -> UploadDestination? {
            get {
                switch kind {
                case .image: image
                case .text: text
                case .file: file
                case .urlShortener: urlShortener
                }
            }
            set {
                switch kind {
                case .image: image = newValue
                case .text: text = newValue
                case .file: file = newValue
                case .urlShortener: urlShortener = newValue
                }
            }
        }
    }

    /// What uploads.json holds. Custom uploaders carry their tokens, as the .sxcu files do;
    /// the S3 secret is kept in the keychain instead.
    private struct Stored: Codable {
        var custom: [Custom]
        var s3: S3Config
        var selection: Selection
    }

    @Published private(set) var custom: [Custom]
    @Published var s3: S3Config {
        didSet {
            guard s3 != oldValue else { return }
            // A bucket that just became usable takes over every kind of upload that has no destination yet.
            if s3.isConfigured, !oldValue.isConfigured { choose(.s3, whereUnset: [.image, .text, .file]) } else { persist() }
        }
    }
    @Published var selection: Selection { didSet { if selection != oldValue { persist() } } }

    private static let s3SecretAccount = "s3-secret-access-key"
    private static let noBucket = S3Config(endpoint: "", region: "us-east-1", bucket: "", accessKeyID: "", keyPrefix: "",
                                           publicBaseURL: "", usePathStyle: true, publicReadACL: false)
    private let storeURL = AppSupport.directory.appendingPathComponent("uploads.json")

    private init() {
        let stored = (try? Data(contentsOf: storeURL)).flatMap { try? JSONDecoder().decode(Stored.self, from: $0) }
        custom = stored?.custom ?? []
        s3 = stored?.s3 ?? Self.noBucket
        selection = stored?.selection ?? Selection()
    }

    /// The S3 secret access key, read from the keychain on demand.
    var s3Secret: String {
        get { Keychain.string(for: Self.s3SecretAccount) ?? "" }
        set { Keychain.set(newValue, for: Self.s3SecretAccount) }
    }

    /// Adds an uploader, or updates the one with the same name and request URL. It becomes the
    /// destination for the kinds it is meant for that have none yet.
    @discardableResult
    func add(_ uploader: CustomUploader) -> Custom {
        let entry: Custom
        if let index = custom.firstIndex(where: { $0.uploader.name == uploader.name && $0.uploader.requestURL == uploader.requestURL }) {
            custom[index].uploader = uploader
            entry = custom[index]
        } else {
            entry = Custom(uploader: uploader)
            custom.append(entry)
        }
        choose(.custom(entry.id), whereUnset: uploader.kinds)
        return entry
    }

    func remove(_ id: UUID) {
        custom.removeAll { $0.id == id }
        var updated = selection
        for kind in UploadKind.allCases where updated[kind] == .custom(id) { updated[kind] = nil }
        if updated != selection { selection = updated } else { persist() }
    }

    /// Forgets the bucket, its secret key, and every choice that pointed at it.
    func removeS3() {
        s3Secret = ""
        var updated = selection
        for kind in UploadKind.allCases where updated[kind] == .s3 { updated[kind] = nil }
        selection = updated
        s3 = Self.noBucket
    }

    /// The destinations that can take `kind`, for the pickers.
    func options(for kind: UploadKind) -> [UploadDestination] {
        let bucket: [UploadDestination] = kind != .urlShortener && s3.isConfigured ? [.s3] : []
        // An uploader that does not say what it is for can be picked for anything, as in ShareX.
        return bucket + custom.filter { $0.uploader.kinds.isEmpty || $0.uploader.kinds.contains(kind) }.map { .custom($0.id) }
    }

    func name(of destination: UploadDestination) -> String {
        switch destination {
        case .s3: "S3 bucket \(s3.bucket)"
        case .custom(let id): custom.first { $0.id == id }?.uploader.displayName ?? "Removed uploader"
        }
    }

    /// Where `kind` uploads go. Images and text fall back to the destination for files.
    func destination(for kind: UploadKind) -> UploadDestination? {
        if let chosen = selection[kind], options(for: kind).contains(chosen) { return chosen }
        return kind == .image || kind == .text ? destination(for: .file) : nil
    }

    /// True when captures can be uploaded somewhere.
    var canUpload: Bool { destination(for: .image) != nil || destination(for: .file) != nil }

    func upload(_ input: UploadInput, to destination: UploadDestination, progress: UploadProgress? = nil) async throws -> UploadResult {
        switch destination {
        case .s3:
            var config = s3
            // The folder may use name codes, e.g. "shots/%y/%mo".
            config.keyPrefix = NamePattern.folders(s3.keyPrefix, NamePattern.Values()).joined(separator: "/")
            return try await config.upload(input, secretAccessKey: s3Secret, progress: progress)
        case .custom(let id):
            guard let uploader = custom.first(where: { $0.id == id })?.uploader else {
                throw UploadError.configuration("That uploader was removed.")
            }
            return try await uploader.upload(input, progress: progress)
        }
    }

    private func choose(_ destination: UploadDestination, whereUnset kinds: Set<UploadKind>) {
        var updated = selection
        for kind in kinds where updated[kind] == nil { updated[kind] = destination }
        if updated != selection { selection = updated } else { persist() }
    }

    private func persist() {
        guard let data = try? JSONEncoder().encode(Stored(custom: custom, s3: s3, selection: selection)) else { return }
        do {
            try data.write(to: storeURL, options: .atomic)
        } catch {
            NSLog("ShareMac: couldn't save upload destinations: \(error)")
        }
    }
}
