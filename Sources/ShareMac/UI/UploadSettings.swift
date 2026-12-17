import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Settings › Upload. Starts as one section that asks for a destination; what to pick and what to
/// do after an upload only show up once there is something to pick from.
struct UploadSettings: View {
    @ObservedObject private var prefs = Preferences.shared
    @ObservedObject private var destinations = UploadDestinations.shared
    @ViewState private var editingBucket = false
    @ViewState private var importError: String?

    var body: some View {
        let isEmpty = destinations.custom.isEmpty && !destinations.s3.isConfigured
        return Form {
            Section {
                if isEmpty {
                    Text("Nothing is uploaded until you add a destination: a ShareX custom uploader (.sxcu file) or an S3-compatible bucket.")
                        .foregroundStyle(.secondary)
                }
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
                if destinations.s3.isConfigured {
                    LabeledContent {
                        Button("Edit…") { editingBucket = true }
                    } label: {
                        Text(destinations.name(of: .s3))
                        Text(URLComponents(string: destinations.s3.endpoint)?.host ?? destinations.s3.endpoint)
                    }
                }
                HStack {
                    Button("Import ShareX Uploader…") { chooseUploaders() }
                    if !destinations.s3.isConfigured {
                        Button("Add S3 Bucket…") { editingBucket = true }
                    }
                }
                if let importError {
                    Text(importError)
                        .font(.callout)
                        .foregroundStyle(.red)
                }
            } header: {
                Text("Destinations")
            }

            let choices = UploadKind.allCases.filter(offersChoice)
            if !choices.isEmpty {
                Section("Where uploads go") {
                    ForEach(choices, id: \.self) { destinationPicker($0) }
                }
            }

            if !isEmpty {
                Section("After upload") {
                    Toggle("Copy the link", isOn: $prefs.copyLinkAfterUpload)
                    Toggle("Open the link", isOn: $prefs.openLinkAfterUpload)
                    Toggle("Show a QR code", isOn: $prefs.showQRAfterUpload)
                    if destinations.destination(for: .urlShortener) != nil {
                        Toggle("Shorten the link", isOn: $prefs.shortenLinkAfterUpload)
                    }
                    PatternField(title: "Name on the server", text: $prefs.uploadNamePattern, prompt: "Same as the file")
                }
            }
        }
        .formStyle(.grouped)
        .dropDestination(for: URL.self) { urls, _ in
            importUploaders(urls)
            return true
        }
        .sheet(isPresented: $editingBucket) { BucketSheet() }
    }

    /// A picker is only worth a row when there is something to decide: more than one destination can
    /// take this kind, or one can and none is chosen.
    private func offersChoice(_ kind: UploadKind) -> Bool {
        let options = destinations.options(for: kind)
        return options.count > 1 || (options.count == 1 && destinations.selection[kind] != options[0])
    }

    private func destinationPicker(_ kind: UploadKind) -> some View {
        let options = destinations.options(for: kind)
        let selection = Binding<UploadDestination?>(
            // A choice that is gone (its bucket or uploader was removed) reads as none.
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

/// Sheet with the S3 bucket: where it is, the keys, and how its links look.
private struct BucketSheet: View {
    @ObservedObject private var destinations = UploadDestinations.shared
    @Environment(\.dismiss) private var dismiss
    /// The secret as typed; loaded from the keychain when the sheet opens.
    @ViewState private var secret = ""

    var body: some View {
        VStack(spacing: 0) {
            Form {
                Section {
                    TextField("Endpoint", text: $destinations.s3.endpoint, prompt: Text("https://s3.eu-central-1.amazonaws.com"))
                    TextField("Region", text: $destinations.s3.region, prompt: Text("us-east-1 (auto for R2)"))
                    TextField("Bucket", text: $destinations.s3.bucket)
                } header: {
                    Text("S3-compatible bucket")
                }
                Section {
                    TextField("Access key ID", text: $destinations.s3.accessKeyID)
                    SecureField("Secret access key", text: Binding(get: { secret }, set: {
                        secret = $0
                        destinations.s3Secret = $0
                    }))
                } footer: {
                    Text("The secret key is kept in your keychain.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section("Links") {
                    PatternField(title: "Folder", text: $destinations.s3.keyPrefix, prompt: "None", allowsFolders: true)
                    TextField("Public address", text: $destinations.s3.publicBaseURL, prompt: Text("https://cdn.example.com"))
                    Toggle(isOn: $destinations.s3.usePathStyle) {
                        Text("Path-style addresses")
                        Text("endpoint/bucket/file instead of bucket.endpoint/file")
                    }
                    Toggle("Make uploads public", isOn: $destinations.s3.publicReadACL)
                        .help("Sends the public-read ACL with every upload")
                }
            }
            .formStyle(.grouped)
            .autocorrectionDisabled()
            Divider()
            HStack {
                Button("Remove Bucket", role: .destructive) {
                    destinations.removeS3()
                    dismiss()
                }
                Spacer()
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(16)
        }
        .frame(width: 460, height: 540)
        .onAppear { secret = destinations.s3Secret }
    }
}
