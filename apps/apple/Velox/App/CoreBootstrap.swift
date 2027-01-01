import Foundation
@preconcurrency import VeloxCoreBindings
import VeloxPlayer
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// Creates the app's one `CoreHost` at launch and keeps it informed.
enum CoreBootstrap {
    /// Nil in sample screens, self-tests and unit test hosts.
    private(set) static var host: CoreHost?
    private static var network: NetworkWatcher?
    /// iPhone and iPad only; nil without a core.
    private(set) static var appFolder: AppFolderSync?

    static func start() {
        let process = ProcessInfo.processInfo
        #if DEBUG
        guard CoreLaunch.opensCore(arguments: process.arguments, environment: process.environment) else { return }
        let secrets: any FfiSecretStore = process.arguments.contains(CoreLaunch.memorySecretsArgument)
            ? MemorySecretStore()
            : KeychainSecretStore()
        #else
        let secrets: any FfiSecretStore = KeychainSecretStore()
        #endif
        guard host == nil else { return }
        let settings = CoreSettings.standard(interfaceLanguage: Bundle.main.preferredLocalizations.first ?? "en")
        let created = CoreHost(
            settings: settings,
            secrets: secrets,
            bookmarks: SecurityScopedBookmarks()
        )
        host = created
        PlayerModel.shared.library = { created.library(waitingUpTo: $0) }
        Artwork.pipeline.source = CoreArtworkSource(host: created)
        created.start()
        if let documents = settings.documentsDirectory {
            let folder = AppFolderSync(
                root: documents, file: settings.dataDirectory.appendingPathComponent("app-folder.json"),
                services: { await created.services() },
                removed: { created.events.onLibraryChanged(revision: 0) })
            appFolder = folder
            Task { await folder.start() }
        }
        network = NetworkWatcher(
            onMetered: { metered in
                Task { @MainActor in
                    created.setNetworkMetered(metered)
                    PlayerModel.shared.setNetworkMetered(metered)
                }
            },
            onChange: {
                Task { @MainActor in
                    created.networkChanged()
                    PlayerModel.shared.systemChanged(.networkChanged)
                    Artwork.pipeline.retryFailed()
                }
            }
        )
        // Pictures that could not be had from a source may be there now.
        let sources = created.events.sourceChanges()
        Task { @MainActor in
            for await status in sources where status.state == .online {
                Artwork.pipeline.retryFailed()
            }
        }
        observeForeground(created)
    }

    /// The notifications cover every window of the app. On a Mac an app counts
    /// as in the background while it is hidden, not merely inactive.
    private static func observeForeground(_ host: CoreHost) {
        #if os(macOS)
        let changes: [(Notification.Name, Bool)] = [
            (NSApplication.didHideNotification, false),
            (NSApplication.didUnhideNotification, true),
        ]
        #else
        let changes: [(Notification.Name, Bool)] = [
            (UIApplication.didEnterBackgroundNotification, false),
            (UIApplication.willEnterForegroundNotification, true),
        ]
        #endif
        for (name, foreground) in changes {
            // Kept for the life of the app, like the host.
            _ = NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated {
                    host.setForeground(foreground)
                    PlayerModel.shared.systemChanged(foreground ? .foreground : .background)
                    // What changed while the app was away.
                    if foreground { _ = Task { await appFolder?.check() } }
                }
            }
        }
    }
}
