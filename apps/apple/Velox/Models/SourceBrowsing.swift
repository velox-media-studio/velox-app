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

// MARK: - Time

/// The waits of these screens go through this, so tests can move time by hand.
nonisolated protocol SourceClock: Sendable {
    /// Time since an arbitrary start.
    func now() -> Duration
    func sleep(for duration: Duration) async throws
}

nonisolated struct SystemSourceClock: SourceClock {
    private static let start = ContinuousClock().now

    func now() -> Duration { Self.start.duration(to: ContinuousClock().now) }
    func sleep(for duration: Duration) async throws { try await Task.sleep(for: duration) }
}

// MARK: - One folder

nonisolated enum FolderPhase: Sendable, Equatable {
    case loading
    case loaded
    case failed(SourceError)
}

/// The listing of one folder. A newer request always wins: results of an older
/// one are dropped. A page that leaves the screen stops reading and counting,
/// and takes both up again when it is back.
@MainActor
@Observable
final class FolderModel {
    /// The least time between two reads caused by library changes.
    static let refreshGap: Duration = .seconds(2)

    let folder: FolderRef
    private(set) var phase: FolderPhase = .loading
    /// What the fast-scroll rail writes for `entries` when sorted by name.
    private(set) var railScale: RailScale = .plain
    /// The latest snapshot that counts as content.
    private(set) var snapshot: FolderSnapshot?
    /// Set only when there is no content after `skeletonDelay`.
    private(set) var showsSkeleton = false
    /// From asking for the folder until `next()` ends.
    private(set) var isReading = false
    private(set) var summaries: [String: FolderSummary] = [:]
    /// A read that threw while there was content to keep.
    private var lateProblem: RefreshProblem?

    @ObservationIgnored private let client: any SourcesClient
    @ObservationIgnored private let clock: any SourceClock
    @ObservationIgnored private let skeletonDelay: Duration
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var listing: (any FolderListing)?
    @ObservationIgnored private var counting: (any FolderSummaries)?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var countTask: Task<Void, Never>?
    @ObservationIgnored private var skeletonTask: Task<Void, Never>?
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var request: (order: FolderOrder, showAll: Bool)?
    /// The views showing this folder. Empty while it is off screen.
    @ObservationIgnored private var viewers: Set<UUID> = []
    /// Leaving stopped a read that has to be started again.
    @ObservationIgnored private var interrupted = false
    /// Folders still to be counted.
    @ObservationIgnored private var uncounted: [String] = []
    /// The newest library revision heard of, and the one last read.
    @ObservationIgnored private var latestRevision = 0
    @ObservationIgnored private var readRevision = 0
    @ObservationIgnored private var lastReadEnd: Duration?

    init(
        client: any SourcesClient, folder: FolderRef, clock: any SourceClock = SystemSourceClock(),
        skeletonDelay: Duration = .milliseconds(300)
    ) {
        self.client = client
        self.folder = folder
        self.clock = clock
        self.skeletonDelay = skeletonDelay
    }

    /// What is on screen.
    var entries: [FolderEntry] { snapshot?.entries ?? [] }

    /// Why what is shown may be old. `nil` while it is only still being read.
    var problem: RefreshProblem? { lateProblem ?? snapshot?.refreshProblem }

    /// The source cannot be reached, so its files cannot be played.
    var isOffline: Bool { problem == .offline || problem == .temporarilyUnavailable }

    // MARK: On and off screen

    /// - Parameter refresh: read again even if nothing is known to have changed.
    func appear(
        order: FolderOrder, showAll: Bool, revision: Int, refresh: Bool = false, viewer: UUID = UUID.noViewer
    ) {
        viewers.insert(viewer)
        latestRevision = max(latestRevision, revision)
        guard let request, request.order == order, request.showAll == showAll, !interrupted else {
            return load(order: order, showAll: showAll)
        }
        guard !isReading else { return }
        if refresh { return load(order: order, showAll: showAll) }
        scheduleRefresh()
        startCounting()
    }

    func disappear(viewer: UUID = UUID.noViewer) {
        viewers.remove(viewer)
        if viewers.isEmpty { cancel() }
    }

    /// The order or "show all files" changed. A page off screen reads when it
    /// is back.
    func settingsChanged(order: FolderOrder, showAll: Bool) {
        if !viewers.isEmpty { load(order: order, showAll: showAll) }
    }

    /// The library changed. Only a page on screen reads again, never while it is
    /// still reading, and the last change is always read.
    func libraryChanged(_ revision: Int) {
        latestRevision = max(latestRevision, revision)
        scheduleRefresh()
    }

    private func scheduleRefresh() {
        guard !viewers.isEmpty, latestRevision != readRevision, !isReading, refreshTask == nil,
              request != nil
        else { return }
        let wait = lastReadEnd.map { $0 + Self.refreshGap - clock.now() } ?? .zero
        refreshTask = Task { [weak self, clock] in
            if wait > .zero { try? await clock.sleep(for: wait) }
            guard !Task.isCancelled, let self, let request = self.request else { return }
            self.refreshTask = nil
            self.load(order: request.order, showAll: request.showAll)
        }
    }

    // MARK: Reading

    func load(order: FolderOrder, showAll: Bool) {
        stop()
        let current = generation
        request = (order, showAll)
        interrupted = false
        readRevision = latestRevision
        isReading = true
        if snapshot == nil {
            phase = .loading
            showsSkeleton = false
            skeletonTask = Task { [weak self, clock, skeletonDelay] in
                try? await clock.sleep(for: skeletonDelay)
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
                self.finished(nil)
            } catch {
                guard let self, self.generation == current else { return }
                self.finished(error as? SourceError ?? .other)
            }
        }
    }

    /// Stops reading and counting. Safe to call more than once.
    func cancel() {
        if isReading { interrupted = true }
        stop()
    }

    private func stop() {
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
        refreshTask?.cancel()
        refreshTask = nil
        isReading = false
    }

    private func apply(_ next: FolderSnapshot) {
        // An empty list that is not finished says nothing about the folder.
        guard next.complete || !next.entries.isEmpty else { return }
        snapshot = next
        lateProblem = nil
        phase = .loaded
        showsSkeleton = false
        skeletonTask?.cancel()
        railScale = RailScale.ofNames(next.entries)
    }

    private func finished(_ error: SourceError?) {
        listing = nil
        isReading = false
        lastReadEnd = clock.now()
        skeletonTask?.cancel()
        showsSkeleton = false
        if let error {
            fail(error)
        } else if snapshot == nil {
            fail(.other)
        } else {
            countFolders()
        }
        scheduleRefresh()
    }

    private func fail(_ error: SourceError) {
        let kept: RefreshProblem? = switch error {
        case .wrongPassword, .permissionDenied, .notFound, .sourceRemoved,
             .certificateUntrusted, .certificateChanged: nil
        case .offline: .offline
        case .temporarilyUnavailable: .temporarilyUnavailable
        default: .other
        }
        if error == .cancelled { return }
        if snapshot != nil, let kept {
            lateProblem = kept
            return
        }
        snapshot = nil
        lateProblem = nil
        uncounted = []
        railScale = .plain
        phase = .failed(error)
    }

    // MARK: Counts

    private func countFolders() {
        let paths = (snapshot?.entries ?? []).filter(\.isFolder).map(\.path)
        // Folders never counted go first, so that repeated reads reach them all.
        uncounted = paths.filter { summaries[$0] == nil } + paths.filter { summaries[$0] != nil }
        startCounting()
    }

    private func startCounting() {
        guard counting == nil, !uncounted.isEmpty else { return }
        let current = generation
        let counting = client.summarize(source: folder.sourceId, paths: uncounted)
        self.counting = counting
        countTask = Task { [weak self] in
            while let summary = try? await counting.next() {
                guard let self, self.generation == current else { return }
                self.summaries[summary.path] = summary
                self.uncounted.removeAll { $0 == summary.path }
            }
            guard let self, self.generation == current else { return }
            self.counting = nil
            self.uncounted = []
        }
    }
}

extension UUID {
    /// Stands for the only view of a model.
    nonisolated static let noViewer = UUID(uuid: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
}

// MARK: - Scrolling

/// Where a folder is scrolled to. Views that only care about which rows exist
/// read `firstRow`, which changes far less often than `offset`.
@MainActor
@Observable
final class FolderScroll {
    private(set) var offset: Double
    private(set) var firstRow = 0
    private(set) var viewport: Double = 800
    private(set) var width: Double = 390

    init(offset: Double = 0) {
        self.offset = offset
    }

    func resize(width: Double, viewport: Double) {
        if self.width != width { self.width = width }
        if self.viewport != viewport { self.viewport = viewport }
    }

    func move(to offset: Double, rowHeight: Double) {
        if self.offset != offset { self.offset = offset }
        let row = rowHeight > 0 ? Int((max(0, offset) / rowHeight).rounded(.down)) : 0
        if row != firstRow { firstRow = row }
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

/// The source list and the pinned folders. All requests for them take one
/// path, at least `listGap` apart.
@MainActor
@Observable
final class SourcesStore {
    static let listGap: Duration = .seconds(1)

    private(set) var state = SourcesState()
    private(set) var pins: [FolderRef] = []
    private(set) var loaded = false
    /// Goes up when folders on screen have to be read again.
    private(set) var revision = 0

    @ObservationIgnored let client: any SourcesClient
    /// Told of every new source list.
    @ObservationIgnored var onSources: (([SourceItem]) -> Void)?
    @ObservationIgnored private let clock: any SourceClock
    @ObservationIgnored private var updates: Task<Void, Never>?
    @ObservationIgnored private var fetcher: Task<Void, Never>?
    @ObservationIgnored private var wanted = 0
    @ObservationIgnored private var served = 0
    @ObservationIgnored private var waiters: [(number: Int, continuation: CheckedContinuation<Void, Never>)] = []
    @ObservationIgnored private var lastFetch: Duration?
    /// Connection states that arrived while the list was being fetched.
    @ObservationIgnored private var newerStates: [UInt64: SourceStatus] = [:]

    init(client: any SourcesClient, clock: any SourceClock = SystemSourceClock()) {
        self.client = client
        self.clock = clock
    }

    func start() {
        guard updates == nil else { return }
        let stream = client.updates()
        requestList()
        updates = Task { [weak self] in
            for await update in stream {
                guard let self else { return }
                switch update {
                case .source(let status):
                    self.newerStates[status.sourceId] = status
                    self.state.apply(status)
                case .scan(let scan):
                    self.state.apply(scan)
                    // The time of the last scan and the counts have changed.
                    if scan.phase.isFinal { await self.reload() }
                case .library:
                    self.revision += 1
                    self.requestList()
                }
            }
        }
    }

    /// Returns once a list asked for no earlier than this call is in place.
    func reload() async {
        let number = requestList()
        await withCheckedContinuation { waiters.append((number, $0)) }
    }

    func refresh() async {
        revision += 1
        await reload()
    }

    @discardableResult
    private func requestList() -> Int {
        wanted += 1
        if fetcher == nil { fetcher = Task { await fetchLists() } }
        return wanted
    }

    private func fetchLists() async {
        while served < wanted {
            if let lastFetch {
                let wait = lastFetch + Self.listGap - clock.now()
                if wait > .zero { try? await clock.sleep(for: wait) }
            }
            let number = wanted
            lastFetch = clock.now()
            newerStates = [:]
            let sources = try? await client.sources()
            let pins = try? await client.pinnedFolders()
            if let sources {
                state.sources = sources
                // The answer may be older than what has been heard since.
                newerStates.values.forEach { state.apply($0) }
                onSources?(state.sources)
            }
            if let pins { self.pins = pins }
            loaded = true
            served = number
            for waiter in waiters where waiter.number <= number { waiter.continuation.resume() }
            waiters.removeAll { $0.number <= number }
        }
        fetcher = nil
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

/// One visit in the back and forward list.
nonisolated struct SourceStep: Sendable, Equatable, Identifiable {
    var id: Int
    var route: SourceRoute
}

/// Back and forward for the single-page layout.
nonisolated struct SourceHistory: Sendable, Equatable {
    static let limit = 20

    private(set) var steps = [SourceStep(id: 0, route: .home)]
    private(set) var index = 0
    private var lastID = 0

    var entries: [SourceRoute] { steps.map(\.route) }
    var step: SourceStep { steps[index] }
    var current: SourceRoute { step.route }
    var canGoBack: Bool { index > 0 }
    var canGoForward: Bool { index < steps.count - 1 }

    mutating func push(_ route: SourceRoute) {
        guard route != current else { return }
        lastID += 1
        steps = Array(steps.prefix(index + 1)) + [SourceStep(id: lastID, route: route)]
        steps = Array(steps.suffix(Self.limit))
        index = steps.count - 1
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
    @ObservationIgnored let defaults: UserDefaults
    private(set) var order: FolderOrder
    private var modes: [String: String]
    /// Whether the first-run page was left without adding a source.
    private(set) var skippedFirstRun: Bool

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let field = defaults.string(forKey: "sources.sortField").flatMap(FolderSortField.init) ?? .name
        order = FolderOrder(field: field, descending: defaults.bool(forKey: "sources.sortDescending"))
        modes = defaults.dictionary(forKey: "sources.viewModes") as? [String: String] ?? [:]
        skippedFirstRun = defaults.bool(forKey: "app.skippedFirstRun")
    }

    func skipFirstRun() {
        skippedFirstRun = true
        defaults.set(true, forKey: "app.skippedFirstRun")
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
