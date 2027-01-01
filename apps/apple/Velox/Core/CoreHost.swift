import Foundation
import Observation
@preconcurrency import VeloxCoreBindings

/// Why the core could not be opened.
nonisolated enum CoreOpenFailure: Equatable, Sendable {
    /// The database could not be created, read or written.
    case storage
    /// `shutdown()` was called.
    case closed
    case other
}

/// Owns the app's one core: opens it, reports its state and closes it.
@Observable
final class CoreHost {
    enum State {
        case opening
        case ready(CoreServices)
        case failed(CoreOpenFailure)
    }

    private(set) var state: State = .opening

    /// Changes from the core. Subscriptions survive a retry and end on shutdown.
    nonisolated let events = CoreEvents()
    /// Folders the user has granted; `add` one before connecting a local source.
    nonisolated let folders: LocalRootStore

    nonisolated private let settings: CoreSettings
    nonisolated private let secrets: any FfiSecretStore
    nonisolated private let gate = CoreGate()
    private var openTask: Task<Void, Never>?
    private var waiters: [CheckedContinuation<CoreServices?, Never>] = []
    private var foreground = true
    private var metered: Bool?

    init(settings: CoreSettings, secrets: any FfiSecretStore, bookmarks: any FolderBookmarks) {
        self.settings = settings
        self.secrets = secrets
        folders = LocalRootStore(
            file: settings.foldersURL,
            documents: settings.documentsDirectory,
            bookmarks: bookmarks
        )
    }

    /// Opens the core off the main thread. Does nothing while it is opening,
    /// open or shut down.
    func start() {
        guard openTask == nil, !gate.isClosed else { return }
        if case .ready = state { return }
        state = .opening
        gate.begin()
        openTask = Task.detached { [weak self, settings, secrets, folders, events, gate] in
            let result = await Self.open(settings, secrets: secrets, folders: folders, events: events)
            let services = try? result.get()
            if !gate.settle(services) {
                services?.core.shutdown()
            }
            await self?.finishOpening(result)
        }
    }

    func retry() {
        start()
    }

    /// The services once the current attempt is over; nil when it failed.
    func services() async -> CoreServices? {
        switch state {
        case .ready(let services): services
        case .failed: nil
        case .opening: await withCheckedContinuation { waiters.append($0) }
        }
    }

    /// The library for a player that is about to open a file. Waits at most
    /// `timeout` seconds while the core is opening; not for the main thread.
    nonisolated func library(waitingUpTo timeout: TimeInterval) -> FfiLibrary? {
        gate.wait(upTo: timeout)?.library
    }

    /// Going to the background never closes the core.
    func setForeground(_ value: Bool) {
        foreground = value
        gate.current?.core.setForeground(foreground: value)
    }

    /// Kept until the core is open.
    func setNetworkMetered(_ value: Bool) {
        metered = value
        gate.current?.core.setNetworkMetered(metered: value)
    }

    func networkChanged() {
        gate.current?.core.onNetworkChanged()
    }

    /// Closes the core for good: pending calls return and every stream ends.
    func shutdown() {
        shutdownNow()
        state = .failed(.closed)
        resumeWaiters(nil)
    }

    /// The part of `shutdown()` that may run on any thread, for quitting.
    nonisolated func shutdownNow() {
        let services = gate.close()
        services?.core.shutdown()
        events.finish()
    }

    private func finishOpening(_ result: Result<CoreServices, CoreOpenFailureError>) {
        openTask = nil
        if gate.isClosed {
            state = .failed(.closed)
            resumeWaiters(nil)
            return
        }
        switch result {
        case .success(let services):
            if let metered { services.core.setNetworkMetered(metered: metered) }
            if !foreground {
                services.core.setForeground(foreground: false)
            }
            state = .ready(services)
            resumeWaiters(services)
        case .failure(let error):
            state = .failed(error.failure)
            resumeWaiters(nil)
        }
    }

    private func resumeWaiters(_ services: CoreServices?) {
        let waiting = waiters
        waiters = []
        for waiter in waiting {
            waiter.resume(returning: services)
        }
    }

    nonisolated private static func open(
        _ settings: CoreSettings,
        secrets: any FfiSecretStore,
        folders: LocalRootStore,
        events: CoreEvents
    ) async -> Result<CoreServices, CoreOpenFailureError> {
        do {
            try prepareDirectory(settings.dataDirectory)
            try FileManager.default.createDirectory(
                at: settings.cacheDirectory, withIntermediateDirectories: true
            )
        } catch {
            return .failure(CoreOpenFailureError(failure: .storage))
        }
        do {
            let core = try await FfiCore.open(
                config: FfiCoreConfig(
                    databasePath: settings.databaseURL.path,
                    cacheDir: settings.cacheDirectory.path,
                    language: settings.language,
                    libraryFromNames: true
                ),
                secretStore: secrets,
                localRoots: folders,
                listener: events
            )
            protectDatabase(settings.databaseURL)
            // The core does not keep the key, so every open sets it again. A
            // key it cannot use only means no lookups.
            try? core.setMetadataKey(key: settings.metadataKey)
            return .success(CoreServices(core: core))
        } catch FfiCoreError.Storage {
            return .failure(CoreOpenFailureError(failure: .storage))
        } catch {
            return .failure(CoreOpenFailureError(failure: .other))
        }
    }

    /// Creates the folder for the database. On iOS, files in it stay readable
    /// after the first unlock, so a locked device can still save progress.
    nonisolated private static func prepareDirectory(_ directory: URL) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        try FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: directory.path
        )
        #endif
    }

    /// Files made by an earlier version may carry another protection class.
    nonisolated private static func protectDatabase(_ database: URL) {
        #if os(iOS)
        for suffix in ["", "-wal", "-shm"] {
            try? FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
                ofItemAtPath: database.path + suffix
            )
        }
        #endif
    }
}

nonisolated struct CoreOpenFailureError: Error {
    let failure: CoreOpenFailure
}
