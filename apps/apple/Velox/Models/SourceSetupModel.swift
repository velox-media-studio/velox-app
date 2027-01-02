// The flow of adding a source: choose, fill in, connect, pick folders, save.
// The screens only show this state. No UI framework here.
import Foundation
import Observation

nonisolated struct SetupFolderCounts: Sendable, Hashable {
    var folders: UInt64 = 0
    var videos: UInt64 = 0
    var photos: UInt64 = 0
    var over2000: Bool = false
}

/// A folder offered for the library: suggested, or picked by the user.
nonisolated struct SetupFolder: Sendable, Hashable, Identifiable {
    var path: String
    var name: String
    var locked: Bool = false
    /// A library of a media server: `name` is shown, the path is an id.
    var isLibrary: Bool = false
    /// `nil` until known.
    var counts: SetupFolderCounts? = nil

    var id: String { path }

    /// "videos / movies". The root of a source comes without a name.
    @MainActor func title(_ strings: SourceSetupStrings) -> String {
        if isLibrary { return name }
        guard path.isEmpty else { return path.split(separator: "/").joined(separator: " / ") }
        return name.isEmpty ? strings("folders.everything") : name
    }
}

nonisolated struct CertificatePrompt: Sendable, Hashable {
    var address: String
    var certificate: Certificate
    /// The server showed a different certificate from the one trusted before.
    var changed = false
}

/// How the flow ended.
nonisolated enum SetupOutcome: Sendable, Hashable {
    case saved(SourceItem, scanning: Bool)
    case showExisting(UInt64)
    case dismissed
}

nonisolated enum SuggestionState: Sendable, Hashable {
    case loading
    /// `complete` is false when not every folder was looked at.
    case loaded(complete: Bool)
    case failed
}

/// The folder picker inside the flow.
nonisolated struct FolderBrowser: Sendable, Hashable {
    enum Problem: Sendable, Hashable { case denied, failed }

    var path: String
    var folders: [FolderEntry] = []
    var loading: Bool = true
    var problem: Problem? = nil
}

@MainActor
@Observable
final class SourceSetupModel {
    enum Page: Sendable, Hashable { case choose, form, folders, browse }

    private(set) var page: Page = .choose

    // MARK: Choose

    private(set) var nearby: [NearbyServer] = []
    /// The system does not let the app look for servers.
    private(set) var nearbyDenied = false
    private(set) var searching = false

    // MARK: Form

    var kind: SourceKind = .smb { didSet { if kind != oldValue { edited() } } }
    var address = "" { didSet { if address != oldValue { edited() } } }
    var username = "" { didSet { if username != oldValue { edited() } } }
    var password = "" { didSet { if password != oldValue { edited() } } }
    var checkOnOpen = true
    /// The form was filled from a server on the network; only the login is left.
    private(set) var focusesUsername = false
    private(set) var isConnecting = false
    private(set) var problem: SetupProblem?
    private(set) var certificatePrompt: CertificatePrompt?

    // MARK: Folders

    private(set) var info: DraftInfo?
    private(set) var folders: [SetupFolder] = []
    private(set) var picks = FolderPicks()
    private(set) var folderKinds: [String: FolderKind] = [:]
    private(set) var suggestions = SuggestionState.loading
    private(set) var browser: FolderBrowser?
    private(set) var isSaving = false

    // MARK: Leaving

    var confirmingClose = false
    private(set) var outcome: SetupOutcome?
    /// The libraries of a media server that were listed when it was saved.
    @ObservationIgnored private(set) var savedLibraries: [FolderEntry] = []

    // MARK: Changing a saved source

    /// Set while the form changes the address or login of this source.
    private(set) var editing: SourceItem?
    /// The folder page changes the folders of a saved source.
    private(set) var repicking = false
    var confirmingRemoval = false
    @ObservationIgnored private var removalAccepted = false
    @ObservationIgnored private var oldRules: [LibraryFolderRule] = []
    @ObservationIgnored private var oldPicks: [String: FolderKind] = [:]
    @ObservationIgnored private var update: (any SetupOperation<Void>)?

    // MARK: Work in progress

    @ObservationIgnored let client: any SourceSetupClient
    @ObservationIgnored private let searchTimeout: Duration
    @ObservationIgnored private var prefilledAddress = ""
    @ObservationIgnored private var trustedCertificate: String?
    /// Answers that arrive for an older connection are dropped.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var browseGeneration = 0
    @ObservationIgnored private var attempt: (any ConnectAttempt)?
    @ObservationIgnored private var connection: (any DraftConnection)?
    @ObservationIgnored private var suggestOperation: (any SetupOperation<FolderSuggestions>)?
    @ObservationIgnored private var summaries: [any FolderSummaries] = []
    @ObservationIgnored private var listing: (any FolderListing)?
    /// Folders added with the picker rather than suggested.
    @ObservationIgnored private var addedPaths: Set<String> = []
    /// Once the user has picked, suggestions no longer preselect.
    @ObservationIgnored private var touchedPicks = false

    // Kept so tests can wait for the work to end.
    @ObservationIgnored private(set) var connectTask: Task<Void, Never>?
    @ObservationIgnored private(set) var suggestTask: Task<Void, Never>?
    @ObservationIgnored private(set) var summaryTasks: [Task<Void, Never>] = []
    @ObservationIgnored private(set) var browseTask: Task<Void, Never>?
    @ObservationIgnored private(set) var saveTask: Task<Void, Never>?
    /// The server that was tapped before its address was known.
    private(set) var awaitedNearby: NearbyServer?
    /// The listed server the form was filled from.
    @ObservationIgnored private var pickedNearby: NearbyServer?
    @ObservationIgnored private var nearbyTask: Task<Void, Never>?
    @ObservationIgnored private var searchTimer: Task<Void, Never>?

    init(client: any SourceSetupClient, searchTimeout: Duration = .seconds(8)) {
        self.client = client
        self.searchTimeout = searchTimeout
    }

    // MARK: - Choose

    /// Starts looking for servers on the network.
    func start() {
        guard nearbyTask == nil, outcome == nil, editing == nil, !repicking else { return }
        searching = true
        let stream = client.nearbyServers()
        nearbyTask = Task { [weak self] in
            for await found in stream {
                guard let self, !Task.isCancelled else { return }
                self.nearbyDenied = found.denied
                self.nearby = found.servers.filter { SourceSetupRules.networkKinds.contains($0.kind) }
                if found.denied || !self.nearby.isEmpty { self.searching = false }
                self.openAwaited()
            }
            self?.searching = false
        }
        let timeout = searchTimeout
        searchTimer = Task { [weak self] in
            try? await Task.sleep(for: timeout)
            if !Task.isCancelled { self?.searching = false }
        }
    }

    /// After a visit to the system's settings, where the permission may have
    /// been given.
    func searchAgain() {
        guard nearbyDenied || problem == .noLocalNetwork else { return }
        if problem == .noLocalNetwork { problem = nil }
        guard nearbyTask != nil else { return }
        nearbyTask?.cancel()
        searchTimer?.cancel()
        nearbyTask = nil
        nearbyDenied = false
        start()
    }

    func chooseNetworkShare() {
        awaitedNearby = nil
        pickedNearby = nil
        focusesUsername = false
        page = .form
    }

    func chooseMediaServer() {
        awaitedNearby = nil
        pickedNearby = nil
        focusesUsername = false
        kind = .jellyfin
        page = .form
    }

    /// The libraries of a media server are picked, not folders.
    var picksLibraries: Bool { (info?.kind ?? editing?.kind ?? kind).isMediaServer }

    /// Nothing the server has can be played.
    var hasNoUsableLibrary: Bool {
        guard picksLibraries, case .loaded = suggestions else { return false }
        return folders.allSatisfy(\.locked)
    }

    /// There is nothing to add when a server has no library that can be played.
    var showsAddButton: Bool { !hasNoUsableLibrary }

    /// Signs in at the address the server says it moved to.
    func useNewAddress() {
        guard case .addressChanged(let moved) = problem else { return }
        address = moved
        connect()
    }

    /// The form for a found server. One without an address yet is looked up
    /// right away, and its form opens when the answer comes.
    func choose(_ server: NearbyServer) {
        guard !server.address.isEmpty else {
            awaitedNearby = server
            client.resolveNearbyNow(server.id)
            return
        }
        awaitedNearby = nil
        pickedNearby = server
        kind = server.kind
        address = server.address
        prefilledAddress = server.address
        username = ""
        password = ""
        problem = nil
        focusesUsername = true
        page = .form
    }

    /// Something else was started from the first page.
    func stopAwaitingNearby() {
        awaitedNearby = nil
    }

    private func openAwaited() {
        guard page == .choose, let awaited = awaitedNearby,
              let server = nearby.first(where: {
                  !$0.address.isEmpty && $0.kind == awaited.kind && $0.name == awaited.name
              })
        else { return }
        choose(server)
    }

    // MARK: - Form

    /// Opens the form filled in with a saved source. An empty password field
    /// keeps the stored password.
    func edit(_ source: SourceItem, focusingUsername: Bool = false) {
        focusesUsername = focusingUsername
        kind = source.kind
        address = source.displayAddress
        prefilledAddress = address
        username = source.username ?? ""
        password = ""
        editing = source
        page = .form
    }

    /// Opens the folder page with the saved source's folders already picked.
    func repick(
        _ source: SourceItem, name: String, connection: any DraftConnection, rules: [LibraryFolderRule]
    ) {
        repicking = true
        oldRules = rules
        touchedPicks = true
        self.connection = connection
        info = connection.info
        for rule in LibraryRules.included(rules) {
            picks.set(rule.path, picked: true)
            folderKinds[rule.path] = rule.kind
            oldPicks[rule.path] = rule.kind
            // A library has no name until the server has listed it.
            if source.kind.isMediaServer { continue }
            let parts = rule.path.split(separator: "/")
            folders.append(SetupFolder(path: rule.path, name: parts.last.map(String.init) ?? name))
        }
        page = .folders
        loadSuggestions()
    }

    var repickChanged: Bool {
        picks.paths != Set(oldPicks.keys) || picks.paths.contains { folderKind($0) != oldPicks[$0] }
    }

    private func connectUpdate(_ source: SourceItem) {
        let login = SourceSetupRules.login(kind: kind, username: username)
        let newAddress = SourceSetupRules.trimmed(address)
        let changedName = SourceSetupRules.trimmed(username) != (source.username ?? "")
        let change = ConnectionUpdate(
            address: newAddress == source.displayAddress ? nil : newAddress,
            username: changedName ? login.username ?? "" : nil,
            password: password.isEmpty ? nil : password,
            domain: changedName ? login.domain : nil,
            trustedCertificate: trustedCertificate
        )
        let draft = SourceDraft(kind: kind, address: newAddress)
        problem = nil
        certificatePrompt = nil
        isConnecting = true
        generation += 1
        let current = generation
        let operation = client.updateConnection(source: source.id, update: change)
        update = operation
        connectTask = Task { [weak self] in
            do {
                try await operation.result()
                guard let self, current == self.generation else { return }
                self.isConnecting = false
                self.finish(.saved(source, scanning: false))
            } catch {
                let failure = await self?.client.editFailure(source: source.id)
                await self?.failedToConnect(error, draft: draft, generation: current, failure: failure)
            }
        }
    }

    var canConnect: Bool {
        !isConnecting && !SourceSetupRules.trimmed(address).isEmpty
            && (!kind.isMediaServer || !SourceSetupRules.trimmed(username).isEmpty)
    }

    var warnsUnencrypted: Bool { SourceSetupRules.isUnencrypted(kind: kind, address: address) }

    private func edited() {
        problem = nil
        trustedCertificate = nil
    }

    func connect() {
        guard page == .form, canConnect, outcome == nil else { return }
        if let editing { return connectUpdate(editing) }
        let draft = SourceSetupRules.draft(
            kind: kind, address: address, username: username, password: password,
            trustedCertificate: trustedCertificate
        )
        problem = nil
        certificatePrompt = nil
        isConnecting = true
        generation += 1
        let current = generation
        let attempt = client.startConnect(draft)
        self.attempt = attempt
        connectTask = Task { [weak self] in
            do {
                let connection = try await attempt.result()
                self?.connected(connection, generation: current)
            } catch {
                let failure = await attempt.serverFailure()
                await self?.failedToConnect(error, draft: draft, generation: current, failure: failure)
            }
        }
    }

    func cancelConnect() {
        guard isConnecting else { return }
        generation += 1
        attempt?.cancel()
        attempt = nil
        update?.cancel()
        update = nil
        isConnecting = false
    }

    func trustCertificate() {
        guard let prompt = certificatePrompt else { return }
        certificatePrompt = nil
        trustedCertificate = prompt.certificate.sha256
        connect()
    }

    func dismissCertificate() { certificatePrompt = nil }

    private func connected(_ connection: any DraftConnection, generation: Int) {
        guard generation == self.generation else { return }
        attempt = nil
        isConnecting = false
        if let existing = connection.info.existingSourceId {
            problem = .alreadyAdded(sourceId: existing)
            return
        }
        self.connection = connection
        info = connection.info
        page = .folders
        loadSuggestions()
    }

    private func failedToConnect(
        _ error: any Error, draft: SourceDraft, generation: Int, failure: ServerFailure?
    ) async {
        guard generation == self.generation else { return }
        var found = SetupProblem.connecting(error, draft: draft, failure: failure)
        // "Cannot connect" would not say what to do when the system is in the way.
        if found == .connectFailed || found == .unreachable(address: draft.address),
           NearbyRules.isLocalAddress(draft.address), await client.localNetworkDenied() {
            found = .noLocalNetwork
        }
        guard generation == self.generation else { return }
        attempt = nil
        isConnecting = false
        if case .certificateUntrusted(let certificate) = error as? SourceError {
            certificatePrompt = CertificatePrompt(address: draft.address, certificate: certificate)
        } else if case .certificateChanged(_, let presented) = error as? SourceError {
            certificatePrompt = CertificatePrompt(address: draft.address, certificate: presented, changed: true)
        } else {
            problem = found
        }
    }

    // MARK: - Folders

    var pickedCount: Int { picks.paths.count }

    /// What the source is called: the server's suggestion, else its host.
    var sourceName: String {
        // Still the server that was picked from the list: it goes by its name.
        if let picked = pickedNearby, picked.kind == kind,
           picked.address == SourceSetupRules.trimmed(address) {
            return picked.name
        }
        if let name = info?.suggestedName, !name.isEmpty { return name }
        return SourceSetupRules.host(of: info?.canonicalAddress ?? address)
    }

    func isPicked(_ path: String) -> Bool { !isLocked(path) && picks.includes(path) }
    /// Scanned because a folder above it is picked.
    func isCovered(_ path: String) -> Bool { picks.covering(path) != nil }
    func isLocked(_ path: String) -> Bool { folders.contains { $0.path == path && $0.locked } }
    func folderKind(_ path: String) -> FolderKind { folderKinds[path] ?? .auto }

    func setFolderKind(_ kind: FolderKind, path: String) { folderKinds[path] = kind }

    func toggle(_ path: String) {
        guard !isSaving, !isLocked(path) else { return }
        touchedPicks = true
        picks.set(path, picked: !picks.includes(path))
    }

    func loadSuggestions() {
        guard let connection else { return }
        suggestions = .loading
        let current = generation
        let operation = connection.suggestFolders()
        suggestOperation = operation
        suggestTask = Task { [weak self] in
            do {
                let result = try await operation.result()
                self?.apply(result, generation: current)
            } catch {
                guard let self, current == self.generation else { return }
                self.suggestions = .failed
            }
        }
    }

    private func apply(_ result: FolderSuggestions, generation: Int) {
        guard generation == self.generation else { return }
        var list = result.items.map { item in
            SetupFolder(
                path: item.path, name: item.name, locked: item.locked, isLibrary: picksLibraries,
                counts: item.countsKnown
                    ? SetupFolderCounts(
                        folders: item.subfolderCount, videos: item.videoCount, photos: item.photoCount)
                    : nil
            )
        }
        // Keep what was picked while the suggestions were on their way.
        list += folders.filter { added in !list.contains { $0.path == added.path } }
        folders = list
        addedPaths.subtract(result.items.map(\.path))
        for item in result.items {
            if folderKinds[item.path] == nil { folderKinds[item.path] = item.kind ?? .auto }
            if item.locked {
                picks.set(item.path, picked: false)
            } else if item.selected, !touchedPicks {
                picks.set(item.path, picked: true)
            }
        }
        suggestions = .loaded(complete: result.complete)
        // Counting a library would walk the whole server.
        if !picksLibraries { count(result.items.filter { !$0.countsKnown && !$0.locked }.map(\.path)) }
    }

    /// Fills in the counts the suggestions did not carry.
    private func count(_ paths: [String]) {
        guard let connection, !paths.isEmpty else { return }
        let current = generation
        let cursor = connection.summarize(paths)
        summaries.append(cursor)
        summaryTasks.append(Task { [weak self] in
            while let summary = try? await cursor.next() {
                guard let self, current == self.generation else { return }
                self.apply(summary)
            }
        })
    }

    private func apply(_ summary: FolderSummary) {
        guard let index = folders.firstIndex(where: { $0.path == summary.path }) else { return }
        if summary.locked {
            picks.set(summary.path, picked: false)
            folders[index].locked = true
        } else if !summary.unreadable {
            folders[index].counts = SetupFolderCounts(
                folders: summary.folderCount, videos: summary.videoCount, photos: summary.photoCount,
                over2000: summary.over2000
            )
        }
    }

    // MARK: - Folder picker

    func openBrowser() {
        guard page == .folders, !isSaving else { return }
        page = .browse
        browse("")
    }

    func browse(_ path: String) {
        guard let connection, page == .browse else { return }
        listing?.cancel()
        browseGeneration += 1
        let current = browseGeneration
        browser = FolderBrowser(path: path)
        let listing = connection.openFolder(path, order: FolderOrder(), showAll: false)
        self.listing = listing
        browseTask = Task { [weak self] in
            do {
                while let snapshot = try await listing.next() {
                    guard let self, current == self.browseGeneration else { return }
                    self.browser?.folders = snapshot.entries.filter { $0.isFolder && !$0.hidden }
                }
                guard let self, current == self.browseGeneration else { return }
                self.browser?.loading = false
            } catch {
                guard let self, current == self.browseGeneration else { return }
                self.browser?.loading = false
                if case .permissionDenied = error as? SourceError {
                    self.browser?.problem = .denied
                } else {
                    self.browser?.problem = .failed
                }
            }
        }
    }

    /// Checks or unchecks a folder in the picker.
    func toggleBrowsed(path: String, name: String) {
        guard !isLocked(path), picks.covering(path) == nil else { return }
        touchedPicks = true
        let picked = !picks.contains(path)
        picks.set(path, picked: picked)
        if picked, !folders.contains(where: { $0.path == path }) {
            folders.append(SetupFolder(path: path, name: name))
            addedPaths.insert(path)
            count([path])
        } else if !picked, addedPaths.remove(path) != nil {
            folders.removeAll { $0.path == path }
        }
    }

    func closeBrowser() {
        guard page == .browse else { return }
        stopBrowsing()
        page = .folders
    }

    private func stopBrowsing() {
        browseGeneration += 1
        listing?.cancel()
        listing = nil
        browser = nil
    }

    // MARK: - Save

    /// Saves with the picked folders, or with none to only browse the source.
    func save(includingFolders: Bool) {
        guard page == .folders, !isSaving, outcome == nil, let connection else { return }
        let selections = includingFolders
            ? folders.filter { picks.contains($0.path) }.map {
                FolderSelection(path: $0.path, kind: folderKind($0.path))
            }
            : []
        if includingFolders, selections.isEmpty, !repicking { return }
        if repicking {
            guard repickChanged else { return finish(.dismissed) }
            if !removalAccepted, !LibraryRules.removed(old: oldRules, picked: picks.paths).isEmpty {
                confirmingRemoval = true
                return
            }
            removalAccepted = false
        }
        isSaving = true
        problem = nil
        let name = sourceName
        let checkOnOpen = checkOnOpen
        saveTask = Task { [weak self] in
            do {
                let source = try await connection.save(
                    name: name, checkOnOpen: checkOnOpen, selections: selections)
                self?.finish(.saved(source, scanning: !selections.isEmpty))
            } catch {
                self?.isSaving = false
                self?.problem = SetupProblem.saving(error)
            }
        }
    }

    /// Saves after the user agreed that titles leave the library.
    func saveRemovingFolders() {
        confirmingRemoval = false
        removalAccepted = true
        save(includingFolders: true)
    }

    // MARK: - Leaving

    /// Something would be lost by closing.
    var hasContent: Bool {
        if repicking { return repickChanged }
        if let editing {
            return address != editing.displayAddress || username != (editing.username ?? "") || !password.isEmpty
        }
        let typedAddress = !address.isEmpty && address != prefilledAddress
        return info != nil || typedAddress || !username.isEmpty || !password.isEmpty
    }

    /// The first page of a change to a saved source has nothing to go back to.
    var canGoBack: Bool {
        !(editing != nil || (repicking && page == .folders))
    }

    func back() {
        guard !isSaving, canGoBack else { return }
        switch page {
        case .choose: break
        case .form:
            cancelConnect()
            problem = nil
            certificatePrompt = nil
            page = .choose
        case .folders:
            dropConnection()
            problem = nil
            focusesUsername = false
            page = .form
        case .browse:
            guard let path = browser?.path, !path.isEmpty else { return closeBrowser() }
            browse(FolderRef(sourceId: 0, path: path).parent?.path ?? "")
        }
    }

    /// The close button: asks first when something would be lost. A save that
    /// has started cannot be stopped, so it cannot be closed either.
    func requestClose() {
        guard !isSaving else { return }
        if hasContent {
            confirmingClose = true
        } else {
            finish(.dismissed)
        }
    }

    func confirmClose() {
        confirmingClose = false
        finish(.dismissed)
    }

    func showExisting() {
        guard case .alreadyAdded(let id) = problem else { return }
        finish(.showExisting(id))
    }

    /// Stops all work. Safe to call more than once.
    func discard() {
        awaitedNearby = nil
        cancelConnect()
        dropConnection()
        nearbyTask?.cancel()
        searchTimer?.cancel()
        searching = false
    }

    private func finish(_ outcome: SetupOutcome) {
        guard self.outcome == nil else { return }
        // Before the connection and its listing are let go.
        savedLibraries = folders.filter(\.isLibrary).map {
            FolderEntry(name: $0.name, path: $0.path, isFolder: true)
        }
        discard()
        self.outcome = outcome
    }

    /// Stops the folder work and lets the unsaved connection go.
    private func dropConnection() {
        generation += 1
        stopBrowsing()
        suggestOperation?.cancel()
        suggestOperation = nil
        summaries.forEach { $0.cancel() }
        summaries = []
        connection = nil
        info = nil
        folders = []
        picks = FolderPicks()
        folderKinds = [:]
        addedPaths = []
        touchedPicks = false
        suggestions = .loading
    }
}
