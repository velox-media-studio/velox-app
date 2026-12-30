import Foundation
import Testing
@testable import Velox

private let english = Locale(identifier: "en")
private let chinese = Locale(identifier: "zh-Hans")

private let movie = Movie(id: 1, title: "Amber Lantern", genres: [])
private let show = Show(id: 7, title: "Harbor Lights", genres: [])

private func episode(_ season: UInt32, _ number: UInt32) -> Episode {
    Episode(
        id: UInt64(season * 100 + number), showId: 7, seasonId: UInt64(season),
        seasonNumber: season, episodeNumber: number, title: "Night Shift")
}

private func carryOn(
    movie: Movie? = nil, show: Show? = nil, episode: Episode? = nil, file: LibraryFile? = nil,
    fileId: UInt64, startMs: UInt64, available: Bool = true
) -> ContinueItem {
    ContinueItem(
        movie: movie, show: show, episode: episode, file: file, fileId: fileId,
        available: available, positionMs: startMs, durationMs: 600_000, lastActivityAtEpochSec: 0,
        action: PlayAction(kind: .resume, fileId: fileId, startMs: startMs, available: available))
}

@MainActor
private func detail(title: String = "Amber Lantern") -> MovieDetail {
    var named = movie
    named.title = title
    return MovieDetail(movie: named, versions: [], people: [])
}

@MainActor
private final class Page: LibraryPlayerPage {
    var prepared: [String] = []
    var opened: [(target: LibraryPlayTarget, fromStart: Bool)] = []
    var failures = 0

    func prepare(title: String) { prepared.append(title) }
    func open(_ target: LibraryPlayTarget, fromStart: Bool) { opened.append((target, fromStart)) }
    func failed() { failures += 1 }
}

/// Lookups that answer only when the test says so.
private actor Lookups {
    private var waiting: [UInt64: CheckedContinuation<LibraryPlayTarget, any Error>] = [:]

    func find(_ fileId: UInt64, _ title: String) async throws -> LibraryPlayTarget {
        try await withCheckedThrowingContinuation { waiting[fileId] = $0 }
    }

    func isWaiting(_ fileId: UInt64) -> Bool { waiting[fileId] != nil }

    func answer(_ fileId: UInt64) {
        waiting.removeValue(forKey: fileId)?.resume(returning: LibraryPlayTarget(
            sourceId: 3, path: "films/\(fileId).mkv", fileId: fileId, title: "\(fileId)"))
    }

    func fail(_ fileId: UInt64, _ error: any Error) {
        waiting.removeValue(forKey: fileId)?.resume(throwing: error)
    }
}

private func until(_ lookups: Lookups, isWaitingFor fileId: UInt64) async {
    while await !lookups.isWaiting(fileId) { await Task.yield() }
}

/// What a detail page reads; each read can be held back.
@MainActor
private final class Shelf {
    var value: MovieDetail = detail()
    var missing = false
    var reads = 0
    var holding = false
    private var held: [CheckedContinuation<Void, Never>] = []

    func read() async throws -> MovieDetail {
        reads += 1
        // Taken before waiting, so a held read answers with what was there
        // when it was asked.
        let now = value
        if holding { await withCheckedContinuation { held.append($0) } }
        if missing { throw LibraryError.notFound }
        return now
    }

    var heldReads: Int { held.count }

    func release() {
        holding = false
        let waiting = held
        held = []
        waiting.forEach { $0.resume() }
    }
}

@MainActor
private func loaded(_ model: MovieDetailModel) -> String? {
    if case .loaded(let detail) = model.state { return detail.movie.title }
    return nil
}

@MainActor
private func wait(_ condition: () -> Bool) async {
    for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
}

@MainActor
struct LibraryPlaybackTests {
    @Test func carryingOnTakesTheFileAndStartOfTheCard() {
        let film = PlayerContext.continuing(
            carryOn(movie: movie, fileId: 11, startMs: 90_000), locale: english)
        #expect(film.fileId == 11)
        #expect(film.startMs == 90_000)
        #expect(film.title == "Amber Lantern")
        #expect(!film.fromStart)

        let next = PlayerContext.continuing(
            carryOn(show: show, episode: episode(2, 1), fileId: 12, startMs: 0), locale: chinese)
        #expect(next.fileId == 12)
        #expect(next.title == "Harbor Lights 第 2 季第 1 集")

        let loose = LibraryFile(
            id: 13, sourceId: 3, locator: "misc/clip.mkv", metadata: FileMetadata(sizeBytes: 1))
        let file = PlayerContext.continuing(
            carryOn(file: loose, fileId: 13, startMs: 5_000), locale: english)
        #expect(file.fileId == 13)
        #expect(file.title.contains("clip"))
    }

    @Test func theDetailButtonsAndRowsTakeTheirOwnFile() throws {
        let main = PlayerContext.movie(detail(), fileId: 21, startMs: 40_000)
        #expect(main.fileId == 21)
        #expect(main.startMs == 40_000)
        #expect(main.title == "Amber Lantern")
        #expect(!main.fromStart)

        let again = PlayerContext.movie(detail(), fileId: 21, startMs: 40_000, fromStart: true)
        #expect(again.fromStart)
        #expect(again.startMs == 0)

        let item = EpisodeWithProgress(episode: episode(1, 3), available: true, fileId: 31)
        let context = try #require(
            PlayerContext.episode(item, of: show, startMs: 7_000, locale: chinese))
        #expect(context.fileId == 31)
        #expect(context.startMs == 7_000)
        #expect(context.title == "Harbor Lights 第 1 季第 3 集")

        let noFile = EpisodeWithProgress(episode: episode(1, 4), available: false)
        #expect(PlayerContext.episode(noFile, of: show, startMs: 0, locale: chinese) == nil)
    }

    @Test func aTitleThatCannotPlayOpensItsPage() {
        let offline = carryOn(movie: movie, fileId: 11, startMs: 1, available: false)
        #expect(offline.opensDetail)
        #expect(offline.detailRoute == .movie(1))
        let episodeOffline = carryOn(
            show: show, episode: episode(1, 1), fileId: 12, startMs: 1, available: false)
        #expect(episodeOffline.detailRoute == .show(7))
        #expect(!carryOn(movie: movie, fileId: 11, startMs: 1).opensDetail)
        #expect(!carryOn(fileId: 13, startMs: 1, available: false).opensDetail)
    }

    @Test func theLastThingTappedIsTheOneThatOpens() async {
        let page = Page()
        let lookups = Lookups()
        let playback = LibraryPlayback(page: page) { try await lookups.find($0, $1) }
        let first = PlayerContext(title: "A", startMs: 0, qualityLabelKey: nil, fileId: 1)
        let second = PlayerContext(title: "B", startMs: 0, qualityLabelKey: nil, fileId: 2)

        playback.play(first)
        // The page is up before anything is found.
        #expect(page.prepared == ["A"])
        #expect(page.opened.isEmpty)
        await until(lookups, isWaitingFor: 1)
        playback.play(second)
        await until(lookups, isWaitingFor: 2)
        await lookups.answer(2)
        await playback.finishLookup()
        await lookups.answer(1)
        for _ in 0..<50 { await Task.yield() }
        #expect(page.opened.map(\.target.fileId) == [2])
    }

    @Test func aDoubleTapOpensOnceAndClosingForgetsTheLookup() async {
        let page = Page()
        let lookups = Lookups()
        let playback = LibraryPlayback(page: page) { try await lookups.find($0, $1) }
        let request = PlayerContext(
            title: "A", startMs: 0, qualityLabelKey: nil, fileId: 1, fromStart: true)

        playback.play(request)
        playback.play(request)
        #expect(page.prepared == ["A"])
        await until(lookups, isWaitingFor: 1)
        playback.cancel()
        await lookups.answer(1)
        for _ in 0..<50 { await Task.yield() }
        #expect(page.opened.isEmpty)

        playback.play(request)
        await until(lookups, isWaitingFor: 1)
        await lookups.answer(1)
        await playback.finishLookup()
        #expect(page.opened.map(\.fromStart) == [true])
    }

    @Test func aFailedLookupSaysWhyAndCanBeTriedAgain() async {
        let page = Page()
        let lookups = Lookups()
        let playback = LibraryPlayback(page: page) { try await lookups.find($0, $1) }
        let request = PlayerContext(title: "A", startMs: 0, qualityLabelKey: nil, fileId: 1)

        playback.play(request)
        await until(lookups, isWaitingFor: 1)
        await lookups.fail(1, LibraryError.unavailable)
        await playback.finishLookup()
        #expect(playback.problem == .other)
        #expect(page.failures == 1)

        playback.retry()
        #expect(playback.problem == nil)
        await until(lookups, isWaitingFor: 1)
        await lookups.fail(1, LibraryError.notFound)
        await playback.finishLookup()
        #expect(playback.problem == .gone)
        #expect(page.opened.isEmpty)
    }

    @Test func changesAreReadAtMostOncePerInterval() async {
        let shelf = Shelf()
        let model = MovieDetailModel { try await shelf.read() }
        await model.loadIfNeeded()
        let (updates, send) = AsyncStream.makeStream(of: LibraryUpdate.self)
        let following = Task { await model.follow(updates, interval: .milliseconds(300)) }
        await wait { shelf.reads == 2 }

        shelf.value = detail(title: "Renamed")
        for revision in 1...20 { send.yield(.changed(UInt64(revision))) }
        try? await Task.sleep(for: .milliseconds(100))
        // Still inside the interval.
        #expect(shelf.reads == 2)
        await wait { loaded(model) == "Renamed" }
        #expect(shelf.reads == 3)

        send.yield(.scan(nil))
        try? await Task.sleep(for: .milliseconds(500))
        #expect(shelf.reads == 3)
        following.cancel()
    }

    @Test func anOlderReadDoesNotUndoWhatWasJustMarked() async throws {
        let shelf = Shelf()
        let model = MovieDetailModel { try await shelf.read() }
        await model.loadIfNeeded()

        shelf.holding = true
        let reading = Task { await model.reload() }
        await wait { shelf.heldReads == 1 }
        shelf.value = detail(title: "Marked")
        let marking = Task {
            try await model.write(detail(title: "Marking")) { detail(title: "Marked") }
        }
        await wait { loaded(model) != "Amber Lantern" }
        shelf.release()
        await reading.value
        try await marking.value
        #expect(loaded(model) == "Marked")
    }

    @Test func aReadFromBeforeAChangeIsDroppedEvenWhenItArrivesLast() async throws {
        let shelf = Shelf()
        let model = MovieDetailModel { try await shelf.read() }
        await model.loadIfNeeded()

        shelf.holding = true
        let reading = Task { await model.reload() }
        await wait { shelf.heldReads == 1 }
        shelf.holding = false
        shelf.value = detail(title: "Marked")
        try await model.write(detail(title: "Marking")) { detail(title: "Marked") }
        shelf.release()
        await reading.value
        #expect(loaded(model) == "Marked")
    }

    @Test func aTitleTakenOutOfTheLibrarySaysSoAndCanComeBack() async {
        let shelf = Shelf()
        let model = MovieDetailModel { try await shelf.read() }
        await model.loadIfNeeded()
        shelf.missing = true
        await model.reload()
        guard case .removed = model.state else {
            Issue.record("still shows the title")
            return
        }
        shelf.missing = false
        await model.reload()
        #expect(loaded(model) == "Amber Lantern")
    }

    @Test func theChosenSeasonStaysWhileItExists() {
        func season(_ id: UInt64) -> SeasonDetail {
            SeasonDetail(
                season: Season(id: id, showId: 7, seasonNumber: UInt32(id)), episodes: [])
        }
        var held = ShowDetail(show: show, seasons: [season(1), season(2)], people: [])
        held.nextUp = NextUp(
            seasonId: 1, episodeId: 101, seasonNumber: 1, episodeNumber: 1, fileId: 1,
            startMs: 0, inProgress: false, available: true)
        #expect(SeasonSelection.resolved(current: nil, in: held) == 1)
        #expect(SeasonSelection.resolved(current: 2, in: held) == 2)
        held.seasons = [season(1)]
        #expect(SeasonSelection.resolved(current: 2, in: held) == 1)
    }

    @Test func aWallWithNothingOnTheWayIsSaidToBeEmpty() {
        var overview = LibraryOverview(hasSources: true)
        #expect(overview.isBare)
        overview.allCount = 1
        #expect(!overview.isBare)
        #expect(!LibraryOverview(hasSources: false).isBare)
    }
}
