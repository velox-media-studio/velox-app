// Adding and managing sources on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreSourceSetupClient: SourceSetupClient {
    private let host: CoreHost
    private let willRemove: @Sendable (UInt64) async -> Void
    private let nearbyAsks = NearbyAsks()

    init(host: CoreHost, willRemove: @escaping @Sendable (UInt64) async -> Void = { _ in }) {
        self.host = host
        self.willRemove = willRemove
    }

    func resolveNearbyNow(_ id: NearbyServer.ID) {
        nearbyAsks.ask(id)
    }

    func startConnect(_ draft: SourceDraft) -> any ConnectAttempt {
        CoreConnectAttempt(host: host, draft: draft)
    }

    func nearbyServers() -> AsyncStream<NearbyUpdate> {
        #if canImport(Network) && canImport(dnssd)
        var resolver = BonjourResolver()
        #if DEBUG
        let arguments = ProcessInfo.processInfo.arguments
        resolver.listsThisDevice = arguments.contains("-nearbyIncludeSelf")
        // `-nearbyOnly a.local,b.local`: screenshots list the test's servers
        // and nothing else that is on the network.
        if let flag = arguments.firstIndex(of: "-nearbyOnly"), flag + 1 < arguments.count {
            resolver.onlyHosts = arguments[flag + 1].split(separator: ",").map(String.init)
        }
        #endif
        return NearbyDiscovery.updates(browser: BonjourBrowser(), resolver: resolver, asks: nearbyAsks)
        #else
        return AsyncStream { $0.finish() }
        #endif
    }

    func localNetworkDenied() async -> Bool {
        #if canImport(Network) && canImport(dnssd)
        await BonjourBrowser.isLocalNetworkDenied()
        #else
        false
        #endif
    }

    func setDeviceName(_ name: String) async {
        (try? await host.openServices())?.sources.setDeviceName(name: name)
    }

    func serverFailure(source: UInt64) async -> ServerFailure? {
        (try? await host.openServices())?.sources.serverFailure(sourceId: source).map(ServerFailure.init)
    }

    func editFailure(source: UInt64) async -> ServerFailure? {
        (try? await host.openServices())?.sources.editFailure(sourceId: source).map(ServerFailure.init)
    }

    func rename(source: UInt64, name: String) async throws {
        let services = try await host.openServices()
        try await coreCall { try await services.sources.rename(sourceId: source, name: name) }
    }

    func updateConnection(source: UInt64, update: ConnectionUpdate) -> any SetupOperation<Void> {
        let host = host
        return CoreOperation { cancel in
            try await host.openServices().sources.updateConnection(
                sourceId: source, update: update.ffi, cancel: cancel)
        }
    }

    /// Also contacts the source, so that its state is up to date.
    func trustCertificate(source: UInt64, sha256: String) async throws {
        let services = try await host.openServices()
        try await coreCall {
            try await services.sources.trustCertificate(sourceId: source, sha256: sha256)
        }
        // How that goes is reported as the source's state.
        _ = try? await services.sources.check(sourceId: source, cancel: nil)
    }

    func setCheckOnOpen(source: UInt64, checkOnOpen: Bool) async throws {
        let services = try await host.openServices()
        try await coreCall {
            try await services.sources.setCheckOnOpen(sourceId: source, checkOnOpen: checkOnOpen)
        }
    }

    /// Also forgets the bookmark of a local folder.
    func remove(source: UInt64) async throws {
        let services = try await host.openServices()
        let folders = host.folders
        await willRemove(source)
        try await coreCall {
            let saved = try await services.sources.list().first { $0.id == source }
            try await services.sources.remove(sourceId: source)
            if let saved, saved.kind == .local { try folders.remove(saved.displayAddress) }
        }
    }

    func libraryFolders(source: UInt64) async throws -> [LibraryFolderRule] {
        let services = try await host.openServices()
        return try await coreCall {
            try await services.library.listLibraryFolders(sourceId: source).map(LibraryFolderRule.init)
        }
    }

    /// Scans afterwards, so that newly included folders show up.
    func setLibraryFolders(source: UInt64, rules: [LibraryFolderRule]) async throws {
        let services = try await host.openServices()
        try await coreCall {
            try await services.library.setLibraryFolders(sourceId: source, rules: rules.map(\.ffi))
            if rules.contains(where: \.included) {
                try services.core.startScan(sourceId: source, path: nil)
            }
        }
    }

    func suggestFolders(source: UInt64) -> any SetupOperation<FolderSuggestions> {
        let host = host
        return CoreOperation { cancel in
            try await FolderSuggestions(
                host.openServices().sources.suggestFolders(sourceId: source, cancel: cancel))
        }
    }
}

/// A connection being made. The core's attempt is let go once it has answered,
/// so that releasing the connection leaves nothing behind.
nonisolated final class CoreConnectAttempt: ConnectAttempt, @unchecked Sendable {
    private let lock = NSLock()
    private var attempt: FfiConnectAttempt?
    private var cancelled = false
    private var task: Task<CoreDraftConnection, any Error>?
    /// Why a media server attempt failed. Read before the attempt is let go.
    private var failure: ServerFailure?

    init(host: CoreHost, draft: SourceDraft) {
        task = Task.detached { [weak self] in
            try await coreCall {
                let services = try await host.openServices()
                guard let pending = self?.start(services, draft) else { throw SourceError.cancelled }
                defer { self?.lock.withLock { self?.attempt = nil } }
                do {
                    return CoreDraftConnection(try await pending.result())
                } catch {
                    let why = pending.serverFailure().map(ServerFailure.init)
                    self?.lock.withLock { self?.failure = why }
                    throw error
                }
            }
        }
    }

    private func start(_ services: CoreServices, _ draft: SourceDraft) -> FfiConnectAttempt? {
        lock.withLock {
            if cancelled { return nil }
            attempt = services.sources.startConnect(draft: draft.ffi)
            return attempt
        }
    }

    func result() async throws -> any DraftConnection {
        guard let task else { throw SourceError.cancelled }
        let answer = await withTaskCancellationHandler {
            await task.result
        } onCancel: {
            cancel()
        }
        if lock.withLock({ cancelled }) { throw SourceError.cancelled }
        return try answer.get()
    }

    func serverFailure() async -> ServerFailure? {
        lock.withLock { failure }
    }

    func cancel() {
        let pending = lock.withLock {
            cancelled = true
            return attempt
        }
        pending?.cancel()
    }

    deinit {
        attempt?.cancel()
    }
}

nonisolated final class CoreDraftConnection: DraftConnection {
    private let draft: FfiDraftConnection
    let info: DraftInfo

    init(_ draft: FfiDraftConnection) {
        self.draft = draft
        var found = DraftInfo(draft.info())
        // A server may turn out to be the other kind than the one picked.
        found.kind = SourceKind(draft.kind())
        info = found
    }

    func openFolder(_ path: String, order: FolderOrder, showAll: Bool) -> any FolderListing {
        let draft = draft
        return CoreFolderListing { draft.openFolder(path: path, order: order.ffi, showAll: showAll) }
    }

    func summarize(_ paths: [String]) -> any FolderSummaries {
        let draft = draft
        return CoreFolderSummaries { draft.summarize(paths: paths) }
    }

    func suggestFolders() -> any SetupOperation<FolderSuggestions> {
        let draft = draft
        return CoreOperation { cancel in
            try await FolderSuggestions(draft.suggestFolders(cancel: cancel))
        }
    }

    func save(name: String, checkOnOpen: Bool, selections: [FolderSelection]) async throws -> SourceItem {
        let picked = selections.map { FfiFolderSelection(path: $0.path, kind: $0.kind.ffi) }
        return try await coreCall {
            try await SourceItem(draft.save(name: name, checkOnOpen: checkOnOpen, selections: picked))
        }
    }
}
