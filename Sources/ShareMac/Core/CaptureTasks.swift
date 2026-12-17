import AppKit

/// What happens to a capture once it is taken (ShareX "After capture tasks").
struct CaptureTasks: Codable, Equatable {
    /// What a capture leaves on the clipboard. An upload that copies its link, or recognized text, replaces it.
    enum ClipboardContent: String, Codable, CaseIterable, Identifiable {
        case nothing, image, file, filePath

        var id: String { rawValue }

        var title: String {
            switch self {
            case .nothing: "Nothing"
            case .image: "The image"
            case .file: "The file"
            case .filePath: "The file's path"
            }
        }

        var needsFile: Bool { self == .file || self == .filePath }
    }

    var clipboard = ClipboardContent.image
    var save = true
    var upload = false
    var showPreview = true
    /// Annotate first; the other tasks run on what comes out of the editor.
    var openInEditor = false
    var pin = false
    var recognizeText = false
    var showInFinder = false
    var runScript = false
    /// Shell command for `runScript`; the file's path is `$1`.
    var script = ""
    /// Remove the local file once it is uploaded (or once the script ran, when nothing is uploaded).
    var deleteFile = false
    var playSound = true

    /// The script to run, when there is one.
    var scriptCommand: String? {
        let command = script.trimmingCharacters(in: .whitespacesAndNewlines)
        return runScript && !command.isEmpty ? command : nil
    }

    /// The tasks for a capture that has already been through the annotator or the editor.
    var afterAnnotation: CaptureTasks {
        var tasks = self
        tasks.openInEditor = false
        return tasks
    }
}

extension CaptureTasks {
    /// Every member is optional on disk, so task sets saved by other versions still load.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let fallback = CaptureTasks()
        func flag(_ key: CodingKeys, _ value: Bool) throws -> Bool { try container.decodeIfPresent(Bool.self, forKey: key) ?? value }
        let content = try container.decodeIfPresent(String.self, forKey: .clipboard).flatMap(ClipboardContent.init)
        self.init(clipboard: content ?? fallback.clipboard,
                  save: try flag(.save, fallback.save),
                  upload: try flag(.upload, fallback.upload),
                  showPreview: try flag(.showPreview, fallback.showPreview),
                  openInEditor: try flag(.openInEditor, fallback.openInEditor),
                  pin: try flag(.pin, fallback.pin),
                  recognizeText: try flag(.recognizeText, fallback.recognizeText),
                  showInFinder: try flag(.showInFinder, fallback.showInFinder),
                  runScript: try flag(.runScript, fallback.runScript),
                  script: try container.decodeIfPresent(String.self, forKey: .script) ?? fallback.script,
                  deleteFile: try flag(.deleteFile, fallback.deleteFile),
                  playSound: try flag(.playSound, fallback.playSound))
    }
}

/// A capture action with its own shortcut and, when the defaults don't fit, its own after-capture
/// tasks (a ShareX hotkey). Every action has one built-in workflow; the user can add more.
struct Workflow: Codable, Identifiable, Equatable {
    var id = UUID()
    var action: HotkeyAction
    var shortcut: Shortcut?
    /// nil uses the default tasks from Settings › General.
    var tasks: CaptureTasks?
    /// The user's name for a workflow they added.
    var name: String?
    /// One per action, made by the app: its shortcut can be cleared, but it cannot be removed.
    var isBuiltIn = false

    var title: String {
        let name = name?.trimmingCharacters(in: .whitespaces) ?? ""
        return name.isEmpty ? action.title : name
    }

    /// The built-in workflows with their default shortcuts.
    static var builtIn: [Workflow] {
        HotkeyAction.allCases.map { Workflow(action: $0, shortcut: $0.defaultShortcut, isBuiltIn: true) }
    }
}

extension Workflow {
    /// Only the action is required on disk, so workflows saved by other versions still load.
    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.init(id: try container.decodeIfPresent(UUID.self, forKey: .id) ?? UUID(),
                  action: try container.decode(HotkeyAction.self, forKey: .action),
                  shortcut: try container.decodeIfPresent(Shortcut.self, forKey: .shortcut),
                  tasks: try container.decodeIfPresent(CaptureTasks.self, forKey: .tasks),
                  name: try container.decodeIfPresent(String.self, forKey: .name),
                  isBuiltIn: try container.decodeIfPresent(Bool.self, forKey: .isBuiltIn) ?? false)
    }
}

/// Runs the user's shell command on a capture file (ShareX "Actions").
enum CaptureScript {
    private static let timeout: Duration = .seconds(60)

    /// Runs `command` in a login zsh, so tools from Homebrew are found, with the file's path as `$1`.
    /// Returns nil when it exited with 0, else a short description of what went wrong.
    static func run(_ command: String, on file: URL) async -> String? {
        let log = FileManager.default.temporaryDirectory.appendingPathComponent("ShareMac-script-\(UUID().uuidString).log")
        FileManager.default.createFile(atPath: log.path, contents: nil)
        defer { try? FileManager.default.removeItem(at: log) }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/zsh")
        process.arguments = ["-l", "-c", command, "sharemac", file.path]
        process.currentDirectoryURL = file.deletingLastPathComponent()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        // A file, not a pipe: nothing has to drain it while the script runs.
        process.standardError = try? FileHandle(forWritingTo: log)

        let started = ContinuousClock.now
        let watchdog = Task {
            try await Task.sleep(for: timeout)
            if process.isRunning { process.terminate() }
        }
        let status: Int32? = await withCheckedContinuation { continuation in
            process.terminationHandler = { continuation.resume(returning: $0.terminationStatus) }
            do {
                try process.run()
            } catch {
                process.terminationHandler = nil
                continuation.resume(returning: nil)
            }
        }
        watchdog.cancel()
        guard let status else { return "The script could not be started" }
        if status == 0 { return nil }
        if process.terminationReason == .uncaughtSignal, ContinuousClock.now - started >= timeout {
            return "The script was stopped after a minute"
        }
        let errors = (try? String(contentsOf: log, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let lastLine = errors.split(separator: "\n").last.map(String.init) ?? ""
        return lastLine.isEmpty ? "The script failed (exit \(status))" : "The script failed: \(lastLine.prefix(160))"
    }
}
