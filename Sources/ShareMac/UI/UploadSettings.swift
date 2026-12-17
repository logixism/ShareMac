import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Settings › Upload: destinations, custom uploaders, the S3 bucket and the after-upload tasks.
struct UploadSettings: View {
    @ObservedObject private var prefs = Preferences.shared
    @ObservedObject private var destinations = UploadDestinations.shared
    /// The S3 secret as typed; loaded from the keychain when the tab appears.
    @ViewState private var secret = ""
    @ViewState private var importError: String?

    var body: some View {
        Form {
            Section {
                ForEach(UploadKind.allCases, id: \.self) { kind in destinationPicker(kind) }
            } header: {
                Text("Destinations")
            } footer: {
                Text("Images and text go to the destination for files when they have none of their own. "
                     + "To upload every capture, turn on Upload under General › After capture.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Section("Custom uploaders") {
                ForEach(destinations.custom) { entry in
                    LabeledContent {
                        Button { destinations.remove(entry.id) } label: { Image(systemName: "trash") }
                            .buttonStyle(.borderless)
                            .help("Remove this uploader")
                    } label: {
                        Text(entry.uploader.displayName)
                        Text(Self.summary(of: entry.uploader))
                    }
                }
                LabeledContent {
                    Button("Import…") { chooseUploaders() }
                } label: {
                    Text("ShareX custom uploaders")
                    Text(importError ?? "Import .sxcu files, or drop them here")
                        .foregroundStyle(importError == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.red))
                }
            }
            Section {
                TextField("Endpoint", text: $destinations.s3.endpoint, prompt: Text("https://s3.eu-central-1.amazonaws.com"))
                TextField("Region", text: $destinations.s3.region, prompt: Text("us-east-1 (auto for R2)"))
                TextField("Bucket", text: $destinations.s3.bucket)
                TextField("Access key ID", text: $destinations.s3.accessKeyID)
                SecureField("Secret access key", text: Binding(get: { secret }, set: {
                    secret = $0
                    destinations.s3Secret = $0
                }))
                PatternField(title: "Folder", text: $destinations.s3.keyPrefix, prompt: "None")
                TextField("Public address", text: $destinations.s3.publicBaseURL, prompt: Text("https://cdn.example.com"))
                Toggle(isOn: $destinations.s3.usePathStyle) {
                    Text("Path-style addresses")
                    Text("endpoint/bucket/file instead of bucket.endpoint/file")
                }
                Toggle("Make uploads public (public-read ACL)", isOn: $destinations.s3.publicReadACL)
            } header: {
                Text("S3-compatible storage")
            } footer: {
                Text("Amazon S3, Cloudflare R2, Backblaze B2, MinIO and the like. The secret key is kept in your keychain. "
                     + "Links use the public address when you give one.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .autocorrectionDisabled()
            Section("After upload") {
                Toggle("Copy the link", isOn: $prefs.copyLinkAfterUpload)
                Toggle("Open the link", isOn: $prefs.openLinkAfterUpload)
                Toggle("Show a QR code", isOn: $prefs.showQRAfterUpload)
                Toggle(isOn: $prefs.shortenLinkAfterUpload) {
                    Text("Shorten the link")
                    if destinations.destination(for: .urlShortener) == nil { Text("Needs a URL shortener above") }
                }
                .disabled(destinations.destination(for: .urlShortener) == nil)
                PatternField(title: "Name on the server", text: $prefs.uploadNamePattern, prompt: "Same as the file")
            }
        }
        .formStyle(.grouped)
        .dropDestination(for: URL.self) { urls, _ in
            importUploaders(urls)
            return true
        }
        .onAppear { secret = destinations.s3Secret }
    }

    private func destinationPicker(_ kind: UploadKind) -> some View {
        let options = destinations.options(for: kind)
        let selection = Binding<UploadDestination?>(
            // A destination that is gone (bucket no longer filled in) reads as none.
            get: { destinations.selection[kind].flatMap { options.contains($0) ? $0 : nil } },
            set: { destinations.selection[kind] = $0 }
        )
        return Picker(kind.title, selection: selection) {
            Text("None").tag(UploadDestination?.none)
            ForEach(options, id: \.self) { Text(destinations.name(of: $0)).tag(UploadDestination?.some($0)) }
        }
    }

    /// "example.com · Images, Text"
    private static func summary(of uploader: CustomUploader) -> String {
        let host = URLComponents(string: uploader.requestURL)?.host ?? uploader.requestURL
        let kinds = UploadKind.allCases.filter(uploader.kinds.contains).map(\.title)
        return kinds.isEmpty ? host : "\(host) · \(kinds.joined(separator: ", "))"
    }

    private func chooseUploaders() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = true
        panel.allowedContentTypes = [UTType(filenameExtension: "sxcu"), .json].compactMap { $0 }
        panel.message = "Choose ShareX custom uploader files (.sxcu)"
        if panel.runModal() == .OK { importUploaders(panel.urls) }
    }

    private func importUploaders(_ files: [URL]) {
        importError = nil
        for file in files {
            do {
                destinations.add(try CustomUploader(sxcu: Data(contentsOf: file)))
            } catch {
                importError = "\(file.lastPathComponent): \(error.localizedDescription)"
            }
        }
    }
}
