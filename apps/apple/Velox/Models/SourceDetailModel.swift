// The page of one source: what it shows besides the source itself, and what its
// rows do. No UI framework here.
import Foundation
import Observation

/// A saved source seen as a connection, so that the folder page of adding a
/// source can change its folders.
nonisolated struct SavedSourceConnection: DraftConnection {
    let source: SourceItem
    let info: DraftInfo
    let oldRules: [LibraryFolderRule]
    let sources: any SourcesClient
    let setup: any SourceSetupClient

    init(
        source: SourceItem, name: String, rules: [LibraryFolderRule],
        sources: any SourcesClient, setup: any SourceSetupClient
    ) {
        self.source = source
        self.sources = sources
        self.setup = setup
        oldRules = rules
        info = DraftInfo(
            canonicalAddress: source.displayAddress, suggestedName: name, username: source.username,
            kind: source.kind)
    }

    func openFolder(_ path: String, order: FolderOrder, showAll: Bool) -> any FolderListing {
        sources.openFolder(FolderRef(sourceId: source.id, path: path), order: order, showAll: showAll)
    }

    func summarize(_ paths: [String]) -> any FolderSummaries {
        sources.summarize(source: source.id, paths: paths)
    }

    func suggestFolders() -> any SetupOperation<FolderSuggestions> { setup.suggestFolders(source: source.id) }

    /// Only the folders are saved here.
    func save(name: String, checkOnOpen: Bool, selections: [FolderSelection]) async throws -> SourceItem {
        try await setup.setLibraryFolders(
            source: source.id, rules: LibraryRules.merged(old: oldRules, picked: selections))
        return source
    }
}

@MainActor
@Observable
final class SourceDetailModel {
    let id: UInt64
    let store: SourcesStore
    let setup: any SourceSetupClient
    let strings: SettingsStrings
    /// Library names kept from before, shown until the server answers.
    @ObservationIgnored private let names: SourceNameBook?

    /// `nil` until read.
    private(set) var rules: [LibraryFolderRule]?
    var toast: ToastMessage?
    /// Why a media server cannot be used, when the core knows.
    private(set) var serverFailure: ServerFailure?
    /// A media server's libraries by path: the paths are ids.
    private(set) var libraryNames: [String: String] = [:]
    private(set) var isReconnecting = false
    /// Set once the source is gone; the page then closes.
    private(set) var removed = false
    var confirmingRemoval = false
    /// The form that changes the address or login, or the folder page.
    var sheet: SourceSetupModel?
    var certificatePrompt: CertificatePrompt?
    /// What the switch shows while it is being saved.
    private var pendingCheckOnOpen: Bool?

    @ObservationIgnored private(set) var task: Task<Void, Never>?

    init(id: UInt64, store: SourcesStore, setup: any SourceSetupClient, locale: Locale, names: SourceNameBook? = nil) {
        self.names = names
        self.id = id
        self.store = store
        self.setup = setup
        strings = SettingsStrings(locale: locale)
    }

    private var client: any SourcesClient { store.client }
    var source: SourceItem? { store.state.source(id) }
    var scan: ScanState? { store.state.scans[id] }
    var isScanning: Bool { scan.map { !$0.phase.isFinal } ?? false }
    var problem: SourceProblem? { source.flatMap(SourceProblem.init) }
    var checkOnOpen: Bool { pendingCheckOnOpen ?? source?.checkOnOpen ?? false }

    var isServer: Bool { source?.kind.isMediaServer == true }

    func load() async {
        // What the source is decides what to read; the list may not be here yet.
        if source == nil { await store.reload() }
        rules = try? await setup.libraryFolders(source: id)
        guard isServer else { return }
        serverFailure = await setup.serverFailure(source: id)
        if let found = try? await setup.suggestFolders(source: id).result() {
            libraryNames = Dictionary(found.items.map { ($0.path, $0.name) }, uniquingKeysWith: { first, _ in first })
            names?.learn(found.items.map { FolderEntry(name: $0.name, path: $0.path, isFolder: true) }, source: id)
        }
    }

    /// What a folder or library in the media library is called.
    func folderName(_ path: String) -> String {
        guard isServer, !path.isEmpty else { return strings.folderName(path) }
        return libraryNames[path] ?? names?.name(of: FolderRef(sourceId: id, path: path))
            ?? SourceNameBook.unknown
    }

    private func perform(_ work: @escaping @MainActor () async -> Void) {
        task = Task { await work() }
    }

    private func fail(_ key: String = "toast.failed") { toast = ToastMessage(strings(key), kind: .problem) }

    // MARK: Name

    /// False when the name is empty; an unchanged name saves nothing.
    @discardableResult
    func rename(_ text: String) -> Bool {
        let name = SourceSetupRules.trimmed(text)
        guard !name.isEmpty else { return false }
        guard name != source?.name else { return true }
        perform { [self] in
            do {
                try await setup.rename(source: id, name: name)
                await store.refresh()
            } catch {
                fail()
            }
        }
        return true
    }

    // MARK: Connection

    func editConnection() {
        guard let source else { return }
        let model = SourceSetupModel(client: setup)
        model.edit(source, focusingUsername: source.kind.isMediaServer && problem != nil)
        if case .addressChanged(let address) = serverFailure { model.address = address }
        sheet = model
    }

    func finishSheet(_ outcome: SetupOutcome) {
        sheet = nil
        guard case .saved = outcome else { return }
        perform { [self] in
            await store.refresh()
            await load()
        }
    }

    func reconnect() {
        guard !isReconnecting else { return }
        isReconnecting = true
        perform { [self] in
            defer { isReconnecting = false }
            do {
                try await client.reconnect(source: id)
                await store.refresh()
                serverFailure = nil
            } catch {
                await store.refresh()
                if isServer { serverFailure = await setup.serverFailure(source: id) }
                fail("toast.offline")
            }
        }
    }

    func showCertificate() {
        guard let source else { return }
        switch source.state {
        case .certificateUntrusted(let certificate):
            certificatePrompt = CertificatePrompt(address: source.displayAddress, certificate: certificate)
        case .certificateChanged(_, let presented):
            certificatePrompt = CertificatePrompt(
                address: source.displayAddress, certificate: presented, changed: true)
        default:
            break
        }
    }

    func trustCertificate() {
        guard let prompt = certificatePrompt else { return }
        certificatePrompt = nil
        perform { [self] in
            do {
                try await setup.trustCertificate(source: id, sha256: prompt.certificate.sha256)
                await store.refresh()
            } catch {
                fail()
            }
        }
    }

    /// Takes a local folder picked again.
    func relocate(to url: URL) {
        perform { [self] in
            do {
                if let relocating = client as? any LocalFolderRelocating {
                    try await relocating.relocateLocalFolder(source: id, url: url)
                } else if let adding = client as? any LocalFolderAdding {
                    try await adding.addLocalFolder(url)
                } else {
                    return fail()
                }
                await store.refresh()
            } catch SourceError.alreadyExists {
                fail("toast.folderUsed")
            } catch {
                await store.refresh()
                fail()
            }
        }
    }

    // MARK: Folders

    func changeFolders() {
        guard let source, let rules else { return }
        if problem != nil { return fail("toast.offline") }
        let name = source.name
        let model = SourceSetupModel(client: setup)
        model.repick(
            source, name: name,
            connection: SavedSourceConnection(
                source: source, name: name, rules: rules, sources: client, setup: setup),
            rules: rules)
        sheet = model
    }

    // MARK: Scans

    func setCheckOnOpen(_ on: Bool) {
        guard pendingCheckOnOpen == nil else { return }
        pendingCheckOnOpen = on
        perform { [self] in
            do {
                try await setup.setCheckOnOpen(source: id, checkOnOpen: on)
                await store.refresh()
            } catch {
                fail()
            }
            // Back to what is saved.
            pendingCheckOnOpen = nil
        }
    }

    func rescan() {
        guard let source else { return }
        if source.state == .offline { return fail("toast.offline") }
        if problem != nil { return fail("toast.fixFirst") }
        perform { [self] in
            do {
                try await client.startScan(FolderRef(sourceId: id))
            } catch {
                fail()
            }
        }
    }

    func stopScan() {
        perform { [self] in
            do {
                try await client.cancelScan(source: id)
            } catch {
                fail()
            }
        }
    }

    // MARK: Removing

    func remove() {
        confirmingRemoval = false
        // Work on a connection that is still open ends with the source.
        sheet?.discard()
        sheet = nil
        perform { [self] in
            do {
                if isScanning { try? await client.cancelScan(source: id) }
                try await setup.remove(source: id)
                removed = true
                await store.refresh()
            } catch {
                fail()
            }
        }
    }
}
