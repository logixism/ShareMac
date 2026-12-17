import CryptoKit
import Foundation

/// S3-compatible object storage (AWS S3, Cloudflare R2, MinIO, Backblaze B2): one signed `PUT Object` per upload.
struct S3Config: Codable, Equatable, Sendable {
    /// e.g. "https://s3.eu-central-1.amazonaws.com", "https://<account>.r2.cloudflarestorage.com" or
    /// "http://localhost:9000".
    var endpoint: String
    /// e.g. "us-east-1"; "auto" for R2.
    var region: String
    var bucket: String
    var accessKeyID: String
    /// Prepended to the object key; may be empty or contain slashes.
    var keyPrefix: String
    /// Custom domain or CDN base for the returned link; empty returns the request URL.
    var publicBaseURL: String
    /// true: `endpoint/bucket/key`, false: `bucket.<endpoint host>/key`.
    var usePathStyle: Bool
    /// Adds `x-amz-acl: public-read`.
    var publicReadACL: Bool

    func upload(_ input: UploadInput, secretAccessKey: String, session: URLSession = .shared,
                progress: UploadProgress? = nil) async throws -> UploadResult {
        let required = [("endpoint", endpoint), ("region", region), ("bucket", bucket), ("access key ID", accessKeyID),
                        ("secret access key", secretAccessKey)]
        for (label, value) in required where value.trimmingCharacters(in: .whitespaces).isEmpty {
            throw UploadError.configuration("The S3 \(label) is missing.")
        }
        let key = try objectKey(for: input.fileName)
        let url = try objectURL(objectKey: key)
        let body: UploadBody
        var hash = SHA256()
        switch input.source {
        case .file(let file):
            body = .file(file)
            try FileChunks.forEach(in: file) { hash.update(data: $0) }
        case .data(let data):
            body = .data(data)
            hash.update(data: data)
        case .none:
            throw UploadError.missingData
        }
        let request = signedRequest(to: url, mimeType: input.mimeType, payloadHash: hash.finalize().hex,
                                    secretAccessKey: secretAccessKey, date: Date())
        let response = try await UploadTransport.send(request, body: body, session: session, progress: progress)
        guard response.isSuccess else { throw Self.failure(response) }
        var base = publicBaseURL.trimmingCharacters(in: .whitespaces)
        while base.hasSuffix("/") {
            base.removeLast()
        }
        return UploadResult(url: base.isEmpty ? url.absoluteString : base + "/" + key)
    }

    /// The percent-encoded object key: the slash-normalised `keyPrefix` followed by `fileName`.
    func objectKey(for fileName: String) throws -> String {
        guard !fileName.isEmpty else {
            throw UploadError.configuration("The upload has no file name to store it under.")
        }
        let segments = (keyPrefix + "/" + fileName).split(separator: "/")
        return PercentEncoding.encode(segments.joined(separator: "/"), keepingSlashes: true)
    }

    /// The `PUT Object` request for `url`, signed for `date`.
    func signedRequest(to url: URL, mimeType: String, payloadHash: String, secretAccessKey: String,
                       date: Date) -> URLRequest {
        var headers = ["Content-Type": mimeType]
        if publicReadACL {
            headers["x-amz-acl"] = "public-read"
        }
        var request = URLRequest(url: url)
        request.httpMethod = "PUT"
        request.allHTTPHeaderFields = S3Signer.signedHeaders(
            method: "PUT", url: url, headers: headers, payloadHash: payloadHash, accessKeyID: accessKeyID,
            secretAccessKey: secretAccessKey, region: region, date: date)
        return request
    }

    /// Where `objectKey` is stored: `endpoint/bucket/key`, or `bucket.<endpoint host>/key` without path style.
    func objectURL(objectKey: String) throws -> URL {
        let address = endpoint.trimmingCharacters(in: .whitespaces)
        guard var components = URLComponents(string: address.contains("://") ? address : "https://" + address),
              let scheme = components.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = components.host, !host.isEmpty else {
            throw UploadError.configuration("The S3 endpoint is not a valid web address.")
        }
        // The Host header is signed; a spelled-out default port would not be part of what is sent.
        if components.port == (scheme == "https" ? 443 : 80) {
            components.port = nil
        }
        var path = components.percentEncodedPath
        while path.hasSuffix("/") {
            path.removeLast()
        }
        if usePathStyle {
            path += "/" + PercentEncoding.encode(bucket)
        } else {
            components.host = bucket + "." + host
        }
        components.percentEncodedPath = path + "/" + objectKey
        components.query = nil
        components.fragment = nil
        guard let url = components.url else {
            throw UploadError.configuration("The S3 endpoint and bucket do not form a valid web address.")
        }
        return url
    }

    /// S3 reports failures as `<Error><Code>…</Code><Message>…</Message></Error>`.
    private static func failure(_ response: UploadResponse) -> UploadError {
        let error = try? XMLDocument(data: response.data, options: .nodeLoadExternalEntitiesNever).rootElement()
        guard let code = error?.elements(forName: "Code").first?.stringValue, !code.isEmpty else {
            return .rejected(status: response.status, message: response.summary)
        }
        let message = error?.elements(forName: "Message").first?.stringValue ?? ""
        return .rejected(status: response.status,
                         message: (message.isEmpty ? code : "\(code): \(message)") + " (HTTP \(response.status))")
    }
}

/// AWS Signature Version 4, header authentication, for S3 requests without a query string.
enum S3Signer {
    /// `headers` completed with `x-amz-date`, `x-amz-content-sha256` and the `Authorization` that signs all of
    /// them together with the `Host` implied by `url`.
    static func signedHeaders(method: String, url: URL, headers: [String: String], payloadHash: String,
                              accessKeyID: String, secretAccessKey: String, region: String,
                              date: Date) -> [String: String] {
        let timestamp = date.formatted(Date.ISO8601FormatStyle(
            dateSeparator: .omitted, dateTimeSeparator: .standard, timeSeparator: .omitted, timeZoneSeparator: .omitted,
            includingFractionalSeconds: false, timeZone: .gmt))
        let day = timestamp.prefix(8)
        var headers = headers
        headers["x-amz-date"] = timestamp
        headers["x-amz-content-sha256"] = payloadHash

        var signed = Dictionary(uniqueKeysWithValues: headers.map {
            ($0.key.lowercased(), $0.value.split(whereSeparator: \.isWhitespace).joined(separator: " "))
        })
        signed["host"] = [url.host(), url.port.map(String.init)].compactMap { $0 }.joined(separator: ":")
        let names = signed.keys.sorted()
        let path = PercentEncoding.encode(url.path(percentEncoded: false), keepingSlashes: true)
        let canonicalRequest = [
            method,
            path.isEmpty ? "/" : path,
            "",
            names.map { "\($0):\(signed[$0, default: ""])\n" }.joined(),
            names.joined(separator: ";"),
            payloadHash,
        ].joined(separator: "\n")

        let scope = "\(day)/\(region)/s3/aws4_request"
        let stringToSign = "AWS4-HMAC-SHA256\n\(timestamp)\n\(scope)\n"
            + SHA256.hash(data: Data(canonicalRequest.utf8)).hex
        var key = SymmetricKey(data: Data("AWS4\(secretAccessKey)".utf8))
        for part in [String(day), region, "s3", "aws4_request"] {
            key = SymmetricKey(data: HMAC<SHA256>.authenticationCode(for: Data(part.utf8), using: key))
        }
        let signature = HMAC<SHA256>.authenticationCode(for: Data(stringToSign.utf8), using: key).hex
        headers["Authorization"] = "AWS4-HMAC-SHA256 Credential=\(accessKeyID)/\(scope),"
            + "SignedHeaders=\(names.joined(separator: ";")),Signature=\(signature)"
        return headers
    }
}

private extension Sequence<UInt8> {
    var hex: String {
        let digits = Array("0123456789abcdef".utf8)
        return String(decoding: flatMap { [digits[Int($0 >> 4)], digits[Int($0 & 0x0F)]] }, as: UTF8.self)
    }
}
