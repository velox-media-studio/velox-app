import Foundation
import Testing
#if canImport(Velox)
@testable import Velox
#endif

/// Ten titles to begin with; more can be recognized, newest first.
private actor GrowingWallClient: LibraryBrowseClient {
    private var ids: [UInt64] = Array((0..<10).reversed())

    func recognize(_ id: UInt64) { ids.insert(id, at: 0) }

    func overview() async throws -> LibraryOverview {
        LibraryOverview(hasSources: true, allCount: ids.count, movieCount: ids.count)
    }

    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        let end = min(ids.count, offset + limit)
        let items = (offset < end ? Array(ids[offset..<end]) : []).map { id in
            WallItem(mediaType: .movie, id: id, title: "T\(id)", originalTitle: nil, year: 2025, overview: nil,
                     rating: 7, genres: [], addedAtEpochSec: Int64(id), watched: false,
                     lastPlayedAtEpochSec: nil, available: true, indexLetter: "T", poster: nil,
                     progressPercent: nil, seasonCount: nil, unwatchedEpisodes: nil)
        }
        return WallPage(items: items, total: ids.count, revision: 1)
    }

    func sections(_ query: WallQuery) async throws -> [WallSection] { [] }
    func continueWatching(limit: Int) async throws -> [ContinueItem] { [] }
    nonisolated func updates() -> AsyncStream<LibraryUpdate> { AsyncStream { $0.finish() } }
    func retryOffline() async {}
}

/// The store and what the page tells it about the scroll view.
@MainActor
private struct Wall {
    let client = GrowingWallClient()
    let store: LibraryBrowseStore
    var rest = WallRest()

    init() async {
        store = LibraryBrowseStore(client: client, defaults: nil, settleDelay: .milliseconds(5))
        await store.start()
        store.show(0..<6)
        await store.finishLoading()
    }

    mutating func moved(to offset: CGFloat, scrollable: CGFloat) async {
        if let atRest = rest.moved(offset: offset, scrollable: scrollable) { await store.setAtRest(atRest) }
    }

    mutating func phase(_ motion: WallRest.Motion) async {
        if let atRest = rest.phase(motion) { await store.setAtRest(atRest) }
    }

    func recognizeOne() async {
        await client.recognize(100)
        await store.apply(.changed(2))
        await store.finishLoading()
    }
}

@Suite("Library page: resting at the top")
@MainActor
struct WallRestTests {
    @Test func aWallThatFitsTheWindowShowsNewTitles() async {
        var wall = await Wall()
        await wall.moved(to: 24, scrollable: 0)
        await wall.phase(.still)
        await wall.recognizeOne()
        #expect(wall.store.shift == 0)
        #expect(wall.store.item(at: 0)?.id == 100)
    }

    @Test func aPhaseThatCameBeforeTheGeometryDoesNotStick() async {
        var wall = await Wall()
        // The first layout: the phase says still while the offset is not yet right.
        await wall.moved(to: 40, scrollable: 900)
        await wall.phase(.still)
        await wall.moved(to: 0, scrollable: 900)
        await wall.recognizeOne()
        #expect(wall.rest.atRest == true)
        #expect(wall.store.item(at: 0)?.id == 100)
    }

    @Test func newTitlesDoNotPushAwayAPlaceFurtherDown() async {
        var wall = await Wall()
        await wall.moved(to: 800, scrollable: 5000)
        let watched = wall.store.item(at: 0)?.id
        await wall.recognizeOne()
        #expect(wall.store.shift == 1)
        #expect(wall.store.item(at: 0)?.id == watched)
    }

    /// What an iPad reports when the page opens: a scroll of the system's own
    /// that never ends, while the wall stays where it is.
    @Test func aScrollWithNoEndDoesNotHoldTitlesBack() async {
        var wall = await Wall()
        await wall.moved(to: 0, scrollable: 0)
        await wall.phase(.scripted)
        await wall.moved(to: 0, scrollable: 900)
        await wall.recognizeOne()
        #expect(wall.rest.atRest == true)
        #expect(wall.store.item(at: 0)?.id == 100)
    }

    @Test func theAnswerIsOnlyGivenWhenItChanges() {
        var rest = WallRest()
        #expect(rest.phase(.still) == nil)
        #expect(rest.moved(offset: 0, scrollable: 900) == true)
        #expect(rest.moved(offset: 0.5, scrollable: 900) == nil)
        #expect(rest.moved(offset: 30, scrollable: 900) == false)
        #expect(rest.moved(offset: 60, scrollable: 900) == nil)
        #expect(rest.phase(.touched) == nil)
        #expect(rest.moved(offset: 0, scrollable: 900) == nil)
        #expect(rest.phase(.still) == true)
        #expect(rest.phase(.touched) == false)
    }
}
