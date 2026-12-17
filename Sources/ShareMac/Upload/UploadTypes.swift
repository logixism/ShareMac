import Foundation

enum UploadKind: String, Codable, CaseIterable, Sendable {
    case image, text, file, urlShortener
}

struct UploadInput: Sendable {
    enum Source: Sendable {
        case file(URL), data(Data), none
    }

    /// Bytes to send; `.none` when only shortening a URL.
    var source: Source
    /// e.g. "Shot.png"; value of `{filename}`.
    var fileName: String
    /// e.g. "image/png".
    var mimeType: String
    /// Value of `{input}`: the text being uploaded or the URL being shortened; "" otherwise.
    var input: String
}

struct UploadResult: Codable, Equatable, Sendable {
    var url: String
    var thumbnailURL: String?
    var deletionURL: String?
}

/// Fraction 0...1 of the request body sent so far; called on an arbitrary thread.
typealias UploadProgress = @Sendable (Double) -> Void

enum UploadError: LocalizedError {
    /// The uploader definition cannot be read.
    case invalidUploader(String)
    /// A required setting is missing or cannot be used for this upload; the text is ready to show.
    case configuration(String)
    /// The uploader uses a syntax function that needs UI the engine does not have, e.g. `select`.
    case unsupportedFunction(String)
    /// Unknown or malformed custom uploader syntax.
    case syntax(String)
    /// The upload needs bytes but the input carries none.
    case missingData
    /// The server answered, but the response could not be interpreted.
    case invalidResponse(String)
    /// The server refused the upload or returned no link; the message is ready to show.
    case rejected(status: Int, message: String)

    var errorDescription: String? {
        switch self {
        case .invalidUploader(let detail): "Invalid uploader: \(detail)"
        case .configuration(let detail): detail
        case .unsupportedFunction(let name): "The uploader uses {\(name)}, which is not supported."
        case .syntax(let detail): "Uploader syntax error: \(detail)"
        case .missingData: "There is nothing to upload."
        case .invalidResponse(let detail): "Unexpected server response: \(detail)"
        case .rejected(_, let message): message
        }
    }
}

/// Body of an outgoing request.
enum UploadBody: Sendable {
    case none
    case data(Data)
    /// Streamed from disk, never loaded into memory.
    case file(URL)
}

/// A completed HTTP exchange.
struct UploadResponse: Sendable {
    let http: HTTPURLResponse
    let data: Data
    /// Body decoded with the charset the server declared, UTF-8 otherwise, without a leading BOM.
    let text: String

    init(http: HTTPURLResponse, data: Data) {
        self.http = http
        self.data = data
        var text = Self.decode(data, charset: http.textEncodingName)
        if text.unicodeScalars.first == "\u{FEFF}" {
            text.unicodeScalars.removeFirst()
        }
        self.text = text
    }

    var status: Int { http.statusCode }
    var isSuccess: Bool { (200..<300).contains(http.statusCode) }

    /// Status code plus a short excerpt of the body, for error messages.
    var summary: String {
        let excerpt = text.prefix(400).split(whereSeparator: \.isWhitespace).joined(separator: " ").prefix(200)
        return excerpt.isEmpty ? "HTTP \(status)" : "HTTP \(status): \(excerpt)"
    }

    private static func decode(_ data: Data, charset: String?) -> String {
        if let charset {
            let charsetID = CFStringConvertIANACharSetNameToEncoding(charset as CFString)
            let encoding = String.Encoding(rawValue: CFStringConvertEncodingToNSStringEncoding(charsetID))
            if charsetID != kCFStringEncodingInvalidId, let text = String(data: data, encoding: encoding) {
                return text
            }
        }
        return String(decoding: data, as: UTF8.self)
    }
}

/// Sends upload requests and reports body progress.
enum UploadTransport {
    static func send(_ request: URLRequest, body: UploadBody, session: URLSession,
                     progress: UploadProgress?) async throws -> UploadResponse {
        let delegate = progress.map(ProgressDelegate.init)
        let (data, response): (Data, URLResponse)
        switch body {
        case .none:
            (data, response) = try await session.data(for: request, delegate: delegate)
        case .data(let payload):
            (data, response) = try await session.upload(for: request, from: payload, delegate: delegate)
        case .file(let url):
            (data, response) = try await session.upload(for: request, fromFile: url, delegate: delegate)
        }
        guard let http = response as? HTTPURLResponse else {
            throw UploadError.invalidResponse("The server did not answer over HTTP.")
        }
        return UploadResponse(http: http, data: data)
    }

    /// Sends `form` as the request body. A file part read from disk is spooled, together with the fields, into a
    /// temporary file that is streamed and then removed, so the file is never held in memory.
    static func send(_ request: URLRequest, form: MultipartForm, session: URLSession,
                     progress: UploadProgress?) async throws -> UploadResponse {
        guard case .file(let source)? = form.file?.source else {
            return try await send(request, body: .data(form.encoded()), session: session, progress: progress)
        }
        let spool = FileManager.default.temporaryDirectory
            .appendingPathComponent("upload-\(UUID().uuidString).multipart")
        defer { try? FileManager.default.removeItem(at: spool) }
        try form.write(to: spool, streaming: source)
        return try await send(request, body: .file(spool), session: session, progress: progress)
    }
}

private final class ProgressDelegate: NSObject, URLSessionTaskDelegate {
    private let progress: UploadProgress

    init(progress: @escaping UploadProgress) {
        self.progress = progress
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didSendBodyData bytesSent: Int64,
                    totalBytesSent: Int64, totalBytesExpectedToSend: Int64) {
        guard totalBytesExpectedToSend > 0 else { return }
        progress(min(1, Double(totalBytesSent) / Double(totalBytesExpectedToSend)))
    }
}

/// A `multipart/form-data` body: text fields followed by at most one file part.
struct MultipartForm: Sendable {
    struct FilePart: Sendable {
        var name: String
        var fileName: String
        var mimeType: String
        var source: UploadInput.Source
    }

    var fields: [(name: String, value: String)]
    var file: FilePart?
    let boundary = "--------------------" + UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()

    var contentType: String { "multipart/form-data; boundary=\(boundary)" }

    /// Everything that precedes the file bytes: the fields and the file part's headers.
    private var head: Data {
        var text = ""
        for field in fields {
            text += "--\(boundary)\r\nContent-Disposition: form-data; name=\(Self.quoted(field.name))\r\n\r\n"
                + "\(field.value)\r\n"
        }
        if let file {
            text += "--\(boundary)\r\nContent-Disposition: form-data; name=\(Self.quoted(file.name)); "
                + "filename=\(Self.quoted(file.fileName))\r\nContent-Type: \(file.mimeType)\r\n\r\n"
        }
        return Data(text.utf8)
    }

    private var tail: Data {
        Data(((file == nil ? "" : "\r\n") + "--\(boundary)--\r\n").utf8)
    }

    fileprivate func encoded() -> Data {
        var body = head
        if case .data(let bytes)? = file?.source {
            body.append(bytes)
        }
        body.append(tail)
        return body
    }

    fileprivate func write(to url: URL, streaming source: URL) throws {
        try head.write(to: url)
        let output = try FileHandle(forWritingTo: url)
        defer { try? output.close() }
        try output.seekToEnd()
        try FileChunks.forEach(in: source) { try output.write(contentsOf: $0) }
        try output.write(contentsOf: tail)
    }

    /// Quoted header parameter; names travel as raw UTF-8, the way browsers and ShareX send them.
    private static func quoted(_ value: String) -> String {
        let escaped = value.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
            .replacingOccurrences(of: "\r", with: "%0D").replacingOccurrences(of: "\n", with: "%0A")
        return "\"\(escaped)\""
    }
}

/// Reads a file piecewise so large uploads are never held in memory.
enum FileChunks {
    static func forEach(in url: URL, _ body: (Data) throws -> Void) throws {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var finished = false
        while !finished {
            // FileHandle hands out autoreleased buffers; drain them per chunk.
            try autoreleasepool {
                if let chunk = try handle.read(upToCount: 1 << 20), !chunk.isEmpty {
                    try body(chunk)
                } else {
                    finished = true
                }
            }
        }
    }
}

/// Strict percent-encoding: RFC 3986 unreserved characters stay, every other UTF-8 byte becomes `%XX`. This is
/// both ShareX's URL encoding of `{input}`/`{filename}` and the `UriEncode` AWS Signature V4 prescribes.
enum PercentEncoding {
    static func encode(_ text: String, keepingSlashes: Bool = false) -> String {
        let hex = Array("0123456789ABCDEF".utf8)
        var bytes: [UInt8] = []
        bytes.reserveCapacity(text.utf8.count)
        for byte in text.utf8 {
            switch byte {
            case UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "a")...UInt8(ascii: "z"),
                 UInt8(ascii: "0")...UInt8(ascii: "9"), UInt8(ascii: "-"), UInt8(ascii: "."), UInt8(ascii: "_"),
                 UInt8(ascii: "~"):
                bytes.append(byte)
            case UInt8(ascii: "/") where keepingSlashes:
                bytes.append(byte)
            default:
                bytes += [UInt8(ascii: "%"), hex[Int(byte >> 4)], hex[Int(byte & 0x0F)]]
            }
        }
        return String(decoding: bytes, as: UTF8.self)
    }
}
