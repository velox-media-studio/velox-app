import Foundation
import Observation

/// The state of the library page: what is above the wall, which part of the
/// wall has been read, and how both follow the library as it changes.
@MainActor
@Observable
final class LibraryBrowseStore {
    static let pageSize = 60
    /// How far the wall is scrolled, for the page that shows it next.
    @ObservationIgnored var wallOffset: CGFloat = 0
    static let continueLimit = 12
    /// Loaded pages kept on each side of the ones on screen.
    static let pagesKept = 2

    enum Phase: Hashable {
        case loading
        case failed
        case ready
    }

    enum Message: Hashable {
        case loadFailed
        case stillOffline
    }

    private(set) var phase: Phase = .loading
    private(set) var overview: LibraryOverview?
    private(set) var continueItems: [ContinueItem] = []
    private(set) var query: WallQuery
    /// Slots in the wall; nil until the first page of a query arrives.
    private(set) var total: Int?
    private(set) var sections: [WallSection] = []
    var message: Message?

    private var pages: [Int: [WallItem?]] = [:]
    /// Slot `i` shows item `i + shift` of the library. It is not zero while
    /// titles added above the reading position are held back.
    private(set) var shift = 0

    @ObservationIgnored private let client: any LibraryBrowseClient
    @ObservationIgnored private let defaults: UserDefaults?
    @ObservationIgnored private let settleDelay: Duration
    @ObservationIgnored private let calendar: Calendar
    /// Goes up with every new query; answers for older queries are dropped.
    @ObservationIgnored private var generation = 0
    /// Goes up whenever loaded pages stop being current.
    @ObservationIgnored private var epoch = 0
    @ObservationIgnored private var revision: UInt64 = 0
    @ObservationIgnored private var stale: Set<Int> = []
    @ObservationIgnored private var inFlight: [Int: Task<Void, Never>] = [:]
    @ObservationIgnored private var settling: Task<Void, Never>?
    @ObservationIgnored private var visible: Range<Int> = 0..<0
    @ObservationIgnored private var sectionsWanted = false
    @ObservationIgnored private var atRest = true
    @ObservationIgnored private var listening: Task<Void, Never>?
    @ObservationIgnored private var started = false

    private static let sortKey = "library.sort"
    private static let directionKey = "library.sortDirection"

    init(
        client: any LibraryBrowseClient,
        defaults: UserDefaults? = .standard,
        settleDelay: Duration = .milliseconds(90),
        calendar: Calendar = .current
    ) {
        self.client = client
        self.defaults = defaults
        self.settleDelay = settleDelay
        self.calendar = calendar
        var query = WallQuery()
        query.posterBadges = PosterBadgeChoice.stored(in: defaults) != .off
        if let sort = defaults?.string(forKey: Self.sortKey).flatMap(WallSort.init) {
            query.sort = sort
            query.direction = defaults?.string(forKey: Self.directionKey)
                .flatMap(SortDirection.init) ?? sort.defaultDirection
        }
        self.query = query
    }

    deinit {
        listening?.cancel()
    }

    // MARK: Reading

    func item(at slot: Int) -> WallItem? {
        guard let page = pages[slot / Self.pageSize] else { return nil }
        let index = slot % Self.pageSize
        return index < page.count ? page[index] : nil
    }

    var loadedPageNumbers: Set<Int> { Set(pages.keys) }

    var split: ContinueSplit { ContinueSplit(continueItems) }

    var isScanning: Bool { overview?.scan != nil }

    /// What the bar above the tabs offers to carry on with: the same item the
    /// big picture shows. Nothing without a source, while the first scan runs
    /// or when nothing was recognized.
    var resumeItem: ContinueItem? {
        guard let overview, overview.hasSources, overview.scan == nil,
              !(overview.unrecognized != nil && overview.allCount == 0)
        else { return nil }
        return continueItems.first
    }

    func sectionLabel(at slot: Int) -> WallSectionLabel? {
        WallSectioning.label(at: slot + shift, in: sections)
    }

    // MARK: Loading

    func start() async {
        guard !started else { return }
        started = true
        let updates = client.updates()
        listening = Task { [weak self] in
            for await update in updates {
                guard let self else { return }
                await self.apply(update)
            }
        }
        await reload()
    }

    /// Reads the header and the first page again, keeping what is on screen
    /// until the answers arrive.
    func reload() async {
        if overview == nil { phase = .loading }
        do {
            let fresh = try await client.overview()
            overview = fresh
            if fresh.scan != nil { useDiscoveryOrder() }
            continueItems = try await client.continueWatching(limit: Self.continueLimit)
            try await readFirstPage()
            phase = .ready
        } catch {
            fail()
        }
    }

    func retry() async {
        message = nil
        await reload()
    }

    private func fail() {
        if overview == nil || total == nil {
            phase = .failed
        } else {
            message = .loadFailed
        }
    }

    private func readFirstPage() async throws {
        let asked = generation
        let page = try await client.page(query, offset: 0, limit: Self.pageSize)
        guard asked == generation else { return }
        revision = max(revision, page.revision)
        epoch += 1
        cancelPages()
        shift = 0
        pages = [0: page.items]
        stale = []
        total = page.total
        sections = []
        requestMissing()
        if sectionsWanted { await readSections() }
    }

    /// Tells the store which slots are on screen. Pages are read once the
    /// range stays put, so a fast drag only loads where it ends up.
    func show(_ slots: Range<Int>) {
        guard slots != visible else { return }
        visible = slots
        let wanted = pageNumbers(for: slots)
        for (number, task) in inFlight where !wanted.contains(number) {
            task.cancel()
            inFlight[number] = nil
        }
        evict(keeping: wanted)
        settling?.cancel()
        guard wanted.contains(where: needs) else { return }
        let delay = settleDelay
        settling = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.requestMissing()
        }
    }

    private func pageNumbers(for slots: Range<Int>) -> ClosedRange<Int> {
        let first = max(0, slots.lowerBound) / Self.pageSize
        let last = max(0, slots.upperBound - 1) / Self.pageSize
        return first...max(first, last)
    }

    private func needs(_ number: Int) -> Bool {
        (pages[number] == nil || stale.contains(number))
            && inFlight[number] == nil
            && number * Self.pageSize < (total ?? 0)
    }

    private func requestMissing() {
        for number in pageNumbers(for: visible) where needs(number) {
            let asked = (generation, epoch)
            let start = number * Self.pageSize + shift
            let offset = max(0, start)
            let missing = offset - start
            let limit = Self.pageSize - missing
            guard limit > 0 else { continue }
            let query = query
            let client = client
            inFlight[number] = Task { [weak self] in
                do {
                    let page = try await client.page(query, offset: offset, limit: limit)
                    guard let self, !Task.isCancelled, asked == (self.generation, self.epoch) else { return }
                    self.inFlight[number] = nil
                    self.pages[number] = Array(repeating: nil, count: missing) + page.items.map { $0 }
                    self.stale.remove(number)
                    self.total = max(0, page.total - self.shift)
                } catch {
                    guard let self, !Task.isCancelled, asked == (self.generation, self.epoch) else { return }
                    self.inFlight[number] = nil
                    self.message = .loadFailed
                }
            }
        }
    }

    private func evict(keeping wanted: ClosedRange<Int>) {
        let kept = (wanted.lowerBound - Self.pagesKept)...(wanted.upperBound + Self.pagesKept)
        for number in pages.keys where !kept.contains(number) {
            pages[number] = nil
            stale.remove(number)
        }
    }

    private func cancelPages() {
        for task in inFlight.values { task.cancel() }
        inFlight = [:]
        settling?.cancel()
    }

    /// Waits until the pages asked for so far have answered.
    func finishLoading() async {
        await settling?.value
        while let task = inFlight.values.first {
            await task.value
        }
    }

    // MARK: Query

    func setQuery(_ next: WallQuery) async {
        guard next != query else { return }
        if next.sort != query.sort || next.direction != query.direction {
            defaults?.set(next.sort.rawValue, forKey: Self.sortKey)
            defaults?.set(next.direction.rawValue, forKey: Self.directionKey)
        }
        replaceQuery(next)
        do {
            try await readFirstPage()
            phase = .ready
        } catch {
            fail()
        }
    }

    /// Reads the same wall again, in place, when the poster marks are turned
    /// on or off.
    func setPosterBadges(_ choice: PosterBadgeChoice) async {
        let wanted = choice != .off
        guard query.posterBadges != wanted else { return }
        query.posterBadges = wanted
        guard started else { return }
        await refresh()
    }

    private func replaceQuery(_ next: WallQuery) {
        query = next
        generation += 1
        cancelPages()
        pages = [:]
        stale = []
        total = nil
        sections = []
        shift = 0
        visible = 0..<0
    }

    /// While the first scan runs, new titles go at the end so that nothing
    /// moves under a finger. The saved sorting comes back on the next launch.
    private func useDiscoveryOrder() {
        var next = query
        next.sort = .addedAt
        next.direction = .ascending
        if next != query { replaceQuery(next) }
    }

    // MARK: Sections

    func loadSections() async {
        sectionsWanted = true
        if sections.isEmpty { await readSections() }
    }

    private func readSections() async {
        let asked = generation
        guard let fresh = try? await client.sections(query), asked == generation else { return }
        sections = fresh
    }

    // MARK: Changes

    /// `atTopAndIdle` is true when the wall is at its top and not being
    /// touched, which is the only time held-back titles may appear.
    func setAtRest(_ atTopAndIdle: Bool) async {
        atRest = atTopAndIdle
        if atTopAndIdle && shift != 0 {
            do { try await readFirstPage() } catch { fail() }
        }
    }

    func apply(_ update: LibraryUpdate) async {
        switch update {
        case .changed(let next):
            guard next > revision else { return }
            revision = next
            await refresh()
        case .scan(let progress):
            let wasScanning = overview?.scan != nil
            overview?.scan = progress
            if progress != nil && !wasScanning {
                useDiscoveryOrder()
                await reload()
            } else if progress == nil && wasScanning {
                await refresh()
            }
        case .sources:
            await refresh()
        }
    }

    private func refresh() async {
        guard overview != nil, total != nil else {
            await reload()
            return
        }
        do {
            overview = try await client.overview()
            continueItems = try await client.continueWatching(limit: Self.continueLimit)
            if atRest {
                try await readInPlace()
            } else {
                try await holdPosition()
            }
            if sectionsWanted { await readSections() }
        } catch {
            fail()
        }
    }

    private func readInPlace() async throws {
        epoch += 1
        cancelPages()
        shift = 0
        stale = Set(pages.keys)
        let asked = (generation, epoch)
        let number = pageNumbers(for: visible).lowerBound
        let page = try await client.page(query, offset: number * Self.pageSize, limit: Self.pageSize)
        guard asked == (generation, epoch) else { return }
        total = page.total
        pages[number] = page.items
        stale.remove(number)
        requestMissing()
    }

    /// Keeps the first poster on screen where it is by finding where it went.
    private func holdPosition() async throws {
        let anchorSlot = visible.lowerBound
        let anchor = item(at: anchorSlot)?.key
        epoch += 1
        cancelPages()
        stale = Set(pages.keys)
        let asked = (generation, epoch)
        let around = max(0, anchorSlot + shift - Self.pageSize)
        let page = try await client.page(query, offset: around, limit: Self.pageSize * 3)
        guard asked == (generation, epoch) else { return }
        if let anchor, let found = page.items.firstIndex(where: { $0.key == anchor }) {
            shift = around + found - anchorSlot
        }
        total = max(0, page.total - shift)
        requestMissing()
    }

    // MARK: Offline sources

    func retryOffline() async {
        await client.retryOffline()
        await refresh()
        if overview?.offlineSources.isEmpty == false {
            message = .stillOffline
        }
    }
}

/// Whether the wall rests at its top, which is when titles held back above it
/// may appear. The scroll geometry and the scroll phase each say a part of it,
/// in either order, so both are taken as they come.
///
/// Only a finger keeps a wall at its top from resting. The system also reports
/// a scroll of its own while a page lays out, and may never report its end; if
/// one does move the wall, the geometry says so.
struct WallRest {
    enum Motion {
        case still
        /// Under a finger, or coasting after it.
        case touched
        /// Scrolled by the app or the system.
        case scripted
    }

    /// Nil until the two have said enough to tell.
    private(set) var atRest: Bool?
    private var touched = false
    private var atTop: Bool?

    /// `offset` is how far the wall is scrolled and `scrollable` how far it
    /// can be; a wall that fits the window is always at its top.
    /// Returns the answer when it changes.
    mutating func moved(offset: CGFloat, scrollable: CGFloat) -> Bool? {
        atTop = offset <= 1 || scrollable <= 1
        return settle()
    }

    /// Returns the answer when it changes.
    mutating func phase(_ motion: Motion) -> Bool? {
        touched = motion == .touched
        return settle()
    }

    private mutating func settle() -> Bool? {
        let next = touched ? false : atTop
        guard let next, next != atRest else { return nil }
        atRest = next
        return next
    }
}
