import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private let chinese = Locale(identifier: "zh-Hans")

/// Collects what a queue reports.
nonisolated private final class Reports: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [Bool] = []
    func add(_ value: Bool) { lock.withLock { values.append(value) } }
    var all: [Bool] { lock.withLock { values } }
}

/// From a card or a button to the file the player is handed, against the real
/// core.
@MainActor
struct LibraryPlayFlowTests {
    @Test(.timeLimit(.minutes(5))) func savedProgressReachesThePagesAndTheCards() async throws {
        let fixture = try await LibraryFixture.make()
        defer { fixture.remove() }
        let items = try await fixture.items()
        let amber = try #require(items["Amber Lantern"]).id
        let harbor = try #require(items["Harbor Lights"]).id
        let film = try #require(try await fixture.details.fetchMovieDetail(id: amber).versions.first).file.id
        let show = try await fixture.details.fetchShowDetail(id: harbor)
        let episode = try #require(show.seasons[1].episodes[0].fileId)

        let model = MovieDetailModel(client: fixture.details, movieId: amber)
        await model.loadIfNeeded()
        let following = Task { await model.follow(fixture.browse.updates()) }
        defer { following.cancel() }

        try await fixture.setProgress(file: film, positionMs: 120_000, durationMs: 600_000)
        try await eventually("the open page shows the progress") { () -> Bool in
            guard case .loaded(let detail) = model.state else { return false }
            return detail.progress?.positionMs == 120_000
                && detail.versions.first?.resumePositionMs == 120_000
        }
        try await Task.sleep(for: .milliseconds(1100))
        try await fixture.setProgress(file: episode, positionMs: 60_000, durationMs: 600_000)

        let cards = try await fixture.browse.continueWatching(limit: 10)
        #expect(cards.count == 2)
        let contexts = cards.map { PlayerContext.continuing($0, locale: chinese) }
        #expect(contexts.map(\.fileId) == [episode, film])
        #expect(contexts.map(\.startMs) == [60_000, 120_000])
        #expect(contexts.map(\.title) == ["Harbor Lights 第 2 季第 1 集", "Amber Lantern"])

        var paths: [String] = []
        for context in contexts {
            let target = try await fixture.details.playTarget(
                fileId: try #require(context.fileId), title: .movie(context.title), locale: chinese)
            #expect(target.title == context.title)
            paths.append(target.path)
        }
        #expect(paths == [
            "Harbor Lights/Season 2/Harbor Lights S02E01.mkv",
            "Amber Lantern/Amber Lantern.mkv",
        ])

        // Taken out of the library while its page is open.
        try await fixture.services.library.setFolderInLibrary(
            sourceId: fixture.filmsId, path: "", included: false, kind: .movie)
        try await eventually("the page says the title is gone") { () -> Bool in
            if case .removed = model.state { true } else { false }
        }

        let showPage = ShowDetailModel(client: fixture.details, showId: harbor)
        await showPage.loadIfNeeded()
        try await fixture.services.library.setFolderInLibrary(
            sourceId: fixture.seriesId, path: "", included: false, kind: .show)
        await showPage.reload()
        guard case .removed = showPage.state else {
            Issue.record("the show page still lists episodes")
            return
        }
    }

    @Test(.timeLimit(.minutes(5))) func aFirstScanThatCannotReadLeavesASentenceNotABlankWall() async throws {
        let sandbox = try Sandbox()
        let (host, services) = try await openHost(sandbox)
        defer {
            host.shutdown()
            sandbox.remove()
        }
        let folder = try sandbox.folder("gone")
        let address = try host.folders.add(folder)
        let draft = try await services.sources.startConnect(draft: localDraft(address)).result()
        let source = try await draft.save(name: "gone", checkOnOpen: false, selections: [])
        try FileManager.default.removeItem(at: folder)
        try await services.library.setFolderInLibrary(
            sourceId: source.id, path: "", included: true, kind: .movie)
        _ = try? await scanAndWait(source.id, host, services)

        let browse = CoreLibraryBrowseClient(host: host)
        try await eventually("nothing is on the way") { () async throws -> Bool in
            try await browse.overview().isBare
        }
    }

    @Test func aMeteredNetworkIsReportedFromTheStart() async throws {
        let queue = DispatchQueue(label: "metered-test")
        let reports = Reports()
        let filter = NetworkChangeFilter(delay: 0.05, queue: queue, onMetered: { reports.add($0) }) {}
        var signature = NetworkSignature(reachable: true, interfaces: ["wifi"], cellular: false)
        filter.observe(signature)
        filter.observe(signature)
        signature.metered = true
        filter.observe(signature)
        queue.sync {}
        #expect(reports.all == [false, true])
    }
}
