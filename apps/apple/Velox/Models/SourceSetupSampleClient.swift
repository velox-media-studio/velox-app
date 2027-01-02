// Debug-only stand-in for the core: the host of the address decides the answer.
//
//   192.168.1.20 or nas.example   connects
//   192.168.1.21                  offline
//   192.168.1.22                  wrong password (the password "velox" works)
//   192.168.1.23                  certificate not trusted until confirmed
//   192.168.1.24                  already added
//   192.168.1.25                  will not list shares ("192.168.1.25/media" works)
//   192.168.1.26                  connects after a minute
//
// Media servers, besides the addresses above (.20 and .31 connect):
//   192.168.1.32                  not a media server
//   192.168.1.33                  answers as Emby
//   192.168.1.34                  too old
//   192.168.1.35                  account disabled
//   192.168.1.36                  moved to another address
//   192.168.1.37                  timed out
//   192.168.1.38                  no library that can be played
//   192.168.1.39                  certificate changed
//   192.168.1.40                  another server (when editing)
//   anything else                 offline
#if DEBUG
import Foundation

nonisolated final class SampleSourceSetupClient: SourceSetupClient, @unchecked Sendable {
    static let certificate = Certificate(
        sha256: "3f9a1c27b4e85d06a1f2c93e7b5d40821e6c9af03b7d52c4e8a1096fd2b35c71",
        subject: "nas.local", notBefore: "2026-03-01", notAfter: "2028-03-01"
    )

    private let sources: SampleSourcesClient
    private let lock = NSLock()
    /// Saved addresses, to answer "already added".
    private var saved: [String: UInt64] = [:]
    private var count: UInt64 = 0
    private var failedAddresses: [UInt64: String] = [:]

    init(sources: SampleSourcesClient) {
        self.sources = sources
    }

    func startConnect(_ draft: SourceDraft) -> any ConnectAttempt {
        let slow = SourceSetupRules.host(of: draft.address) == "192.168.1.26"
        return SampleAttempt(
            operation: SampleOperation(delay: slow ? .seconds(60) : .milliseconds(700)) {
                try self.connect(draft)
            },
            failure: Self.failure(at: draft.address))
    }

    static func failure(at address: String) -> ServerFailure? {
        switch SourceSetupRules.host(of: address) {
        case "192.168.1.34": .tooOld(version: "10.8.13", minimum: "10.9")
        case "192.168.1.35": .accountDisabled
        case "192.168.1.36": .addressChanged(address: "https://192.168.1.31:8920")
        case "192.168.1.37": .timedOut
        case "192.168.1.40": .differentServer
        default: nil
        }
    }

    func serverFailure(source: UInt64) async -> ServerFailure? {
        if sources.caseName.hasSuffix("server-moved") {
            return .addressChanged(address: "https://192.168.1.31:8920")
        }
        return nil
    }

    func editFailure(source: UInt64) async -> ServerFailure? {
        guard let address = locked({ failedAddresses[source] }) else { return nil }
        return Self.failure(at: address)
    }

    private func connect(_ draft: SourceDraft) throws -> any DraftConnection {
        var existing: UInt64?
        var kind = draft.kind
        switch SourceSetupRules.host(of: draft.address) {
        case "192.168.1.20", "nas.example", "192.168.1.26":
            break
        case "192.168.1.31" where kind.isMediaServer, "192.168.1.38":
            break
        case "192.168.1.33":
            kind = .emby
        case "192.168.1.32":
            throw SourceError.notAServer
        case "192.168.1.34":
            throw SourceError.unsupported
        case "192.168.1.35":
            throw SourceError.permissionDenied(account: draft.username)
        case "192.168.1.36", "192.168.1.40":
            throw SourceError.other
        case "192.168.1.39":
            if draft.trustedCertificate != Self.certificate.sha256 {
                throw SourceError.certificateChanged(expected: ["00"], presented: Self.certificate)
            }
        case "192.168.1.22":
            if draft.password != "velox" { throw SourceError.wrongPassword }
        case "192.168.1.23":
            if draft.trustedCertificate != Self.certificate.sha256 {
                throw SourceError.certificateUntrusted(certificate: Self.certificate)
            }
        case "192.168.1.24":
            existing = SampleSourcesClient.nasID
        case "192.168.1.25":
            if !draft.address.contains("/") { throw SourceError.shareListingDenied }
        default:
            throw SourceError.offline
        }
        let address = draft.address
        let library = SourceSetupRules.host(of: address) == "192.168.1.38"
            ? SampleServer.nothingPlayable : SampleServer.suggestions
        return SampleConnection(
            client: self, sources: sources, kind: kind, libraries: kind.isMediaServer ? library : nil,
            info: DraftInfo(
                canonicalAddress: address,
                unencrypted: SourceSetupRules.isUnencrypted(kind: draft.kind, address: address),
                existingSourceId: existing ?? locked { saved[address] },
                suggestedName: kind.isMediaServer ? "书房 \(kind == .emby ? "Emby" : "Jellyfin")"
                    : SourceSetupRules.host(of: address) == "192.168.1.20" ? "Living-NAS" : nil,
                username: draft.username, kind: kind
            )
        )
    }

    fileprivate func save(
        _ info: DraftInfo, kind: SourceKind, name: String, checkOnOpen: Bool, scanning: Bool
    ) -> SourceItem {
        let id = locked {
            count += 1
            saved[info.canonicalAddress] = 200 + count
            return 200 + count
        }
        let source = SourceItem(
            id: id, kind: kind, name: name, displayAddress: info.canonicalAddress, username: info.username,
            state: .online, checkOnOpen: checkOnOpen
        )
        sources.add(
            source, showingFoldersOf: kind.isMediaServer ? SampleSourcesClient.jellyfinID : SampleSourcesClient.nasID,
            scanning: scanning && !kind.isMediaServer)
        return source
    }

    static let suggestions = FolderSuggestions(items: [
        SuggestedFolder(path: "影音/电影", name: "电影", kind: .movie, selected: true, subfolderCount: 96),
        SuggestedFolder(path: "影音/剧集", name: "剧集", kind: .show, selected: true, subfolderCount: 31),
        SuggestedFolder(path: "影音/动画", name: "动画", kind: .auto, selected: true, subfolderCount: 14),
        SuggestedFolder(path: "影音/家庭录像", name: "家庭录像", videoCount: 2000),
        SuggestedFolder(path: "照片", name: "照片", photoCount: 24),
        SuggestedFolder(path: "备份", name: "备份", locked: true),
    ])

    func nearbyServers() -> AsyncStream<NearbyUpdate> {
        AsyncStream { continuation in
            #if DEBUG
            if ProcessInfo.processInfo.arguments.contains("-uiNearbyDenied") {
                return _ = continuation.yield(NearbyUpdate(denied: true))
            }
            #endif
            let search = Task {
                try await Task.sleep(for: .milliseconds(500))
                continuation.yield(NearbyUpdate(servers: [
                    NearbyServer(id: "nas", name: "Living-NAS", address: "192.168.1.20", kind: .smb),
                    NearbyServer(
                        id: "study", name: "study-server", address: "192.168.1.31", kind: .jellyfin,
                        note: "Jellyfin"),
                ]))
            }
            continuation.onTermination = { _ in search.cancel() }
        }
    }

    // MARK: Settings

    func rename(source: UInt64, name: String) async throws {
        await sources.change(source) { $0.name = name }
    }

    func updateConnection(source: UInt64, update: ConnectionUpdate) -> any SetupOperation<Void> {
        SampleOperation<Void>(delay: .milliseconds(700)) {
            let item = try await self.sources.sources().first { $0.id == source }
            guard let item else { throw SourceError.sourceRemoved }
            self.locked { self.failedAddresses[source] = nil }
            let draft = SourceDraft(
                kind: item.kind, address: update.address ?? item.displayAddress,
                username: update.username ?? item.username,
                password: update.password ?? (item.state == .wrongPassword ? nil : "velox"),
                trustedCertificate: update.trustedCertificate)
            do {
                _ = try self.connect(draft)
            } catch {
                self.locked { self.failedAddresses[source] = draft.address }
                throw error
            }
            await self.sources.change(source) {
                $0.displayAddress = draft.address
                $0.username = draft.username.flatMap { $0.isEmpty ? nil : $0 }
                $0.state = .online
            }
        }
    }

    func trustCertificate(source: UInt64, sha256: String) async throws {
        await sources.change(source) { $0.state = .online }
    }

    func setCheckOnOpen(source: UInt64, checkOnOpen: Bool) async throws {
        await sources.change(source) { $0.checkOnOpen = checkOnOpen }
    }

    func remove(source: UInt64) async throws { sources.removeSource(source) }

    func libraryFolders(source: UInt64) async throws -> [LibraryFolderRule] { sources.rules(source) }

    func setLibraryFolders(source: UInt64, rules: [LibraryFolderRule]) async throws {
        try await sources.setRules(rules, source: source)
    }

    func suggestFolders(source: UInt64) -> any SetupOperation<FolderSuggestions> {
        let server = source == SampleSourcesClient.jellyfinID
        return SampleOperation(delay: .milliseconds(300)) { server ? SampleServer.suggestions : Self.suggestions }
    }

    private func locked<T>(_ body: () -> T) -> T {
        lock.lock()
        defer { lock.unlock() }
        return body()
    }
}

private nonisolated final class SampleOperation<Value: Sendable>: SetupOperation {
    private let task: Task<Value, any Error>

    init(delay: Duration, _ work: @escaping @Sendable () async throws -> Value) {
        task = Task {
            try await Task.sleep(for: delay)
            return try await work()
        }
    }

    func result() async throws -> Value {
        do {
            return try await task.value
        } catch is CancellationError {
            throw SourceError.cancelled
        }
    }

    func cancel() { task.cancel() }
}

private nonisolated struct SampleAttempt: ConnectAttempt {
    let operation: SampleOperation<any DraftConnection>

    let failure: ServerFailure?

    func result() async throws -> any DraftConnection { try await operation.result() }
    func serverFailure() async -> ServerFailure? { failure }
    func cancel() { operation.cancel() }
}

private nonisolated struct SampleConnection: DraftConnection {
    let client: SampleSourceSetupClient
    let sources: SampleSourcesClient
    let kind: SourceKind
    /// Set for media servers.
    var libraries: FolderSuggestions? = nil
    let info: DraftInfo

    func openFolder(_ path: String, order: FolderOrder, showAll: Bool) -> any FolderListing {
        sources.openFolder(
            FolderRef(sourceId: SampleSourcesClient.nasID, path: path), order: order, showAll: showAll)
    }

    func summarize(_ paths: [String]) -> any FolderSummaries {
        sources.summarize(source: SampleSourcesClient.nasID, paths: paths)
    }

    func suggestFolders() -> any SetupOperation<FolderSuggestions> {
        let found = libraries ?? SampleSourceSetupClient.suggestions
        return SampleOperation(delay: .milliseconds(400)) { found }
    }

    func save(name: String, checkOnOpen: Bool, selections: [FolderSelection]) async throws -> SourceItem {
        try await Task.sleep(for: .milliseconds(300))
        return client.save(info, kind: kind, name: name, checkOnOpen: checkOnOpen, scanning: !selections.isEmpty)
    }
}
#endif
