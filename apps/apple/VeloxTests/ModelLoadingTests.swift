import Foundation
import Testing
@testable import Velox

actor StubLibraryClient: LibraryClient {
    let movie: MovieDetail
    let show: ShowDetail
    let items: [LibraryItem]
    var movieFailuresRemaining: Int
    var showFailuresRemaining: Int
    var libraryFailuresRemaining: Int

    init(
        movie: MovieDetail,
        show: ShowDetail,
        items: [LibraryItem],
        movieFailuresRemaining: Int = 0,
        showFailuresRemaining: Int = 0,
        libraryFailuresRemaining: Int = 0
    ) {
        self.movie = movie
        self.show = show
        self.items = items
        self.movieFailuresRemaining = movieFailuresRemaining
        self.showFailuresRemaining = showFailuresRemaining
        self.libraryFailuresRemaining = libraryFailuresRemaining
    }

    func fetchLibrary() async throws -> [LibraryItem] {
        if libraryFailuresRemaining > 0 {
            libraryFailuresRemaining -= 1
            throw LibraryError.unavailable
        }
        return items
    }

    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail {
        if movieFailuresRemaining > 0 {
            movieFailuresRemaining -= 1
            throw LibraryError.unavailable
        }
        return movie
    }

    func fetchShowDetail(id: UInt64) async throws -> ShowDetail {
        if showFailuresRemaining > 0 {
            showFailuresRemaining -= 1
            throw LibraryError.unavailable
        }
        return show
    }

    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail {
        movie
    }

    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail {
        show
    }
}

private let testMovie = MovieDetail(
    movie: Movie(id: 1, title: "测试影片", originalTitle: "TEST FILM", year: 2025, overview: nil, runtimeMs: 7_122_000, rating: nil, genres: ["悬疑"]),
    versions: [],
    people: [],
    progress: nil,
    backdropImage: nil,
    posterImage: nil,
    titleLogoImage: nil,
    audioSummaryKey: nil,
    subtitleSummaryKey: nil
)

private let testShow = ShowDetail(
    show: Show(id: 2, title: "测试剧集", originalTitle: "TEST SHOW", year: 2026, overview: nil, rating: nil, genres: ["悬疑"]),
    seasons: [],
    people: [],
    backdropImage: nil,
    posterImage: nil,
    titleLogoImage: nil
)

private let testItem = LibraryItem(
    mediaType: .movie,
    id: 1,
    title: "测试影片",
    originalTitle: "TEST FILM",
    year: 2025,
    watched: false,
    available: true,
    posterImage: nil
)

@Suite("Library model loading")
struct ModelLoadingTests {
    @Test func movieLoadsSuccessfully() async {
        let client = StubLibraryClient(movie: testMovie, show: testShow, items: [testItem])
        let model = MovieDetailModel(client: client, movieId: 1)
        await model.loadIfNeeded()
        let loaded = model.state
        if case .loaded(let detail) = loaded {
            #expect(detail.movie.title == "测试影片")
        } else {
            Issue.record("Expected loaded state")
        }
    }

    @Test func movieFailureRetriesToSuccess() async {
        let client = StubLibraryClient(movie: testMovie, show: testShow, items: [testItem], movieFailuresRemaining: 1)
        let model = MovieDetailModel(client: client, movieId: 1)
        await model.loadIfNeeded()
        let first = model.state
        if case .failed = first {
            // Expected first failure.
        } else {
            Issue.record("Expected failed state on first load")
        }
        await model.retry()
        let second = model.state
        if case .loaded(let detail) = second {
            #expect(detail.movie.id == 1)
        } else {
            Issue.record("Expected loaded state after retry")
        }
    }

    @Test func showFailureRetriesToSuccess() async {
        let client = StubLibraryClient(movie: testMovie, show: testShow, items: [testItem], showFailuresRemaining: 1)
        let model = ShowDetailModel(client: client, showId: 2)
        await model.loadIfNeeded()
        if case .failed = model.state {
            // Expected first failure.
        } else {
            Issue.record("Expected failed state on first load")
        }
        await model.retry()
        if case .loaded(let detail) = model.state {
            #expect(detail.show.title == "测试剧集")
        } else {
            Issue.record("Expected loaded state after retry")
        }
    }

    @Test func cancellingWaiterStillCompletesLoad() async {
        let client = SlowStubLibraryClient(movie: testMovie, show: testShow, items: [testItem], delayNanoseconds: 150_000_000)
        let model = MovieDetailModel(client: client, movieId: 1)
        let waiter = Task { await model.loadIfNeeded() }
        try? await Task.sleep(for: .milliseconds(20))
        waiter.cancel()
        await model.loadIfNeeded()
        if case .loaded(let detail) = model.state {
            #expect(detail.movie.id == 1)
        } else {
            Issue.record("Expected in-flight load to finish after waiter cancellation")
        }
    }

    @Test func simultaneousLoadsRequestOnce() async {
        let client = SlowStubLibraryClient(movie: testMovie, show: testShow, items: [testItem], delayNanoseconds: 80_000_000)
        let model = MovieDetailModel(client: client, movieId: 1)
        async let first: Void = model.loadIfNeeded()
        async let second: Void = model.loadIfNeeded()
        _ = await (first, second)
        let count = await client.movieFetchCount
        #expect(count == 1)
        if case .loaded(let detail) = model.state {
            #expect(detail.movie.id == 1)
        } else {
            Issue.record("Expected loaded state")
        }
    }

    @Test func failureThenLoadIfNeededRetriesSuccessfully() async {
        let client = StubLibraryClient(movie: testMovie, show: testShow, items: [testItem], movieFailuresRemaining: 1)
        let model = MovieDetailModel(client: client, movieId: 1)
        await model.loadIfNeeded()
        if case .failed = model.state {
            // expected
        } else {
            Issue.record("Expected failed state")
        }
        await model.loadIfNeeded()
        if case .loaded(let detail) = model.state {
            #expect(detail.movie.id == 1)
        } else {
            Issue.record("Expected retry to load")
        }
    }

    @Test func libraryFailureRetriesToSuccess() async {
        let client = StubLibraryClient(movie: testMovie, show: testShow, items: [testItem], libraryFailuresRemaining: 1)
        let model = LibraryModel(client: client)
        await model.loadIfNeeded()
        if case .failed = model.state {
            // Expected first failure.
        } else {
            Issue.record("Expected failed state on first load")
        }
        await model.retry()
        if case .loaded(let items) = model.state {
            #expect(items.count == 1)
            #expect(items.first?.title == "测试影片")
        } else {
            Issue.record("Expected loaded state after retry")
        }
    }
}


actor SlowStubLibraryClient: LibraryClient {
    let movie: MovieDetail
    let show: ShowDetail
    let items: [LibraryItem]
    let delayNanoseconds: UInt64
    private(set) var movieFetchCount = 0

    init(movie: MovieDetail, show: ShowDetail, items: [LibraryItem], delayNanoseconds: UInt64) {
        self.movie = movie
        self.show = show
        self.items = items
        self.delayNanoseconds = delayNanoseconds
    }

    func fetchLibrary() async throws -> [LibraryItem] {
        try await Task.sleep(nanoseconds: delayNanoseconds)
        return items
    }

    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail {
        movieFetchCount += 1
        try await Task.sleep(nanoseconds: delayNanoseconds)
        return movie
    }

    func fetchShowDetail(id: UInt64) async throws -> ShowDetail {
        try await Task.sleep(nanoseconds: delayNanoseconds)
        return show
    }

    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail { movie }
    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail { show }
}

@Suite("Sample library client logic")
struct SampleClientLogicTests {
    /// The page reads again after a write, which must not undo it.
    @Test func sampleMarkOutlivesTheNextRead() async throws {
        let client = SampleLibraryClient(scenario: SampleScenario(caseName: "unwatched", behavior: .normal))
        let id = SampleData.routeID
        _ = try await client.setMovieWatched(id: id, watched: true)
        #expect(try await client.fetchMovieDetail(id: id).progress?.watched == true)
        _ = try await client.setMovieWatched(id: id, watched: false)
        #expect(try await client.fetchMovieDetail(id: id).progress == nil)
    }

    @Test func movieMarkWatchedRoundTrip() async throws {
        let client = SampleLibraryClient(scenario: SampleScenario(caseName: "default", behavior: .normal))
        let original = try await client.fetchMovieDetail(id: SampleData.fogID)
        let watched = try await client.setMovieWatched(id: SampleData.fogID, watched: true)
        #expect(watched.progress?.isEffectivelyWatched == true)
        #expect(watched.progress?.positionMs == watched.movie.runtimeMs)
        let unwatched = try await client.setMovieWatched(id: SampleData.fogID, watched: false)
        #expect(unwatched.progress == nil)
        #expect(unwatched.versions.allSatisfy { ($0.resumePositionMs ?? 0) == 0 })
        #expect(original.movie.id == SampleData.fogID)
    }

    @Test func showMarkWatchedUpdatesNextUpAndEpisodes() async throws {
        let client = SampleLibraryClient(scenario: SampleScenario(caseName: "default", behavior: .normal))
        let original = try await client.fetchShowDetail(id: SampleData.signalShowID)
        #expect(original.nextUp?.episodeNumber == 4)
        #expect(original.nextUp?.inProgress == true)
        #expect(original.nextUp?.seasonNumber == 1)

        let watched = try await client.setShowWatched(id: SampleData.signalShowID, watched: true)
        #expect(watched.nextUp == nil)
        #expect(watched.seasons.flatMap(\.episodes).allSatisfy { $0.progress?.isEffectivelyWatched == true })

        let reset = try await client.setShowWatched(id: SampleData.signalShowID, watched: false)
        #expect(reset.nextUp?.episodeNumber == 1)
        #expect(reset.seasons.flatMap(\.episodes).allSatisfy { $0.progress == nil })
    }

    @Test func qualitiesOnlyIncludeTranscodesForMediaServer() async throws {
        let client = SampleLibraryClient(scenario: SampleScenario(caseName: "default", behavior: .normal))
        let fog = try await client.fetchMovieDetail(id: SampleData.fogID)
        let server = try #require(fog.versions.first(where: { $0.sourceName.contains("Jellyfin") }))
        let nas = try #require(fog.versions.first(where: { $0.sourceName.contains("NAS") }))
        #expect(server.qualities.count == 4)
        #expect(server.qualities.first?.id == "original")
        #expect(server.qualities.contains(where: { $0.id == "1080p" && $0.bitrateMbps == 12 }))
        #expect(nas.qualities.count == 1)
        #expect(nas.qualities.first?.id == "original")
        #expect(fog.progress?.fileId == 1001)
        #expect(nas.resumePositionMs == 1_200_000)
    }

    @Test func nextUpAcrossSeasons() {
        let e1 = EpisodeWithProgress(
            episode: Episode(id: 1, showId: 9, seasonId: 10, seasonNumber: 1, episodeNumber: 1, title: "一", originalTitle: nil, overview: nil, runtimeMs: 1000, rating: nil),
            progress: PlaybackProgress(positionMs: 1000, durationMs: 1000, watched: true, fileId: 11, updatedAtEpochSec: 10),
            available: true, fileId: 11, stillImage: nil, file: nil
        )
        let e2 = EpisodeWithProgress(
            episode: Episode(id: 2, showId: 9, seasonId: 20, seasonNumber: 2, episodeNumber: 1, title: "二", originalTitle: nil, overview: nil, runtimeMs: 1000, rating: nil),
            progress: nil, available: false, fileId: 22, stillImage: nil, file: nil
        )
        let show = ShowDetail(
            show: Show(id: 9, title: "剧", originalTitle: nil, year: nil, overview: nil, rating: nil, genres: []),
            seasons: [
                SeasonDetail(season: Season(id: 10, showId: 9, seasonNumber: 1, title: nil, overview: nil), episodes: [e1]),
                SeasonDetail(season: Season(id: 20, showId: 9, seasonNumber: 2, title: nil, overview: nil), episodes: [e2])
            ],
            people: [], nextUp: nil, backdropImage: nil, posterImage: nil, titleLogoImage: nil
        )
        let next = SampleData.recomputingNextUp(show).nextUp
        #expect(next?.seasonNumber == 2)
        #expect(next?.episodeNumber == 1)
        #expect(next?.available == false)
        #expect(next?.fileId == 22)
    }

    @Test func continueWatchingUsesRealFileId() throws {
        let item = try #require(SampleData.continueWatching)
        #expect(item.fileId == 1001)
    }
}
