// How a folder is read: what counts as content, when reading ends, leaving and
// coming back, library changes and failed refreshes. Foundation only.
import Foundation
import Testing
@testable import Velox

@MainActor
private func makeModel(_ client: ScriptedClient, _ clock: ManualClock = ManualClock()) -> FolderModel {
    FolderModel(client: client, folder: testFolder, clock: clock)
}

@MainActor
@Suite("Reading a folder")
struct FolderReadingTests {
    @Test func cachedContentStillCountsAsReading() async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.load(order: FolderOrder(), showAll: false)
        client.listings[0].feed.send(listing(["a.mkv"], stale: true))
        await until { model.entries.count == 1 }
        #expect(model.isReading)

        client.listings[0].feed.send(listing(["a.mkv", "b.mkv"]))
        client.listings[0].feed.finish()
        await until { !model.isReading }
        #expect(model.entries.count == 2)
    }

    @Test func anEmptyUnfinishedListIsNotContent() async {
        let client = ScriptedClient()
        let clock = ManualClock()
        let model = makeModel(client, clock)
        model.load(order: FolderOrder(), showAll: false)
        client.listings[0].feed.send(listing([], complete: false))
        await until { clock.waiting(within: .milliseconds(300)) == 1 }
        clock.advance(by: .milliseconds(300))
        await until("skeleton") { model.showsSkeleton }
        #expect(model.phase == .loading)
        #expect(model.snapshot == nil)

        client.listings[0].feed.send(listing(["a.mkv"], complete: false))
        await until { model.entries.count == 1 }
        #expect(model.phase == .loaded)
        #expect(!model.showsSkeleton)
        #expect(model.isReading)
    }

    @Test(arguments: [SourceError.offline, .temporarilyUnavailable, .other])
    func aFailedRefreshKeepsTheContent(error: SourceError) async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.load(order: FolderOrder(), showAll: false)
        client.listings[0].feed.send(listing(["a.mkv"], stale: true))
        client.listings[0].feed.fail(error)
        await until { !model.isReading }
        #expect(model.phase == .loaded)
        #expect(model.entries.map(\.name) == ["a.mkv"])
    }

    @Test(arguments: [
        SourceError.wrongPassword, .permissionDenied(account: nil), .notFound,
        .certificateChanged(expected: [], presented: Certificate(sha256: "", subject: "", notBefore: "", notAfter: "")),
    ])
    func someFailuresReplaceTheContent(error: SourceError) async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.load(order: FolderOrder(), showAll: false)
        client.listings[0].feed.send(listing(["a.mkv"], stale: true))
        client.listings[0].feed.fail(error)
        await until { !model.isReading }
        #expect(model.phase == .failed(error))
        #expect(model.entries.isEmpty)
    }

    @Test func leavingStopsCountingAndComingBackFinishesIt() async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        client.listings[0].feed.send(listing([], folders: ["one", "two"]))
        client.listings[0].feed.finish()
        await until { client.counts.count == 1 }
        client.counts[0].feed.send(FolderSummary(path: "media/one", videoCount: 3))
        await until { model.summaries["media/one"] != nil }

        model.disappear()
        #expect(client.counts[0].feed.isCancelled)

        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        await until { client.counts.count == 2 }
        #expect(client.counts[1].paths == ["media/two"])
        #expect(client.listings.count == 1, "the listing was complete and is not read again")
    }

    @Test func leavingStopsReadingAndComingBackReadsAgain() async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        client.listings[0].feed.send(listing(["a.mkv"], stale: true))
        await until { model.entries.count == 1 }
        model.disappear()
        #expect(client.listings[0].feed.isCancelled)

        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        #expect(client.listings.count == 2)
    }

    @Test func libraryChangesWaitForTheReadToEnd() async {
        let client = ScriptedClient()
        let clock = ManualClock()
        let model = makeModel(client, clock)
        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        for revision in 1...10 { model.libraryChanged(revision) }
        await settle()
        #expect(client.listings.count == 1)
        #expect(!client.listings[0].feed.isCancelled)

        // The read ends; the next one follows, but not before two seconds.
        client.listings[0].feed.send(listing(["a.mkv"]))
        client.listings[0].feed.finish()
        await until { !model.isReading }
        await until { clock.waiting(within: .seconds(2)) == 1 }
        clock.advance(by: .milliseconds(1900))
        await settle()
        #expect(client.listings.count == 1)
        clock.advance(by: .milliseconds(100))
        await until { client.listings.count == 2 }

        // Nothing changed during that one, so there is no third.
        client.listings[1].feed.send(listing(["a.mkv"]))
        client.listings[1].feed.finish()
        await until { !model.isReading }
        clock.advance(by: .seconds(10))
        await settle()
        #expect(client.listings.count == 2)
    }

    @Test func aPageUnderneathDoesNotReadUntilItIsBack() async {
        let client = ScriptedClient()
        let clock = ManualClock()
        let model = makeModel(client, clock)
        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        client.listings[0].feed.send(listing(["a.mkv"]))
        client.listings[0].feed.finish()
        await until { !model.isReading }
        model.disappear()
        model.libraryChanged(1)
        model.settingsChanged(order: FolderOrder(), showAll: false)
        clock.advance(by: .seconds(10))
        await settle()
        #expect(client.listings.count == 1)

        model.appear(order: FolderOrder(), showAll: false, revision: 1)
        await until { client.listings.count == 2 }
    }

    @Test func aBannerGoesWhenFreshContentArrives() async {
        let client = ScriptedClient()
        let model = makeModel(client)
        model.load(order: FolderOrder(), showAll: false)
        client.listings[0].feed.send(listing(["a.mkv"], stale: true))
        await until { model.entries.count == 1 }
        #expect(model.problem == nil)
        client.listings[0].feed.fail(SourceError.offline)
        await until { !model.isReading }
        #expect(model.isOffline)

        model.load(order: FolderOrder(), showAll: false)
        client.listings[1].feed.send(listing(["a.mkv"]))
        await until { model.problem == nil }
    }
}

@MainActor
@Suite("The source list")
struct SourceListTests {
    private func source(_ state: SourceState) -> SourceItem {
        SourceItem(id: 1, kind: .smb, name: "box", displayAddress: "box", state: state)
    }

    @Test func requestsAreASecondApartAndAnOldAnswerDoesNotUndoANewState() async {
        let client = ScriptedClient()
        client.items = [source(.online)]
        client.holdsSources = true
        let clock = ManualClock()
        let store = SourcesStore(client: client, clock: clock)
        store.start()
        await until { client.held == 1 }

        // The state changes while the list is on its way.
        client.send(.source(SourceStatus(sourceId: 1, state: .offline)))
        for _ in 0..<5 { client.send(.library) }
        await until { store.revision == 5 }
        client.holdsSources = false
        client.release()
        await until { store.loaded }
        #expect(store.state.sources.first?.state == .offline)

        #expect(client.sourceRequests == 1)
        await until { clock.waiting(within: .seconds(1)) == 1 }
        clock.advance(by: .seconds(1))
        await until { client.sourceRequests == 2 }
        await settle()
        #expect(client.sourceRequests == 2)
    }
}
