// State behind the file source screens: the source list, one folder's listing,
// where the user is, and what is remembered. No UI imports.
import Foundation
import Observation

// MARK: - Extra things a client may know

/// Details the folder record has no fields for. Optional: rows that are
/// missing are left out of the screens.
nonisolated struct FileDetails: Sendable, Equatable {
    var video: String? = nil
    var audio: String? = nil
    var subtitle: String? = nil
}

nonisolated protocol FileDetailsProviding: Sendable {
    func details(for entry: FolderEntry) -> FileDetails?
}

/// The folder inside the app's own container has this address. It gets its own
/// name and a line saying files can be put there.
nonisolated let appFolderAddress = "app-documents"

// MARK: - One folder

nonisolated enum FolderPhase: Sendable, Equatable {
    case loading
    case loaded
    case failed(SourceError)
}

/// The listing of one folder. A newer request always wins: results of an older
/// one are dropped, and leaving cancels what is running.
@MainActor
@Observable
final class FolderModel {
    let folder: FolderRef
    private(set) var phase: FolderPhase = .loading
    /// What is on screen: the latest snapshot after "find in this folder".
    private(set) var entries: [FolderEntry] = []
    private(set) var snapshot: FolderSnapshot?
    /// Set only when reading takes longer than `skeletonDelay`.
    private(set) var showsSkeleton = false
    private(set) var summaries: [String: FolderSummary] = [:]
    var query = "" {
        didSet { if oldValue != query { refilter() } }
    }

    @ObservationIgnored private let client: any SourcesClient
    @ObservationIgnored private let skeletonDelay: Duration
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var listing: (any FolderListing)?
    @ObservationIgnored private var counting: (any FolderSummaries)?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var countTask: Task<Void, Never>?
    @ObservationIgnored private var skeletonTask: Task<Void, Never>?
    @ObservationIgnored private var request: (order: FolderOrder, showAll: Bool)?

    init(client: any SourcesClient, folder: FolderRef, skeletonDelay: Duration = .milliseconds(300)) {
        self.client = client
        self.folder = folder
        self.skeletonDelay = skeletonDelay
    }

    /// Still receiving snapshots.
    var isReading: Bool {
        switch phase {
        case .loading: true
        case .loaded: snapshot?.complete == false
        case .failed: false
        }
    }

    /// The entries come from the offline cache.
    var isStale: Bool { snapshot?.stale == true }

    /// Loads unless the same request has already been answered in full.
    func loadIfNeeded(order: FolderOrder, showAll: Bool) {
        if let request, request.order == order, request.showAll == showAll,
           task != nil, phase != .loading || listing != nil, snapshot?.complete == true || listing != nil {
            return
        }
        load(order: order, showAll: showAll)
    }

    func load(order: FolderOrder, showAll: Bool) {
        cancel()
        generation += 1
        let current = generation
        request = (order, showAll)
        if snapshot == nil {
            phase = .loading
            showsSkeleton = false
            skeletonTask = Task { [weak self, skeletonDelay] in
                try? await Task.sleep(for: skeletonDelay)
                guard let self, self.generation == current, self.snapshot == nil, self.phase == .loading else { return }
                self.showsSkeleton = true
            }
        }
        let listing = client.openFolder(folder, order: order, showAll: showAll)
        self.listing = listing
        task = Task { [weak self] in
            do {
                while let next = try await listing.next() {
                    guard let self, self.generation == current else { return }
                    self.apply(next)
                }
                guard let self, self.generation == current else { return }
                self.listing = nil
                self.countFolders()
            } catch {
                guard let self, self.generation == current else { return }
                self.listing = nil
                self.fail(error as? SourceError ?? .other)
            }
        }
    }

    /// Stops reading. Safe to call more than once.
    func cancel() {
        generation += 1
        listing?.cancel()
        listing = nil
        counting?.cancel()
        counting = nil
        task?.cancel()
        task = nil
        countTask?.cancel()
        countTask = nil
        skeletonTask?.cancel()
        skeletonTask = nil
    }

    private func apply(_ next: FolderSnapshot) {
        snapshot = next
        phase = .loaded
        showsSkeleton = false
        refilter()
    }

    private func fail(_ error: SourceError) {
        guard error != .cancelled else { return }
        showsSkeleton = false
        snapshot = nil
        entries = []
        phase = .failed(error)
    }

    private func refilter() {
        entries = SourceRules.filtered(snapshot?.entries ?? [], query: query)
    }

    private func countFolders() {
        let paths = (snapshot?.entries ?? []).filter(\.isFolder).map(\.path)
        guard !paths.isEmpty else { return }
        let current = generation
        let counting = client.summarize(source: folder.sourceId, paths: paths)
        self.counting = counting
        countTask = Task { [weak self] in
            while let summary = try? await counting.next() {
                guard let self, self.generation == current else { return }
                self.summaries[summary.path] = summary
            }
            guard let self, self.generation == current else { return }
            self.counting = nil
        }
    }
}

// MARK: - Sources

nonisolated struct SourcesState: Sendable, Equatable {
    var sources: [SourceItem] = []
    var scans: [UInt64: ScanState] = [:]
    /// What scans that finished since the app was opened have added.
    var added: [UInt64: UInt64] = [:]

    mutating func apply(_ status: SourceStatus) {
        guard let index = sources.firstIndex(where: { $0.id == status.sourceId }) else { return }
        sources[index].state = status.state
        if let connected = status.lastConnectedAtEpochSec {
            sources[index].lastConnectedAtEpochSec = connected
        }
    }

    mutating func apply(_ scan: ScanState) {
        scans[scan.sourceId] = scan.phase.isFinal ? nil : scan
        if case .completed(let count, _, _) = scan.phase {
            added[scan.sourceId] = count
        } else {
            added[scan.sourceId] = nil
        }
    }

    var localSources: [SourceItem] { sources.filter { $0.kind == .local } }
    var remoteSources: [SourceItem] { sources.filter { $0.kind != .local } }
    func source(_ id: UInt64) -> SourceItem? { sources.first { $0.id == id } }
}

@MainActor
@Observable
final class SourcesStore {
    private(set) var state = SourcesState()
    private(set) var pins: [FolderRef] = []
    private(set) var loaded = false
    /// Goes up when folders on screen have to be read again.
    private(set) var revision = 0

    @ObservationIgnored let client: any SourcesClient
    @ObservationIgnored private var updates: Task<Void, Never>?

    init(client: any SourcesClient) {
        self.client = client
    }

    func start() {
        guard updates == nil else { return }
        let stream = client.updates()
        updates = Task { [weak self] in
            await self?.reload()
            for await update in stream {
                guard let self else { return }
                switch update {
                case .source(let status): self.state.apply(status)
                case .scan(let scan):
                    self.state.apply(scan)
                    // The time of the last scan and the counts have changed.
                    if scan.phase.isFinal { await self.reload() }
                case .library:
                    await self.reload()
                    self.revision += 1
                }
            }
        }
    }

    func reload() async {
        if let sources = try? await client.sources() { state.sources = sources }
        if let pins = try? await client.pinnedFolders() { self.pins = pins }
        loaded = true
    }

    func refresh() async {
        await reload()
        revision += 1
    }
}

// MARK: - Where the user is

nonisolated enum SourceRoute: Sendable, Hashable {
    case home
    /// The page that lists the local folders.
    case local
    case folder(FolderRef)

    /// The pages from the root down to this one, without the root.
    func chain(isLocal: (UInt64) -> Bool) -> [SourceRoute] {
        switch self {
        case .home: return []
        case .local: return [.local]
        case .folder(let ref):
            var folders = [ref]
            while let parent = folders.first?.parent { folders.insert(parent, at: 0) }
            return (isLocal(ref.sourceId) ? [.local] : []) + folders.map { SourceRoute.folder($0) }
        }
    }

    var sourceId: UInt64? {
        if case .folder(let ref) = self { return ref.sourceId }
        return nil
    }
}

/// Back and forward for the single-page layout, and the page stack for the
/// phone layout.
nonisolated struct SourceHistory: Sendable, Equatable {
    private(set) var entries: [SourceRoute] = [.home]
    private(set) var index = 0

    var current: SourceRoute { entries[index] }
    var canGoBack: Bool { index > 0 }
    var canGoForward: Bool { index < entries.count - 1 }

    mutating func push(_ route: SourceRoute) {
        guard route != current else { return }
        entries = Array(entries.prefix(index + 1)) + [route]
        index += 1
    }

    mutating func back() { if canGoBack { index -= 1 } }
    mutating func forward() { if canGoForward { index += 1 } }
}

// MARK: - Remembered choices

nonisolated enum FolderViewMode: String, Sendable {
    case list, grid
}

/// List or grid is remembered per source; the sort order for everything.
@MainActor
@Observable
final class SourcePreferences {
    @ObservationIgnored private let defaults: UserDefaults
    private(set) var order: FolderOrder
    private var modes: [String: String]

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let field = defaults.string(forKey: "sources.sortField").flatMap(FolderSortField.init) ?? .name
        order = FolderOrder(field: field, descending: defaults.bool(forKey: "sources.sortDescending"))
        modes = defaults.dictionary(forKey: "sources.viewModes") as? [String: String] ?? [:]
    }

    func mode(for source: UInt64) -> FolderViewMode {
        modes[String(source)].flatMap(FolderViewMode.init) ?? .list
    }

    func setMode(_ mode: FolderViewMode, for source: UInt64) {
        modes[String(source)] = mode.rawValue
        defaults.set(modes, forKey: "sources.viewModes")
    }

    /// Picking the current field again turns the direction around. A new field
    /// starts A to Z for names and largest or newest first for the rest.
    func sort(by field: FolderSortField) {
        let descending = order.field == field ? !order.descending : field != .name
        order = FolderOrder(field: field, descending: descending)
        defaults.set(field.rawValue, forKey: "sources.sortField")
        defaults.set(descending, forKey: "sources.sortDescending")
    }
}
