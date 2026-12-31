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

struct SourceToast: Identifiable {
    let id = UUID()
    var message: String
    var undo: (() -> Void)? = nil
}

@MainActor
@Observable
final class SourcesSession {
    let client: any SourcesClient
    let store: SourcesStore
    let preferences: SourcePreferences
    let locale: Locale
    var strings: SourcesStrings { SourcesStrings(locale: locale) }

    /// Phone layout: the pages pushed above the root.
    var path: [SourceRoute] = []
    /// Single-page layout: where back and forward go.
    var history = SourceHistory()
    /// The folder pages of the steps in `history`.
    @ObservationIgnored private var pages: [Int: FolderPageState] = [:]
    var showAll = false
    var toast: SourceToast?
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
        if let page = pages[step.id] { return page }
        let page = FolderPageState(client: client, folder: folder)
        pages[step.id] = page
        return page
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
            if !ref.isRoot { return ref.name }
            return store.state.source(ref.sourceId).map(strings.sourceName) ?? ""
        }
    }

    /// "Living room NAS / videos / movies".
    func location(of folder: FolderRef) -> String {
        let source = store.state.source(folder.sourceId).map(strings.sourceName) ?? ""
        return ([source] + folder.components).joined(separator: " / ")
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
        guard entry.isPlayable else { return show("toast.cannotPlay") }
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
            guard let first = snapshot.entries.first(where: \.isPlayable) else {
                return show("toast.cannotPlay")
            }
            onPlay(SourcePlayRequest(folder: folder, file: first, resume: true))
        }
    }

    /// The folder a found file or folder is in.
    static func parent(of file: SearchFile) -> FolderRef {
        FolderRef(sourceId: file.sourceId, path: file.path.split(separator: "/").dropLast().joined(separator: "/"))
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
                guard let entry = snapshot.entries.first(where: { $0.path == file.path }) else { continue }
                guard entry.isPlayable else { return strings("toast.cannotPlay") }
                let others = snapshot.entries.filter { $0.isPlayable && $0.path != entry.path }
                onPlay(SourcePlayRequest(folder: folder, file: entry, others: others, resume: true))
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
        cameFrom = file.path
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
        return last
    }

    // MARK: Actions

    func show(_ key: String) { toast = SourceToast(message: strings(key)) }

    private func act(_ message: String, _ work: @escaping () async throws -> Void, undo: (() async throws -> Void)? = nil) {
        Task {
            do {
                try await work()
                toast = SourceToast(message: message, undo: undo.map { reverse in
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
        act(strings("toast.scan"), { try await client.startScan(folder) })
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
            act(strings("toast.allWatched", folder.name), {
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
