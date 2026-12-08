import AppKit
import Combine
import Sparkle

/// Auto-updates from GitHub releases with Sparkle. The feed (`SUFeedURL` in Info.plist) is the
/// `appcast.xml` that `.github/workflows/release.yml` attaches to every release; updates are
/// verified against `SUPublicEDKey`.
@MainActor
final class Updater: ObservableObject {
    static let shared = Updater()

    static let currentVersion = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "?"

    @Published private(set) var canCheckForUpdates = false
    private let userDriverDelegate = MenuBarUserDriverDelegate()
    private let controller: SPUStandardUpdaterController

    private init() {
        let delegate = userDriverDelegate
        controller = SPUStandardUpdaterController(startingUpdater: false, updaterDelegate: nil, userDriverDelegate: delegate)
        controller.updater.publisher(for: \.canCheckForUpdates).assign(to: &$canCheckForUpdates)
    }

    func start() {
        // Sparkle updates an app bundle in place; a bare `swift run` binary has nothing to update.
        guard Bundle.main.bundleURL.pathExtension == "app" else { return }
        controller.startUpdater()
    }

    func checkForUpdates() {
        controller.checkForUpdates(nil)
    }

    var automaticallyChecks: Bool {
        get { controller.updater.automaticallyChecksForUpdates }
        set {
            objectWillChange.send()
            controller.updater.automaticallyChecksForUpdates = newValue
        }
    }

    var automaticallyInstalls: Bool {
        get { controller.updater.automaticallyDownloadsUpdates }
        set {
            objectWillChange.send()
            controller.updater.automaticallyDownloadsUpdates = newValue
        }
    }
}

/// ShareMac is a menu bar app and is rarely active, so an update alert from a scheduled check
/// would open behind other apps' windows. Activate the app first so the alert is seen.
private final class MenuBarUserDriverDelegate: NSObject, SPUStandardUserDriverDelegate {
    var supportsGentleScheduledUpdateReminders: Bool { true }

    func standardUserDriverWillHandleShowingUpdate(_ handleShowingUpdate: Bool, forUpdate update: SUAppcastItem, state: SPUUserUpdateState) {
        guard handleShowingUpdate, !state.userInitiated else { return }
        MainActor.assumeIsolated { NSApp.activate() }
    }
}
