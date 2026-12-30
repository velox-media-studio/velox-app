import Foundation
import Testing
#if canImport(Velox)
@testable import Velox
#endif

private nonisolated var utc: Calendar {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(identifier: "UTC")!
    return calendar
}

private nonisolated func date(_ day: Int, _ hour: Int, month: Int = 12) -> Date {
    utc.date(from: DateComponents(year: 2026, month: month, day: day, hour: hour))!
}

/// A wall that can change and can be slow.
private actor ScriptedClient: LibraryBrowseClient {
    var ids: [UInt64]
    var revision: UInt64 = 1
    var failing = false
    private var held = false
    private var waiters: [CheckedContinuation<Void, Never>] = []
    private(set) var offsets: [Int] = []
    private(set) var cancelled = 0

    init(count: Int) { ids = (0..<count).map(UInt64.init) }

    func hold() { held = true }
    func release() {
        held = false
        waiters.forEach { $0.resume() }
        waiters = []
    }
    func setFailing(_ value: Bool) { failing = value }
    func insertAtFront(_ count: Int) {
        let next = UInt64(ids.count + 1_000_000)
        ids.insert(contentsOf: (0..<count).map { next + UInt64($0) }, at: 0)
        revision += 1
    }

    func overview() async throws -> LibraryOverview {
        if failing { throw CocoaError(.fileReadUnknown) }
        return LibraryOverview(hasSources: true, allCount: ids.count, movieCount: ids.count)
    }

    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        // A 4K query answers at once; anything else can be held back.
        let slow = !query.uhd4K
        offsets.append(offset)
        let all = query.uhd4K ? ids.filter { $0 % 2 == 0 } : ids
        let end = min(all.count, offset + limit)
        let slice = offset < end ? Array(all[offset..<end]) : []
        let answer = WallPage(items: slice.map(Self.item), total: all.count, revision: revision)
        if held && slow {
            await withCheckedContinuation { waiters.append($0) }
        }
        if Task.isCancelled {
            cancelled += 1
            throw CancellationError()
        }
        return answer
    }

    func sections(_ query: WallQuery) async throws -> [WallSection] { [] }
    func continueWatching(limit: Int) async throws -> [ContinueItem] { [] }
    nonisolated func updates() -> AsyncStream<LibraryUpdate> { AsyncStream { $0.finish() } }
    func retryOffline() async {}

    nonisolated static func item(_ id: UInt64) -> WallItem {
        WallItem(mediaType: .movie, id: id, title: "T\(id)", originalTitle: nil, year: 2025, overview: nil,
                 rating: 7, genres: [], addedAtEpochSec: Int64(id), watched: false, lastPlayedAtEpochSec: nil,
                 available: true, indexLetter: "T", poster: nil, progressPercent: nil, seasonCount: nil,
                 unwatchedEpisodes: nil)
    }
}

@MainActor
private func makeStore(_ client: ScriptedClient) -> LibraryBrowseStore {
    LibraryBrowseStore(client: client, defaults: nil, settleDelay: .milliseconds(5), calendar: utc)
}

/// Lets the client receive what has been asked of it.
private func yieldALittle() async {
    try? await Task.sleep(for: .milliseconds(40))
}

@Suite("Library page: when playback stopped")
struct StoppedWhenTests {
    private let now = date(30, 12)

    private func when(_ stopped: Date) -> StoppedWhen {
        StoppedWhen.of(stopped, now: now, calendar: utc)
    }

    @Test func words() {
        #expect(when(date(30, 1)) == .today)
        #expect(when(date(29, 18)) == .lastNight)
        #expect(when(date(29, 17)) == .yesterday)
        if case .weekday = when(date(24, 12)) {} else { Issue.record("six days ago is a weekday") }
        #expect(when(date(3, 9)) == .date(month: 12, day: 3))
    }
}

@Suite("Library page: paging")
@MainActor
struct LibraryPagingTests {
    @Test func firstPageThenOnlyWhereTheScrollStops() async {
        let client = ScriptedClient(count: 1000)
        let store = makeStore(client)
        await store.start()
        #expect(store.total == 1000)
        #expect(store.loadedPageNumbers == [0])
        // A fast drag passes many places and stops at one.
        for slot in stride(from: 0, through: 600, by: 60) {
            store.show(slot..<(slot + 18))
        }
        await store.finishLoading()
        #expect(store.item(at: 600)?.id == 600)
        #expect(await client.offsets.allSatisfy { $0 == 0 || $0 >= 540 })
    }

    @Test func pagesLeftBehindAreCancelled() async {
        let client = ScriptedClient(count: 1000)
        let store = makeStore(client)
        await store.start()
        await client.hold()
        store.show(300..<318)
        await yieldALittle()
        store.show(900..<918)
        await yieldALittle()
        await client.release()
        await store.finishLoading()
        #expect(await client.cancelled >= 1)
        #expect(store.item(at: 900) != nil)
        #expect(store.item(at: 300) == nil)
    }

    @Test func aLateAnswerDoesNotOverwriteANewerOne() async {
        let client = ScriptedClient(count: 100)
        let store = makeStore(client)
        await store.start()
        await client.hold()
        var slow = WallQuery()
        slow.hdr = true
        let first = Task { await store.setQuery(slow) }
        await yieldALittle()
        var fast = WallQuery()
        fast.uhd4K = true
        await store.setQuery(fast)
        #expect(store.total == 50)
        await client.release()
        await first.value
        #expect(store.query == fast)
        #expect(store.total == 50)
        #expect(store.item(at: 1)?.id == 2)
    }

    @Test func newTitlesDoNotMoveTheViewedPlace() async {
        let client = ScriptedClient(count: 500)
        let store = makeStore(client)
        await store.start()
        store.show(120..<138)
        await store.finishLoading()
        await store.setAtRest(false)
        await client.insertAtFront(3)
        await store.apply(.changed(2))
        await store.finishLoading()
        #expect(store.item(at: 120)?.id == 120)
        #expect(store.total == 500)
        // Back at the top and still, the new titles appear.
        await store.setAtRest(true)
        await store.finishLoading()
        #expect(store.total == 503)
    }

    @Test func failureWithContentKeepsIt() async {
        let client = ScriptedClient(count: 30)
        let store = makeStore(client)
        await store.start()
        await client.setFailing(true)
        await store.reload()
        #expect(store.phase == .ready)
        #expect(store.message == .loadFailed)
        #expect(store.item(at: 0) != nil)
    }

    @Test func failureWithNothingShowsTheRetryPage() async {
        let client = ScriptedClient(count: 30)
        await client.setFailing(true)
        let store = makeStore(client)
        await store.start()
        #expect(store.phase == .failed)
        await client.setFailing(false)
        await store.retry()
        #expect(store.phase == .ready)
    }
}

#if DEBUG
@Suite("Library page: filters, sections, columns")
struct LibraryShapeTests {
    private func count(_ client: SampleLibraryBrowseClient, _ change: (inout WallQuery) -> Void) async throws -> Int {
        var query = WallQuery()
        change(&query)
        return try await client.page(query, offset: 0, limit: 500).total
    }

    @Test func categoriesDoNotOverlap() async throws {
        let overview = try await SampleLibraryBrowseClient(caseName: "default").overview()
        #expect(overview.movieCount + overview.showCount + overview.animationCount == overview.allCount)
    }

    @Test func filtersStack() async throws {
        let client = SampleLibraryBrowseClient(caseName: "default")
        let all = try await count(client) { _ in }
        let unwatched = try await count(client) { $0.unwatched = true }
        let both = try await count(client) { $0.unwatched = true; $0.hdr = true }
        #expect(unwatched <= all)
        #expect(both <= unwatched)
        #expect(try await count(client) { $0.category = .animation; $0.hdr = true } == 0)
    }

    @Test func sectionsStartWhereTheWordChanges() {
        let items = [2026, 2026, 2025, 2023, 2023].enumerated().map { index, year in
            var item = ScriptedClient.item(UInt64(index))
            item.year = UInt16(year)
            return item
        }
        let sections = WallSectioning.sections(for: items, sort: .year, calendar: utc)
        #expect(sections.map(\.startIndex) == [0, 2, 3])
        #expect(WallSectioning.label(at: 4, in: sections) == .year(2023))
        #expect(WallSectioning.label(at: 1, in: sections) == .year(2026))
    }

    @MainActor @Test func yearsAreWrittenWithoutGrouping() {
        let text = LibraryText(locale: Locale(identifier: "zh-Hans"))
        #expect(text.sectionLabel(.month(year: 2023, month: 7)) == "2023 年 7 月")
    }

    @Test func columns() {
        func columns(_ device: WallDevice, _ width: CGFloat, landscape: Bool = true) -> Int {
            WallLayout(device: device, contentWidth: width, landscape: landscape).columns
        }
        #expect(columns(.phone, 353, landscape: false) == 3)
        #expect(columns(.pad, 862) == 6)
        #expect(columns(.pad, 754, landscape: false) == 5)
        // A 1180 point Mac window less the sidebar and margins.
        #expect(columns(.mac, 1180 - 220 - 32 - 40) == 7)
        for width in stride(from: CGFloat(600), through: 2400, by: 37) {
            let layout = WallLayout(device: .mac, contentWidth: width, landscape: true)
            #expect(layout.width >= 112 && layout.width < 112 + 128 / CGFloat(layout.columns))
        }
    }

    @Test func onlyTheSeenRowsExist() {
        let layout = WallLayout(device: .phone, contentWidth: 353, landscape: false)
        let range = layout.visible(offset: 50_000, viewport: 800, count: 10_000)
        #expect(range.count <= Int(800 / layout.rowStride + 4) * layout.columns)
        #expect(range.lowerBound % 3 == 0)
    }
}
#endif
