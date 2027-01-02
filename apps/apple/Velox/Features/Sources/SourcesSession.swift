// What the Sources tab, the sidebar and the folder pages share: the source
// list, where the user is, and the actions of the menus.
import SwiftUI
#if os(iOS)
import UIKit
#endif

/// What the player needs when a file in a folder is chosen.
nonisolated struct SourcePlayRequest: Sendable, Hashable {
    var folder: FolderRef
    var file: FolderEntry
    /// Continue where it stopped, or start from the beginning.
    var resume: Bool

    var startMs: UInt64 { resume ? file.resumeMs ?? 0 : 0 }

    var playerContext: PlayerContext {
        PlayerContext(
            title: file.name, startMs: startMs, qualityLabelKey: "detail.original",
            target: .file(sourceId: folder.sourceId, path: file.path, fileId: file.fileId),
            file: PlayFileHint(sourceId: folder.sourceId, path: file.path), fromStart: !resume)
    }
}

/// What a folder page keeps between visits: its content, the selected row and
/// where it is scrolled to.
@MainActor
@Observable
final class FolderPageState {
    let model: FolderModel
    var selection: String?
    @ObservationIgnored var offset: Double = 0

    init(client: any SourcesClient, folder: FolderRef) {
        model = FolderModel(client: client, folder: folder)
    }
}

@MainActor
@Observable
final class SourcesSession {
    let client: any SourcesClient
    let store: SourcesStore
    let names: SourceNameBook
    let preferences: SourcePreferences
    let locale: Locale
    var strings: SourcesStrings { SourcesStrings(locale: locale) }

    /// Phone layout: the pages pushed above the root.
    var path: [SourceRoute] = []
    /// Single-page layout: where back and forward go.
    var history = SourceHistory() {
        didSet { leave(oldValue.step) }
    }
    /// Where each source of the sidebar was left, and the one being gone back to.
    @ObservationIgnored private var places = SourcePlaces()
    @ObservationIgnored private var returning: SourcePlaces.Place?
    /// The folder pages of the steps in `history`.
    @ObservationIgnored private var pages: [Int: FolderPageState] = [:]
    var showAll = false
    var toast: ToastMessage?
    /// Why media servers could not be used, by source.
    private(set) var serverFailures: [UInt64: ServerFailure] = [:]
    var picksFile = false
    var picksFolder = false
    /// The "add source" sheet, while it is open.
    var addingSource: SourceSetupModel?
    /// `nil` when sources cannot be added; "+" then opens a file.
    @ObservationIgnored var setupClient: (any SourceSetupClient)?
    /// The connection form opened from a folder, and what to do once it saved.
    @ObservationIgnored var loginChange: (form: SourceSetupModel, saved: () -> Void)?
    /// The child to select after going up.
    var cameFrom: String?
    #if DEBUG
    /// A file whose information opens as soon as its row appears.
    @ObservationIgnored var showsInfoFor: String?
    #endif
    @ObservationIgnored var onPlay: (SourcePlayRequest) -> Void = { _ in }
    /// Runs before a source is removed, to let go of what is playing from it.
    @ObservationIgnored var willRemoveSource: @MainActor (UInt64) async -> Void = { _ in }
    @ObservationIgnored var onShowMovie: (UInt64) -> Void = { _ in }

    /// A phone pushes one page per folder; iPad and Mac change one page.
    let usesStack: Bool

    init(client: any SourcesClient, preferences: SourcePreferences, locale: Locale) {
        self.client = client
        self.preferences = preferences
        self.locale = locale
        store = SourcesStore(client: client)
        names = SourceNameBook(defaults: preferences.defaults)
        store.onSources = { [names] in names.note($0) }
        #if os(macOS)
        usesStack = false
        #else
        usesStack = UIDevice.current.userInterfaceIdiom == .phone
        #endif
    }

    var capabilities: SourcesCapabilities { client.capabilities }
    var canChooseFolder: Bool { capabilities.chooseFolder && client is any LocalFolderAdding }
    var current: SourceRoute { usesStack ? path.last ?? .home : history.current }
    var order: FolderOrder { preferences.order }

    func details(_ entry: FolderEntry) -> FileDetails? {
        (client as? any FileDetailsProviding)?.details(for: entry)
    }

    // MARK: Navigation

    func isLocal(_ source: UInt64) -> Bool { store.state.source(source)?.kind == .local }

    func open(_ route: SourceRoute) {
        if usesStack {
            path = route.chain(isLocal: isLocal)
        } else {
            history.push(route)
            forgetPages()
        }
    }

    func open(_ folder: FolderRef) { open(.folder(folder)) }

    func parent(of route: SourceRoute) -> SourceRoute {
        let chain = route.chain(isLocal: isLocal)
        return chain.count > 1 ? chain[chain.count - 2] : .home
    }

    func goUp() {
        let route = current
        if case .folder(let ref) = route { cameFrom = ref.path }
        if usesStack {
            if !path.isEmpty { path.removeLast() }
        } else {
            history.push(parent(of: route))
            forgetPages()
        }
    }

    func page(for step: SourceStep, folder: FolderRef) -> FolderPageState {
        let back = returning.flatMap { $0.route == .folder(folder) ? $0 : nil }
        if back != nil { returning = nil }
        if let page = pages[step.id] { return page }
        let page = FolderPageState(client: client, folder: folder)
        page.offset = back?.offset ?? 0
        pages[step.id] = page
        return page
    }

    private func leave(_ step: SourceStep) {
        guard step.route != current, let id = sidebarID(of: step.route) else { return }
        places.leave(step.route, sidebar: id, offset: pages[step.id]?.offset ?? 0)
    }

    /// Opens a source of the sidebar where it was left. Picking the one on
    /// screen changes nothing: the sidebar also reports that when it is only
    /// laid out anew, and the two cannot be told apart.
    func returnToSidebar(_ id: UInt64) {
        guard sidebarID(of: current) != id else { return }
        let root: SourceRoute = id == 0 ? .local : .folder(FolderRef(sourceId: id))
        let place = places.destination(sidebar: id, root: root) {
            store.state.source($0) != nil
        }
        returning = place
        open(place.route)
    }

    private func forgetPages() {
        let kept = Set(history.steps.map(\.id))
        pages = pages.filter { kept.contains($0.key) }
    }

    func title(of route: SourceRoute) -> String {
        switch route {
        case .home: return strings("title")
        case .local: return strings.deviceName
        case .folder(let ref):
            return displayName(of: ref)
        }
    }

    func isServer(_ source: UInt64) -> Bool {
        store.state.source(source)?.kind.isMediaServer ?? names.isServer(source)
    }

    /// Keeps the names of the libraries seen while adding a server or changing
    /// its libraries, for when it cannot be reached.
    func learnLibraries(of setup: SourceSetupModel, _ outcome: SetupOutcome) {
        guard case .saved(let source, _) = outcome, source.kind.isMediaServer else { return }
        names.learn(setup.savedLibraries, source: source.id)
    }

    /// What a folder is called. The path of a server folder is never shown.
    func displayName(of folder: FolderRef) -> String {
        if folder.isRoot { return store.state.source(folder.sourceId).map(strings.sourceName) ?? "" }
        guard isServer(folder.sourceId) else { return folder.name }
        return names.name(of: folder) ?? SourceNameBook.unknown
    }

    /// The folder and those above it, the source left out.
    private func chain(of folder: FolderRef) -> [FolderRef] {
        var chain: [FolderRef] = []
        var next = folder
        while !next.isRoot, let parent = next.parent {
            chain.insert(next, at: 0)
            next = parent
        }
        return chain
    }

    /// Reads the folders above a server folder whose name is not known yet,
    /// as after opening a deep folder from a pin.
    func resolveNames(_ folder: FolderRef) async {
        guard isServer(folder.sourceId) else { return }
        for level in chain(of: folder) where names.name(of: level) == nil {
            guard let parent = level.parent, await read(parent) != nil, names.name(of: level) != nil
            else { return }
        }
    }

    func kind(of source: UInt64) -> SourceKind? { store.state.source(source)?.kind }

    func shownFile(_ file: LibraryFile, title: String) -> (name: String, folder: String) {
        shownFile(source: file.sourceId, locator: file.locator, title: title)
    }

    /// The name and folder to show for a file the library knows by its path.
    func shownFile(source: UInt64, locator: String, title: String) -> (name: String, folder: String) {
        let parts = locator.split(separator: "/").map(String.init)
        guard isServer(source) else {
            return (parts.last ?? locator, parts.dropLast().joined(separator: " / "))
        }
        let folder = FolderRef(sourceId: source, path: parts.dropLast().joined(separator: "/"))
        return (title, chain(of: folder).map { displayName(of: $0) }.joined(separator: " / "))
    }

    /// "Living room NAS / videos / movies".
    func location(of folder: FolderRef) -> String {
        let source = store.state.source(folder.sourceId).map(strings.sourceName) ?? ""
        return ([source] + chain(of: folder).map { displayName(of: $0) }).joined(separator: " / ")
    }

    // MARK: Playing

    /// A tap or return on an entry of a folder.
    func activate(_ entry: FolderEntry, in model: FolderModel) {
        if entry.isFolder {
            cameFrom = nil
            open(FolderRef(sourceId: model.folder.sourceId, path: entry.path))
        } else {
            play(entry, in: model, resume: true)
        }
    }

    func play(_ entry: FolderEntry, in model: FolderModel, resume: Bool) {
        guard !entry.isEmptyFile else { return show("toast.empty") }
        guard entry.isPlayable else { return show(entry.isDisc ? "toast.disc" : "toast.cannotPlay") }
        guard !model.isOffline else { return show("toast.offline") }
        onPlay(SourcePlayRequest(folder: model.folder, file: entry, resume: resume))
    }

    func playAll(_ folder: FolderRef) {
        Task {
            guard let snapshot = await read(folder) else { return show("toast.failed") }
            switch snapshot.refreshProblem {
            case nil, .other: break
            case .offline, .temporarilyUnavailable: return show("toast.offline")
            default: return show("toast.failed")
            }
            // Read by name, whatever order the page shows: the list plays by name.
            guard let first = snapshot.entries.first(where: { $0.isPlayable && !$0.isEmptyFile }) else {
                return show(snapshot.entries.contains(where: \.isEmptyFile) ? "toast.empty" : "toast.cannotPlay")
            }
            onPlay(SourcePlayRequest(folder: folder, file: first, resume: true))
        }
    }

    /// The folder a found file or folder is in.
    static func parent(of file: SearchFile) -> FolderRef {
        FolderRef(sourceId: file.sourceId, path: file.location.split(separator: "/").dropLast().joined(separator: "/"))
    }

    /// Plays a video found by search as a tap in its folder would. Returns
    /// what to say when it cannot.
    func playFound(_ file: SearchFile) async -> String? {
        guard file.available else { return strings("toast.offline") }
        let folder = Self.parent(of: file)
        let listing = client.openFolder(folder, order: order, showAll: false)
        defer { listing.cancel() }
        do {
            while let snapshot = try await listing.next() {
                guard let entry = snapshot.entries.first(where: { $0.path == file.location }) else { continue }
                guard entry.isPlayable else { return strings("toast.cannotPlay") }
                onPlay(SourcePlayRequest(folder: folder, file: entry, resume: true))
                return nil
            }
        } catch {
            return strings("toast.failed")
        }
        return strings("toast.failed")
    }

    /// Opens the folder of a found file with the file selected.
    func show(_ file: SearchFile) {
        open(Self.parent(of: file))
        cameFrom = file.location
    }

    private func read(_ folder: FolderRef) async -> FolderSnapshot? {
        let listing = client.openFolder(folder, order: FolderOrder(), showAll: false)
        defer { listing.cancel() }
        var last: FolderSnapshot?
        do {
            while let next = try await listing.next() { last = next }
        } catch {
            return nil
        }
        if let last, isServer(folder.sourceId) { names.learn(last.entries, source: folder.sourceId) }
        return last
    }

    // MARK: Actions

    func show(_ key: String, _ kind: ToastMessage.Kind = .problem) { toast = ToastMessage(strings(key), kind: kind) }

    private func act(
        _ message: String, kind: ToastMessage.Kind = .success, _ work: @escaping () async throws -> Void,
        undo: (() async throws -> Void)? = nil
    ) {
        Task {
            do {
                try await work()
                toast = ToastMessage(message, kind: kind, undo: undo.map { reverse in
                    {
                        Task {
                            do { try await reverse() } catch { self.show("toast.failed") }
                            await self.store.refresh()
                        }
                    }
                })
                await store.refresh()
            } catch {
                show("toast.failed")
            }
        }
    }

    func isPinned(_ folder: FolderRef) -> Bool { store.pins.contains(folder) }

    func togglePin(_ folder: FolderRef) {
        let pinned = !isPinned(folder)
        let client = client
        act(strings(pinned ? "toast.pinned" : "toast.unpinned"), {
            try await client.setPinned(pinned, folder: folder)
        }, undo: { try await client.setPinned(!pinned, folder: folder) })
    }

    func setInLibrary(_ included: Bool, folder: FolderRef) {
        let client = client
        act(strings(included ? "toast.added" : "toast.removed"), {
            try await client.setInLibrary(included, folder: folder)
        }, undo: { try await client.setInLibrary(!included, folder: folder) })
    }

    func rescan(_ folder: FolderRef) {
        let client = client
        act(strings("toast.scan"), kind: .progress, { try await client.startScan(folder) })
    }

    func setWatched(_ watched: Bool, entry: FolderEntry, in folder: FolderRef) {
        Task {
            do {
                try await client.setWatched(watched, entries: [entry], in: folder)
                await store.refresh()
            } catch {
                show("toast.failed")
            }
        }
    }

    /// Marks every video of a folder; undo puts back only the ones that were
    /// not watched before.
    func markAllWatched(_ folder: FolderRef) {
        let client = client
        Task {
            guard let snapshot = await read(folder) else { return show("toast.failed") }
            let fresh = snapshot.entries.filter { $0.isPlayable && !$0.isSeen }
            act(strings("toast.allWatched", displayName(of: folder)), {
                try await client.setWatched(true, entries: fresh, in: folder)
            }, undo: { try await client.setWatched(false, entries: fresh, in: folder) })
        }
    }

    func retry(_ model: FolderModel) {
        Task {
            var failed = false
            if capabilities.reconnect {
                do { try await client.reconnect(source: model.folder.sourceId) } catch { failed = true }
            }
            model.load(order: order, showAll: showAll)
            await store.reload()
            if failed, model.isOffline { show("toast.stillOffline") }
        }
    }

    func canSwitchAccount(_ source: SourceItem?) -> Bool {
        guard setupClient != nil, let source else { return false }
        return SourceSetupRules.networkKinds.contains(source.kind)
    }

    func checkServer(_ source: UInt64) async {
        // A page opened right at launch can ask before the sources are listed.
        if store.state.source(source) == nil { await store.reload() }
        guard isServer(source), let setupClient else { return }
        serverFailures[source] = await setupClient.serverFailure(source: source)
    }

    /// Opens the sign-in form of a media server, at the new address when the
    /// server has moved.
    func signIn(for model: FolderModel) {
        let id = model.folder.sourceId
        guard let setupClient, let source = store.state.source(id) else { return }
        let form = SourceSetupModel(client: setupClient)
        form.edit(source, focusingUsername: true)
        if case .addressChanged(let address) = serverFailures[id] { form.address = address }
        loginChange = (form, { [weak self] in
            self?.serverFailures[id] = nil
            self?.retry(model)
        })
        addingSource = form
    }

    /// Opens the source's connection form at the user name, and reads the
    /// folder again once the new login is saved.
    func switchAccount(for model: FolderModel) {
        let source = store.state.source(model.folder.sourceId)
        guard canSwitchAccount(source), let source, let setupClient else { return }
        let form = SourceSetupModel(client: setupClient)
        form.edit(source, focusingUsername: true)
        loginChange = (form, { [weak self] in self?.retry(model) })
        addingSource = form
    }

    func addFolder(_ url: URL) {
        guard let adder = client as? any LocalFolderAdding else { return }
        Task {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            do { try await adder.addLocalFolder(url) } catch { show("toast.failed") }
            await store.refresh()
        }
    }
}
