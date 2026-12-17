import Foundation

/// A ShareX custom uploader (`.sxcu`), evaluated the way ShareX evaluates it.
struct CustomUploader: Codable, Equatable, Sendable {
    // Case order is ShareX's enum order; files may carry the numeric value.
    enum Method: String, Codable, CaseIterable, Sendable {
        case get = "GET", post = "POST", put = "PUT", patch = "PATCH", delete = "DELETE"
    }

    enum Body: String, Codable, CaseIterable, Sendable {
        case none = "None", multipartFormData = "MultipartFormData", formURLEncoded = "FormURLEncoded"
        case json = "JSON", xml = "XML", binary = "Binary"
    }

    var version: String
    var name: String
    /// Comma-separated ShareX flags, e.g. "ImageUploader, FileUploader".
    var destinationType: String
    var requestMethod: Method
    var requestURL: String
    var parameters: [String: String]
    var headers: [String: String]
    var body: Body
    var arguments: [String: String]
    var fileFormName: String
    var data: String
    var url: String
    var thumbnailURL: String
    var deletionURL: String
    var errorMessage: String

    enum CodingKeys: String, CodingKey {
        case version = "Version", name = "Name", destinationType = "DestinationType"
        case requestMethod = "RequestMethod", requestURL = "RequestURL", parameters = "Parameters"
        case headers = "Headers", body = "Body", arguments = "Arguments", fileFormName = "FileFormName"
        case data = "Data", url = "URL", thumbnailURL = "ThumbnailURL", deletionURL = "DeletionURL"
        case errorMessage = "ErrorMessage"
    }

    /// Keys only files written before ShareX 14 carry; they are folded into the current ones on load.
    private enum LegacyKeys: String, CodingKey {
        case requestType = "RequestType", responseType = "ResponseType", regexList = "RegexList"
    }

    /// Parses a `.sxcu` file, then applies ShareX's backward-compatibility migration.
    init(sxcu data: Data) throws {
        let decoder = JSONDecoder()
        decoder.allowsJSON5 = true
        do {
            self = try decoder.decode(Self.self, from: data.starts(with: [0xEF, 0xBB, 0xBF]) ? data.dropFirst(3) : data)
        } catch let error as UploadError {
            throw error
        } catch {
            throw UploadError.invalidUploader("The file is not a ShareX custom uploader.")
        }
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let legacy = try decoder.container(keyedBy: LegacyKeys.self)
        func text(_ key: CodingKeys) throws -> String {
            try container.decodeIfPresent(LenientString.self, forKey: key)?.value ?? ""
        }
        func table(_ key: CodingKeys) throws -> [String: String] {
            try container.decodeIfPresent([String: LenientString].self, forKey: key)?.mapValues(\.value) ?? [:]
        }
        version = try text(.version)
        name = try text(.name)
        let destination = try text(.destinationType)
        destinationType = Int(destination).map(Self.destinationNames) ?? destination
        var method = try text(.requestMethod)
        if method.isEmpty {
            method = try legacy.decodeIfPresent(LenientString.self, forKey: .requestType)?.value ?? ""
        }
        requestMethod = method.isEmpty ? .post : try Self.option(method, key: .requestMethod)
        requestURL = try text(.requestURL)
        parameters = try table(.parameters)
        headers = try table(.headers)
        let bodyName = try text(.body)
        body = bodyName.isEmpty ? .none : try Self.option(bodyName, key: .body)
        arguments = try table(.arguments)
        fileFormName = try text(.fileFormName)
        data = try text(.data)
        url = try text(.url)
        thumbnailURL = try text(.thumbnailURL)
        deletionURL = try text(.deletionURL)
        errorMessage = try text(.errorMessage)
        try migrate(
            responseType: legacy.decodeIfPresent(LenientString.self, forKey: .responseType)?.value ?? "",
            regexList: legacy.decodeIfPresent([LenientString].self, forKey: .regexList)?.map(\.value) ?? [])
    }

    /// Writes what ShareX writes: empty and default members are left out, so the result imports into ShareX.
    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        func put(_ value: String, _ key: CodingKeys) throws {
            if !value.isEmpty { try container.encode(value, forKey: key) }
        }
        func put(_ value: [String: String], _ key: CodingKeys) throws {
            if !value.isEmpty { try container.encode(value, forKey: key) }
        }
        try put(version, .version)
        try put(name, .name)
        try put(destinationType, .destinationType)
        try container.encode(requestMethod, forKey: .requestMethod)
        try put(requestURL, .requestURL)
        try put(parameters, .parameters)
        try put(headers, .headers)
        if body != .none { try container.encode(body, forKey: .body) }
        try put(arguments, .arguments)
        try put(fileFormName, .fileFormName)
        try put(data, .data)
        try put(url, .url)
        try put(thumbnailURL, .thumbnailURL)
        try put(deletionURL, .deletionURL)
        try put(errorMessage, .errorMessage)
    }

    /// What the uploader is meant for; `URLSharingService` has no counterpart and is ignored.
    var kinds: Set<UploadKind> {
        Set(destinationType.split(separator: ",").compactMap { flag -> UploadKind? in
            switch flag.trimmingCharacters(in: .whitespaces).lowercased() {
            case "imageuploader": .image
            case "textuploader": .text
            case "fileuploader": .file
            case "urlshortener": .urlShortener
            default: nil
            }
        })
    }

    var displayName: String {
        guard name.isEmpty else { return name }
        guard let host = URLComponents(string: requestURL)?.host, !host.isEmpty else { return requestURL }
        return host.lowercased().hasPrefix("www.") ? String(host.dropFirst(4)) : host
    }

    /// Uploads `input` and returns the links parsed from the response.
    ///
    /// ShareX runs an uploader as an image/file uploader, a text uploader or a URL shortener; here that follows
    /// from the input: no source shortens `input.input`, a source with a non-empty `input.input` is a text upload,
    /// any other source is a file upload.
    func upload(_ input: UploadInput, session: URLSession = .shared,
                progress: UploadProgress? = nil) async throws -> UploadResult {
        let syntax = Syntax(fileName: input.fileName, input: input.input)
        var request = URLRequest(url: try makeURL(syntax))
        request.httpMethod = requestMethod.rawValue
        let payload = try makePayload(for: input, syntax)
        if let contentType = payload.contentType {
            request.setValue(contentType, forHTTPHeaderField: "Content-Type")
        }
        for (name, value) in try evaluated(headers, syntax) {
            var value = value
            // A header that only restates "multipart/form-data" must not drop the boundary the body is built with.
            if case .form(let form) = payload, name.caseInsensitiveCompare("Content-Type") == .orderedSame,
               value.lowercased().hasPrefix("multipart/"), !value.lowercased().contains("boundary=") {
                value += "; boundary=\(form.boundary)"
            }
            request.setValue(value, forHTTPHeaderField: name)
        }
        let response: UploadResponse
        switch payload {
        case .body(let body, _):
            response = try await UploadTransport.send(request, body: body, session: session, progress: progress)
        case .form(let form):
            response = try await UploadTransport.send(request, form: form, session: session, progress: progress)
        }
        return try result(from: response, fileName: input.fileName)
    }
}

// MARK: - Request

private extension CustomUploader {
    enum Payload {
        case body(UploadBody, contentType: String?)
        case form(MultipartForm)

        var contentType: String? {
            switch self {
            case .body(_, let contentType): contentType
            case .form(let form): form.contentType
            }
        }
    }

    func makeURL(_ syntax: Syntax) throws -> URL {
        guard !requestURL.isEmpty else { throw UploadError.configuration("Request URL must be configured.") }
        var urlSyntax = syntax
        urlSyntax.urlEncodes = true
        var address = try urlSyntax.evaluate(requestURL)
        let schemes = ["http://", "https://", "ftp://", "ftps://", "file://", "//"]
        if !schemes.contains(where: { address.lowercased().hasPrefix($0) }) {
            address = "https://" + address
        }
        let query = try Escaping.query(evaluated(parameters, syntax))
        if !query.isEmpty {
            address += (address.contains("?") ? "&" : "?") + query
        }
        guard let url = URL(string: address), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https", url.host != nil else {
            throw UploadError.configuration("Request URL is not a valid web address: \(address)")
        }
        return url
    }

    /// Name/value pairs in key order with name-pattern codes and syntax evaluated; entries without a name are
    /// dropped, as ShareX drops them.
    func evaluated(_ table: [String: String], _ syntax: Syntax) throws -> [(name: String, value: String)] {
        var pairs: [(name: String, value: String)] = []
        for (name, value) in table.sorted(by: { $0.key < $1.key }) where !name.isEmpty {
            pairs.append((name, try syntax.evaluate(UploaderNameCodes.expand(value, keepingEscapes: true))))
        }
        return pairs
    }

    /// ShareX decides per destination what travels as bytes: image and file uploads always send the file, a text
    /// upload only where the body has room for one (otherwise the text travels through `{input}`), and a URL
    /// shortener never does.
    func makePayload(for input: UploadInput, _ syntax: Syntax) throws -> Payload {
        let bytes: UploadBody? = switch input.source {
        case .file(let url): .file(url)
        case .data(let data): .data(data)
        case .none: nil
        }
        let isFileUpload = bytes != nil && input.input.isEmpty
        guard !isFileUpload || body == .multipartFormData || body == .binary else { throw unusableBody }
        switch body {
        case .none:
            return .body(.none, contentType: nil)
        case .multipartFormData:
            var form = MultipartForm(fields: try evaluated(arguments, syntax), file: nil)
            if isFileUpload || (bytes != nil && !fileFormName.isEmpty) {
                guard !fileFormName.isEmpty else {
                    throw UploadError.configuration("File form name must be configured.")
                }
                form.file = .init(name: fileFormName, fileName: input.fileName, mimeType: input.mimeType,
                                  source: input.source)
            }
            return .form(form)
        case .formURLEncoded:
            let form = try Escaping.query(evaluated(arguments, syntax))
            return .body(.data(Data(form.utf8)), contentType: "application/x-www-form-urlencoded")
        case .json:
            let document = try bodyData(for: input, escape: Escaping.json)
            return .body(.data(Data(document.utf8)), contentType: "application/json")
        case .xml:
            let document = try bodyData(for: input, escape: Escaping.xml)
            return .body(.data(Data(document.utf8)), contentType: "application/xml")
        case .binary:
            guard let bytes else { throw unusableBody }
            return .body(bytes, contentType: input.mimeType)
        }
    }

    var unusableBody: UploadError {
        .configuration("The uploader's body type \"\(body.rawValue)\" cannot be used for this kind of upload.")
    }

    /// `Data` with name-pattern codes expanded and `{input}`/`{filename}` substituted. ShareX deliberately runs no
    /// other syntax here, so the braces of a JSON document need no escaping.
    func bodyData(for input: UploadInput, escape: (String) -> String) throws -> String {
        let template = try UploaderNameCodes.expand(data, keepingEscapes: false)
        let tokens = [("{input}", input.input), ("{filename}", input.fileName)]
        var output = ""
        var rest = Substring(template)
        while let brace = rest.firstIndex(of: "{") {
            output += rest[..<brace]
            rest = rest[brace...]
            if let (token, value) = tokens.first(where: {
                rest.prefix($0.0.count).caseInsensitiveCompare($0.0) == .orderedSame
            }) {
                output += escape(value)
                rest = rest.dropFirst(token.count)
            } else {
                output.append("{")
                rest = rest.dropFirst()
            }
        }
        return output + rest
    }
}

// MARK: - Response

private extension CustomUploader {
    func result(from response: UploadResponse, fileName: String) throws -> UploadResult {
        let syntax = Syntax(fileName: fileName, input: "", response: response, urlEncodes: true)
        guard response.isSuccess else { throw failure(response, syntax) }
        func evaluate(_ field: String) throws -> String {
            try syntax.evaluate(field).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        // An empty URL field means the response body is the link.
        let link = try url.isEmpty ? response.text.trimmingCharacters(in: .whitespacesAndNewlines) : evaluate(url)
        guard !link.isEmpty else { throw failure(response, syntax) }
        let thumbnail = try evaluate(thumbnailURL)
        let deletion = try evaluate(deletionURL)
        return UploadResult(url: link, thumbnailURL: thumbnail.isEmpty ? nil : thumbnail,
                            deletionURL: deletion.isEmpty ? nil : deletion)
    }

    /// The uploader's own `ErrorMessage` when it yields text, else the status code and a body excerpt.
    func failure(_ response: UploadResponse, _ syntax: Syntax) -> UploadError {
        let message = (try? syntax.evaluate(errorMessage))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !message.isEmpty {
            return .rejected(status: response.status, message: message)
        }
        let summary = response.isSuccess ? "The server returned no link (\(response.summary))" : response.summary
        return .rejected(status: response.status, message: summary)
    }
}

// MARK: - Backward compatibility

private extension CustomUploader {
    /// First ShareX release with the `{...}` syntax; stamped on migrated uploaders so they migrate only once.
    static let syntaxVersion = "14.0.0"

    static func isVersion(_ version: String, atMost limit: String) -> Bool {
        version.compare(limit, options: .numeric) != .orderedDescending
    }

    static func destinationNames(_ flags: Int) -> String {
        ["ImageUploader", "TextUploader", "FileUploader", "URLShortener", "URLSharingService"].enumerated()
            .filter { flags & (1 << $0.offset) != 0 }.map(\.element).joined(separator: ", ")
    }

    /// An enum member by name (any case) or by ShareX's numeric value.
    static func option<Option: RawRepresentable & CaseIterable>(_ text: String, key: CodingKeys) throws -> Option
    where Option.RawValue == String {
        let options = Array(Option.allCases)
        if let index = Int(text), options.indices.contains(index) {
            return options[index]
        }
        guard let option = options.first(where: { $0.rawValue.caseInsensitiveCompare(text) == .orderedSame }) else {
            throw UploadError.invalidUploader("\(key.rawValue) \"\(text)\" is not supported.")
        }
        return option
    }

    /// The migration ShareX 12.4 to 16.1 ran on load, plus the `RegexList` lookup ShareX 13.7 did at upload time.
    mutating func migrate(responseType: String, regexList: [String]) throws {
        moveQueryIntoParameters()
        if version.isEmpty || Self.isVersion(version, atMost: "12.3.1") {
            // Before 12.4.0 the body followed from the method and the response source was an option of its own.
            if requestMethod == .post {
                body = .multipartFormData
            } else {
                body = .none
                parameters.merge(arguments) { current, _ in current }
                arguments = [:]
            }
            switch responseType.lowercased() {
            case "redirectionurl": takeLink(from: "$responseurl$")
            case "locationheader": takeLink(from: "$header:Location$")
            case "headers":
                throw UploadError.invalidUploader(
                    "ResponseType \"Headers\" is no longer supported; use {header:name} in URL instead.")
            default: break
            }
            version = "13.7.1"
        }
        if Self.isVersion(version, atMost: "13.7.1") {
            func convert(_ text: String) throws -> String {
                try Self.convertLegacySyntax(text, regexList: regexList)
            }
            requestURL = try convert(requestURL)
            parameters = try parameters.mapValues(convert)
            headers = try headers.mapValues(convert)
            arguments = try arguments.mapValues(convert)
            data = data.replacingOccurrences(of: "$input$", with: "{input}", options: .caseInsensitive)
                .replacingOccurrences(of: "$filename$", with: "{filename}", options: .caseInsensitive)
            url = try convert(url)
            thumbnailURL = try convert(thumbnailURL)
            deletionURL = try convert(deletionURL)
            errorMessage = try convert(errorMessage)
            version = Self.syntaxVersion
        }
    }

    /// A query string typed into `RequestURL` becomes `Parameters`, which win on a name clash.
    mutating func moveQueryIntoParameters() {
        guard let mark = requestURL.firstIndex(of: "?"), requestURL.index(after: mark) < requestURL.endIndex else {
            return
        }
        var found: [String: String] = [:]
        for pair in requestURL[requestURL.index(after: mark)...].split(separator: "&") {
            let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
                .map(Escaping.formDecoded)
            if parts.count == 1 {
                found[parts[0]] = found[parts[0]] ?? ""
            } else {
                found[parts[0]] = found[parts[0]].map { $0 + "," + parts[1] } ?? parts[1]
            }
        }
        parameters.merge(found) { current, _ in current }
        requestURL = String(requestURL[..<mark])
    }

    mutating func takeLink(from token: String) {
        if url.isEmpty { url = token }
        url = url.replacingOccurrences(of: "$response$", with: token)
        thumbnailURL = thumbnailURL.replacingOccurrences(of: "$response$", with: token)
        deletionURL = deletionURL.replacingOccurrences(of: "$response$", with: token)
    }

    /// Rewrites the pre-14.0 `$name:args$` syntax as `{name:args}`. Literal text and arguments are escaped for the
    /// new syntax, and `$regex:index,group$` references into `RegexList` become `{regex:pattern|group}`.
    static func convertLegacySyntax(_ text: String, regexList: [String]) throws -> String {
        var output = ""
        var function: String?
        var escaped = false
        for character in text {
            if !escaped, character == "\\" {
                escaped = true
            } else if !escaped, character == "$" {
                if let content = function {
                    output += try convertLegacyFunction(content, regexList: regexList)
                    function = nil
                } else {
                    function = ""
                }
            } else {
                escaped = false
                if function == nil {
                    output += escapedForSyntax(String(character))
                } else {
                    function?.append(character)
                }
            }
        }
        // Like the old parser, an unterminated `$...` produces nothing.
        return output
    }

    static func convertLegacyFunction(_ content: String, regexList: [String]) throws -> String {
        guard !content.isEmpty else { return "" }
        guard let colon = content.firstIndex(of: ":") else { return "{\(escapedForSyntax(content))}" }
        let name = String(content[..<colon])
        let value = content[content.index(after: colon)...]
        let arguments: [Substring]
        switch name.lowercased() {
        case "regex":
            // $regex:2$, $regex:2|1$ or $regex:2,name$: a one-based index into RegexList and an optional group.
            let digits = value.prefix(while: \.isNumber)
            guard let index = Int(digits) else { return "" }
            guard regexList.indices.contains(index - 1) else {
                throw UploadError.invalidUploader("$\(content)$ refers to a regex that RegexList does not contain.")
            }
            let group = value[digits.endIndex...]
            arguments = [Substring(regexList[index - 1])]
                + (group.count > 1 && (group.first == "|" || group.first == ",") ? [group.dropFirst()] : [])
        case "random", "select", "prompt":
            arguments = value.split(separator: "|", omittingEmptySubsequences: false)
        default:
            arguments = [value]
        }
        return "{\(escapedForSyntax(name)):\(arguments.map { escapedForSyntax(String($0)) }.joined(separator: "|"))}"
    }

    static func escapedForSyntax(_ text: String) -> String {
        var output = ""
        for character in text {
            if "{}|\\".contains(character) { output.append("\\") }
            output.append(character)
        }
        return output
    }
}

/// A JSON scalar read as text: `.sxcu` files in the wild carry numbers and booleans where ShareX expects strings.
/// Spelling follows Json.NET, which ShareX reads them with (`true` becomes "True").
private struct LenientString: Decodable {
    let value: String

    init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            value = ""
        } else if let text = try? container.decode(String.self) {
            value = text
        } else if let flag = try? container.decode(Bool.self) {
            value = flag ? "True" : "False"
        } else if let integer = try? container.decode(Int64.self) {
            value = String(integer)
        } else {
            value = NSNumber(value: try container.decode(Double.self)).stringValue
        }
    }
}

// MARK: - Syntax

/// ShareX's custom uploader syntax: `{name}` or `{name:argument|argument}`, nestable, with `\` making the next
/// character literal. Parsing mirrors ShareX, including that an unescaped `}` or `|` outside a function ends the
/// text.
private struct Syntax {
    var fileName: String
    var input: String
    /// Present while the output fields are evaluated; the response functions need it.
    var response: UploadResponse?
    /// Percent-encodes `{input}` and `{filename}`, as ShareX does in the request URL and the output fields.
    var urlEncodes = false

    func evaluate(_ text: String) throws -> String {
        let scalars = text.unicodeScalars
        guard scalars.contains(where: { $0 == "{" || $0 == "}" || $0 == "|" || $0 == "\\" }) else { return text }
        var index = scalars.startIndex
        return try parse(scalars, from: &index, inFunction: false)
    }

    /// Parses up to the `}` or `|` that ends the current text, function name or argument, leaving `index` on it.
    private func parse(_ scalars: String.UnicodeScalarView, from index: inout String.Index,
                       inFunction: Bool) throws -> String {
        var output = String.UnicodeScalarView()
        while index < scalars.endIndex {
            let scalar = scalars[index]
            switch scalar {
            case "{":
                scalars.formIndex(after: &index)
                output.append(contentsOf: try parse(scalars, from: &index, inFunction: true).unicodeScalars)
                if index < scalars.endIndex { scalars.formIndex(after: &index) }
            case "}", "|":
                return inFunction ? try call(String(output), []) : String(output)
            case "\\":
                scalars.formIndex(after: &index)
                if index < scalars.endIndex {
                    output.append(scalars[index])
                    scalars.formIndex(after: &index)
                }
            case ":" where inFunction:
                var arguments: [String] = []
                repeat {
                    scalars.formIndex(after: &index)
                    arguments.append(try parse(scalars, from: &index, inFunction: false))
                } while index < scalars.endIndex && scalars[index] == "|"
                return try call(String(output), arguments)
            default:
                output.append(scalar)
                scalars.formIndex(after: &index)
            }
        }
        return inFunction ? try call(String(output), []) : String(output)
    }

    private func call(_ name: String, _ arguments: [String]) throws -> String {
        func require(_ count: Int) throws {
            guard arguments.count >= count else {
                throw UploadError.syntax("{\(name)} needs at least \(count) parameter\(count == 1 ? "" : "s").")
            }
        }
        func reply() throws -> UploadResponse {
            guard let response else {
                throw UploadError.syntax("{\(name)} reads the response and only works in URL, ThumbnailURL, "
                    + "DeletionURL and ErrorMessage.")
            }
            return response
        }
        switch name.lowercased() {
        case "":
            throw UploadError.syntax("A function name cannot be empty.")
        case "input":
            return urlEncodes ? PercentEncoding.encode(input) : input
        case "filename":
            return urlEncodes ? PercentEncoding.encode(fileName) : fileName
        case "response":
            return try reply().text
        case "responseurl":
            return try reply().http.url?.absoluteString ?? ""
        case "header":
            try require(1)
            return try reply().http.value(forHTTPHeaderField: arguments[0]) ?? ""
        case "json":
            try require(1)
            return try arguments.count > 1 ? Self.json(arguments[0], path: arguments[1])
                : Self.json(reply().text, path: arguments[0])
        case "xml":
            try require(1)
            return try arguments.count > 1 ? Self.xml(arguments[0], xpath: arguments[1])
                : Self.xml(reply().text, xpath: arguments[0])
        case "regex":
            try require(1)
            if arguments.count > 2 {
                return try Self.regex(arguments[0], pattern: arguments[1], group: arguments[2])
            }
            return try Self.regex(reply().text, pattern: arguments[0], group: arguments.count > 1 ? arguments[1] : "")
        case "random":
            try require(2)
            return arguments[Int.random(in: arguments.indices)]
        case "base64":
            try require(1)
            return Data(arguments[0].utf8).base64EncodedString()
        case "select", "inputbox", "prompt", "outputbox":
            throw UploadError.unsupportedFunction("{\(name)}")
        default:
            throw UploadError.syntax("Invalid function name: \(name)")
        }
    }

    private enum PathStep {
        case key(String), index(Int)
    }

    /// The JSONPath subset uploaders rely on: `a.b`, `a[0].b`, `a['b']`, with an optional leading `$` or `$.`.
    private static func steps(ofPath path: String) throws -> [PathStep] {
        let unsupported = UploadError.syntax("Unsupported JSONPath: \(path)")
        var steps: [PathStep] = []
        var rest = Substring(path)
        if rest.first == "$" { rest = rest.dropFirst() }
        while let first = rest.first {
            if first == "." {
                rest = rest.dropFirst()
                guard let next = rest.first, next != "." else { throw unsupported }
            } else if first == "[" {
                guard let close = rest.firstIndex(of: "]") else { throw unsupported }
                let content = rest[rest.index(after: rest.startIndex)..<close]
                if let index = Int(content) {
                    steps.append(.index(index))
                } else if content.count >= 2, let quote = content.first, quote == "'" || quote == "\"",
                          content.last == quote {
                    steps.append(.key(String(content.dropFirst().dropLast())))
                } else {
                    throw unsupported
                }
                rest = rest[rest.index(after: close)...]
            } else {
                let key = rest.prefix { $0 != "." && $0 != "[" }
                guard key != "*" else { throw unsupported }
                steps.append(.key(String(key)))
                rest = rest[key.endIndex...]
            }
        }
        return steps
    }

    private static func json(_ input: String, path: String) throws -> String {
        guard !input.isEmpty, !path.isEmpty else { return "" }
        let steps = try Self.steps(ofPath: path)
        let options: JSONSerialization.ReadingOptions = [.fragmentsAllowed, .json5Allowed]
        guard let root = try? JSONSerialization.jsonObject(with: Data(input.utf8), options: options) else {
            throw UploadError.invalidResponse("{json:\(path)} was applied to text that is not JSON.")
        }
        var value: Any? = root
        for step in steps {
            switch step {
            case .key(let key): value = (value as? [String: Any])?[key]
            case .index(let index): value = (value as? [Any]).flatMap { $0.indices.contains(index) ? $0[index] : nil }
            }
        }
        switch value {
        case nil, is NSNull:
            return ""
        case let text as String:
            return text
        case let number as NSNumber:
            // Booleans read the way Json.NET converts them to text.
            guard CFGetTypeID(number) == CFBooleanGetTypeID() else { return number.stringValue }
            return number.boolValue ? "True" : "False"
        default:
            throw UploadError.invalidResponse("{json:\(path)} does not select a single value.")
        }
    }

    private static func xml(_ input: String, xpath: String) throws -> String {
        guard !input.isEmpty, !xpath.isEmpty else { return "" }
        guard let document = try? XMLDocument(xmlString: input, options: .nodeLoadExternalEntitiesNever) else {
            throw UploadError.invalidResponse("{xml:\(xpath)} was applied to text that is not XML.")
        }
        guard let nodes = try? document.nodes(forXPath: xpath) else {
            throw UploadError.syntax("Invalid XPath: \(xpath)")
        }
        return nodes.first?.stringValue ?? ""
    }

    private static func regex(_ input: String, pattern: String, group: String) throws -> String {
        guard !input.isEmpty, !pattern.isEmpty else { return "" }
        guard let expression = try? NSRegularExpression(pattern: pattern) else {
            throw UploadError.syntax("Invalid regular expression: \(pattern)")
        }
        guard let match = expression.firstMatch(in: input, range: NSRange(input.startIndex..., in: input)) else {
            return ""
        }
        let range: NSRange
        if group.isEmpty {
            range = match.range
        } else if let number = Int(group) {
            guard (0...expression.numberOfCaptureGroups).contains(number) else { return "" }
            range = match.range(at: number)
        } else {
            range = match.range(withName: group)
        }
        return Range(range, in: input).map { String(input[$0]) } ?? ""
    }
}

// MARK: - Name patterns

/// ShareX's name-pattern codes (`%y`, `%unix`, `%rn{4}`, ...), which ShareX also expands in parameter, header,
/// argument and body data values. Codes that need state or resources of the Windows app throw.
private enum UploaderNameCodes {
    // Longer codes precede the codes they start with.
    private enum Code: String, CaseIterable {
        case width = "%width", height = "%height", monthNameEnglish = "%mon2", monthName = "%mon"
        case shortYear = "%yy", year = "%y", month = "%mo", day = "%d", hour = "%h", minute = "%mi", second = "%s"
        case millisecond = "%ms", weekOfYear = "%wy", weekdayEnglish = "%w2", weekday = "%w", period = "%pm"
        case unix = "%unix", userName = "%un", loginName = "%uln", computerName = "%cn", newline = "%n"
        case guid = "%guid", upperGUID = "%GUID"
    }

    private static let randomAlphabets: [(code: String, alphabet: [Character])] = [
        ("%rna", Array("23456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz")),
        ("%rn", Array("0123456789")),
        ("%ra", Array("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz")),
        ("%rx", Array("0123456789abcdef")),
        ("%rX", Array("0123456789ABCDEF")),
    ]

    /// Auto-increment counters, word lists and emoji tables live in the ShareX application.
    private static let unsupported = ["%radjective", "%ranimal", "%remoji", "%i"]

    /// With `keepingEscapes`, `\\` and `\%` pass through untouched for the syntax parser to resolve.
    static func expand(_ text: String, keepingEscapes: Bool) throws -> String {
        guard text.contains("%") else { return text }
        let now = Date()
        let twelveHour = text.contains(Code.period.rawValue)
        var output = ""
        var rest = Substring(text)
        while let character = rest.first {
            if keepingEscapes, rest.hasPrefix("\\\\") || rest.hasPrefix("\\%") {
                output += rest.prefix(2)
                rest = rest.dropFirst(2)
            } else if character != "%" {
                output.append(character)
                rest = rest.dropFirst()
            } else if let code = unsupported.first(where: rest.hasPrefix) {
                throw UploadError.unsupportedFunction(code)
            } else if let (code, alphabet) = randomAlphabets.first(where: { rest.hasPrefix($0.code) }) {
                rest = rest.dropFirst(code.count)
                var count = 1
                // "%rn{6}" repeats the code.
                if rest.first == "{", let close = rest.firstIndex(of: "}") {
                    count = Int(rest[rest.index(after: rest.startIndex)..<close]) ?? 0
                    rest = rest[rest.index(after: close)...]
                }
                for _ in 0..<max(0, count) {
                    output.append(alphabet[Int.random(in: alphabet.indices)])
                }
            } else if let code = Code.allCases.first(where: { rest.hasPrefix($0.rawValue) }) {
                output += value(of: code, at: now, twelveHour: twelveHour)
                rest = rest.dropFirst(code.rawValue.count)
            } else {
                output.append(character)
                rest = rest.dropFirst()
            }
        }
        return output
    }

    private static func value(of code: Code, at date: Date, twelveHour: Bool) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = switch code {
        case .monthNameEnglish, .weekdayEnglish: Locale(identifier: "en_US_POSIX")
        default: .current
        }
        func part(_ component: Calendar.Component, digits: Int = 2) -> String {
            let text = String(calendar.component(component, from: date))
            return String(repeating: "0", count: max(0, digits - text.count)) + text
        }
        let hour = calendar.component(.hour, from: date)
        switch code {
        case .width, .height: return ""  // No image is being named here; ShareX yields nothing as well.
        case .monthNameEnglish, .monthName:
            return calendar.standaloneMonthSymbols[calendar.component(.month, from: date) - 1]
        case .shortYear: return String(part(.year).suffix(2))
        case .year: return part(.year, digits: 1)
        case .month: return part(.month)
        case .day: return part(.day)
        case .hour:
            guard twelveHour else { return part(.hour) }
            return hour == 0 ? "12" : hour > 12 ? String(format: "%02d", hour - 12) : part(.hour)
        case .minute: return part(.minute)
        case .second: return part(.second)
        case .millisecond: return String(format: "%03d", calendar.component(.nanosecond, from: date) / 1_000_000)
        case .weekOfYear: return part(.weekOfYear, digits: 1)
        case .weekdayEnglish, .weekday:
            return calendar.standaloneWeekdaySymbols[calendar.component(.weekday, from: date) - 1]
        case .period: return hour >= 12 ? "PM" : "AM"
        case .unix: return String(Int(date.timeIntervalSince1970))
        case .userName: return NSUserName()
        case .loginName, .computerName: return ProcessInfo.processInfo.hostName
        case .newline: return "\n"
        case .guid: return UUID().uuidString.lowercased()
        case .upperGUID: return UUID().uuidString
        }
    }
}

// MARK: - Escaping

private enum Escaping {
    /// `name=value&...` as ShareX builds query strings and form bodies: names verbatim, values form-encoded, and an
    /// empty value leaves the bare name.
    static func query(_ pairs: [(name: String, value: String)]) -> String {
        pairs.map { $0.value.isEmpty ? $0.name : $0.name + "=" + formEncoded($0.value) }.joined(separator: "&")
    }

    /// .NET's `HttpUtility.UrlEncode`: space becomes `+`, `-_.!*()` and alphanumerics stay, the rest is `%xx`.
    static func formEncoded(_ text: String) -> String {
        let hex = Array("0123456789abcdef".utf8)
        var bytes: [UInt8] = []
        bytes.reserveCapacity(text.utf8.count)
        for byte in text.utf8 {
            switch byte {
            case UInt8(ascii: "A")...UInt8(ascii: "Z"), UInt8(ascii: "a")...UInt8(ascii: "z"),
                 UInt8(ascii: "0")...UInt8(ascii: "9"), UInt8(ascii: "-"), UInt8(ascii: "_"), UInt8(ascii: "."),
                 UInt8(ascii: "!"), UInt8(ascii: "*"), UInt8(ascii: "("), UInt8(ascii: ")"):
                bytes.append(byte)
            case UInt8(ascii: " "):
                bytes.append(UInt8(ascii: "+"))
            default:
                bytes += [UInt8(ascii: "%"), hex[Int(byte >> 4)], hex[Int(byte & 0x0F)]]
            }
        }
        return String(decoding: bytes, as: UTF8.self)
    }

    static func formDecoded(_ text: Substring) -> String {
        let spaced = text.replacingOccurrences(of: "+", with: " ")
        return spaced.removingPercentEncoding ?? spaced
    }

    /// The inside of a JSON string literal, escaped like Json.NET does.
    static func json(_ text: String) -> String {
        var output = ""
        for scalar in text.unicodeScalars {
            switch scalar {
            case "\"": output += "\\\""
            case "\\": output += "\\\\"
            case "\n": output += "\\n"
            case "\r": output += "\\r"
            case "\t": output += "\\t"
            case "\u{08}": output += "\\b"
            case "\u{0C}": output += "\\f"
            case "\u{00}"..<"\u{20}", "\u{85}", "\u{2028}", "\u{2029}":
                output += String(format: "\\u%04x", scalar.value)
            default: output.unicodeScalars.append(scalar)
            }
        }
        return output
    }

    /// XML text or attribute content, escaped like .NET's `SecurityElement.Escape`.
    static func xml(_ text: String) -> String {
        var output = ""
        for character in text {
            switch character {
            case "<": output += "&lt;"
            case ">": output += "&gt;"
            case "\"": output += "&quot;"
            case "'": output += "&apos;"
            case "&": output += "&amp;"
            default: output.append(character)
            }
        }
        return output
    }
}
