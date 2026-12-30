import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private let english = Locale(identifier: "en")
private let chinese = Locale(identifier: "zh-Hans")

extension CoreSuite {
    @Suite struct LibraryData {
        @Test(.timeLimit(.minutes(5))) func theWallMatchesTheFiles() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            #if canImport(SQLite3)
            try await fixture.writeProbes()
            #endif
            let browse = fixture.browse
            var items = try await fixture.items()
            #expect(Set(items.keys) == Set(LibraryFixture.addOrder))

            let overview = try await browse.overview()
            #expect(overview.hasSources)
            #expect(overview.allCount == 5)
            #expect(overview.movieCount == 3)
            #expect(overview.showCount == 1)
            #expect(overview.animationCount == 1)
            #expect(overview.years == [2022, 2021, 2020, 2019, 2015].map { YearCount(year: $0, count: 1) })
            #expect(overview.genres.first == GenreCount(genre: "Drama", count: 4))
            #expect(Set(overview.genres.map(\.genre)) == ["Drama", "Comedy", "Animation"])
            #expect(overview.offlineSources.isEmpty)
            #expect(overview.scan == nil)
            #expect(overview.unrecognized == nil)

            func titles(_ query: WallQuery) async throws -> [String] {
                let page = try await browse.page(query, offset: 0, limit: 100)
                #expect(page.total == page.items.count)
                let known = try await fixture.items()
                // Compare identities, not only names.
                #expect(page.items.map(\.key) == page.items.compactMap { known[$0.title]?.key })
                return page.items.map(\.title)
            }
            let amber = "Amber Lantern", brass = "Brass Orchard", cinder = "Cinder Atlas"
            let dapple = "Dapple Station", harbor = "Harbor Lights"

            let sorted: [(WallSort, [String])] = [
                (.addedAt, [cinder, amber, harbor, brass, dapple]),
                (.title, [amber, brass, cinder, dapple, harbor]),
                (.year, [brass, cinder, harbor, amber, dapple]),
                (.rating, [cinder, amber, harbor, dapple, brass]),
            ]
            for (sort, expected) in sorted {
                let direction = sort.defaultDirection
                #expect(try await titles(WallQuery(sort: sort, direction: direction)) == expected)
                #expect(try await titles(WallQuery(sort: sort, direction: direction.reversed)) == expected.reversed())
            }

            _ = try await fixture.services.library.markMovieWatched(
                movieId: try #require(items[brass]).id, watched: true)
            let byTitle = WallQuery(sort: .title, direction: .ascending)
            func filtered(_ change: (inout WallQuery) -> Void) async throws -> [String] {
                var query = byTitle
                change(&query)
                return try await titles(query)
            }
            #expect(try await filtered { $0.category = .movie } == [amber, brass, dapple])
            #expect(try await filtered { $0.category = .show } == [harbor])
            #expect(try await filtered { $0.category = .animation } == [cinder])
            #expect(try await filtered { $0.unwatched = true } == [amber, cinder, dapple, harbor])
            #expect(try await filtered { $0.year = 2021 } == [cinder])
            #expect(try await filtered { $0.genre = "Drama" } == [amber, cinder, dapple, harbor])
            #expect(try await filtered { $0.longUnwatched = true } == [])

            #if canImport(SQLite3)
            #expect(try await filtered { $0.uhd4K = true } == [amber])
            #expect(try await filtered { $0.hdr = true } == [amber])
            #endif

            // Pages line up with each other, and sections with the pages.
            let first = try await browse.page(byTitle, offset: 0, limit: 2)
            let second = try await browse.page(byTitle, offset: 2, limit: 2)
            #expect(first.total == 5)
            #expect((first.items + second.items).map(\.title) == [amber, brass, cinder, dapple])
            #expect(try await browse.sections(byTitle) == ["A", "B", "C", "D", "H"].enumerated().map {
                WallSection(label: .letter($0.element), startIndex: $0.offset)
            })
            #expect(try await browse.sections(WallQuery(sort: .year)).map(\.label)
                == [2022, 2021, 2020, 2019, 2015].map { .year($0) })
            #expect(try await browse.sections(WallQuery(sort: .rating)).map(\.label)
                == [9.0, 8.1, 7.8, 7.2, 6.4].map { .rating($0) })
            let months = try await browse.sections(WallQuery(sort: .addedAt))
            let today = Calendar.current.dateComponents([.year, .month], from: Date())
            #expect(months.first?.startIndex == 0)
            #expect(months.first?.label == .month(year: today.year!, month: today.month!))

            // Every picture is a number the core can turn into a file.
            items = try await fixture.items()
            let poster = try #require(items[amber]?.poster)
            guard case .core(let image) = poster else {
                Issue.record("poster is \(poster)")
                return
            }
            let loaded = try await fixture.services.core.imageRequest(imageId: image, minWidthPx: 100).load()
            #expect(try Data(contentsOf: URL(fileURLWithPath: loaded.path)) == tinyPicture)
            #expect(items.values.allSatisfy { if case .core = $0.poster { true } else { false } })
        }

        #if canImport(SQLite3)
        @Test(.timeLimit(.minutes(5))) func longUnwatchedAndDaylightSaving() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let dapple = try #require(try await fixture.items()["Dapple Station"]).id
            let brass = try #require(try await fixture.items()["Brass Orchard"]).id
            let now = Int64(Date().timeIntervalSince1970)
            try await fixture.setAdded(movie: dapple, epoch: now - 31 * 86_400)
            try await fixture.setAdded(movie: brass, epoch: now - 29 * 86_400)
            var query = WallQuery(sort: .title, direction: .ascending)
            query.longUnwatched = true
            #expect(try await fixture.browse.page(query, offset: 0, limit: 10).items.map(\.title) == ["Dapple Station"])

            // 04:30 UTC on 1 July 2020 is July in New York in summer time
            // (UTC-4) and still June with its winter offset (UTC-5).
            try await fixture.setAdded(movie: dapple, epoch: 1_593_577_800)
            let zone = try #require(TimeZone(identifier: "America/New_York"))
            func oldestMonth(at date: Date) async throws -> WallSectionLabel? {
                let client = CoreLibraryBrowseClient(host: fixture.host, now: { date }, timeZone: { zone })
                return try await client.sections(WallQuery(sort: .addedAt)).last?.label
            }
            #expect(try await oldestMonth(at: Date(timeIntervalSince1970: 1_593_577_800))
                == .month(year: 2020, month: 7))
            #expect(try await oldestMonth(at: Date(timeIntervalSince1970: 1_577_880_000))
                == .month(year: 2020, month: 6))
        }
        #endif

        @Test(.timeLimit(.minutes(5))) func continueWatchingAndDetails() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            #if canImport(SQLite3)
            try await fixture.writeProbes()
            #endif
            let browse = fixture.browse
            let details = fixture.details
            let items = try await fixture.items()
            let amber = try #require(items["Amber Lantern"]).id
            let harbor = try #require(items["Harbor Lights"]).id
            #expect(try await browse.continueWatching(limit: 10).isEmpty)

            var movie = try await details.fetchMovieDetail(id: amber)
            let version = try #require(movie.versions.first)
            #expect(version.fileName == "Amber Lantern.mkv")
            #expect(version.folder == "Amber Lantern")
            #if canImport(SQLite3)
            #expect(version.resolution == .uhd4K)
            #expect(version.file.metadata.hdrFormat == .hdr10)
            #expect(version.durationMs == 6_000_000)
            #endif
            #expect(version.sourceAvailable && version.available)
            #expect(version.part == nil)
            #if canImport(SQLite3)
            #expect(TrackSummary.audio(version.tracks, locale: english) == "English 7.1, Mandarin 5.1")
            #expect(TrackSummary.audio(version.tracks, locale: chinese) == "英语 7.1、国语 5.1")
            #expect(TrackSummary.subtitles(version.tracks, locale: chinese) == "简体中文、英文")
            #endif
            // The pictures beside the file are asked for by number.
            guard case .core(let poster) = movie.posterImage, case .core = movie.backdropImage else {
                Issue.record("no pictures")
                return
            }
            let artwork = CoreArtworkSource(host: fixture.host)
            let path = try await artwork.request(imageId: poster, minWidthPx: 160).load()
            #expect(FileManager.default.fileExists(atPath: path))
            await #expect(throws: ArtworkError.notAvailable) {
                try await artwork.request(imageId: 999_999, minWidthPx: 160).load()
            }

            // Half way through a movie: resume.
            try await fixture.setProgress(file: version.file.id, positionMs: 3_000_000, durationMs: 6_000_000)
            var continuing = try await browse.continueWatching(limit: 10)
            #expect(continuing.map(\.title) == ["Amber Lantern"])
            #expect(continuing.first?.action.kind == .resume)
            #expect(continuing.first?.action.startMs == 3_000_000)
            #expect(continuing.first?.isNextEpisode == false)
            if case .core = continuing.first?.backdrop {} else { Issue.record("no backdrop") }
            movie = try await details.fetchMovieDetail(id: amber)
            #expect(movie.progress?.positionMs == 3_000_000)

            movie = try await details.setMovieWatched(id: amber, watched: true)
            #expect(movie.progress?.watched == true)
            #expect(try await browse.continueWatching(limit: 10).isEmpty)
            movie = try await details.setMovieWatched(id: amber, watched: false)
            #expect(movie.progress?.watched != true)

            // A finished episode offers the next one, across seasons too.
            var show = try await details.fetchShowDetail(id: harbor)
            #expect(show.seasons.map(\.season.seasonNumber) == [1, 2])
            if case .core = show.posterImage {} else { Issue.record("no show poster") }
            #expect(show.seasons.map(\.episodes.count) == [2, 2])
            let pilot = show.seasons[0].episodes[0]
            #expect(pilot.fileName == "Harbor Lights S01E01.mkv")
            #expect(pilot.folder == "Harbor Lights/Season 1")
            #if canImport(SQLite3)
            #expect(pilot.durationMs == 1_800_000)
            #expect(pilot.resolution == .fullHd1080)
            #endif
            #expect(pilot.sourceAvailable && pilot.available)
            #expect(pilot.file?.locator == "Harbor Lights/Season 1/Harbor Lights S01E01.mkv")
            #if canImport(SQLite3)
            #expect(pilot.file?.metadata.hdrFormat == .sdr)
            #expect(pilot.file?.metadata.sizeBytes == 4 * 1024 * 1024)
            #expect(pilot.file?.sourceId == fixture.seriesId)
            // 4 MiB in half an hour.
            #expect(pilot.bitRateBps == 18_641)
            #expect(pilot.tracks.isEmpty)
            let full = try await details.fileDetail(fileId: try #require(pilot.fileId))
            #expect(full.file.locator == pilot.file?.locator)
            #expect(TrackSummary.audio(full.tracks, locale: english) == "English Stereo")
            #endif

            _ = try await fixture.services.library.markEpisodeWatched(episodeId: pilot.episode.id, watched: true)
            continuing = try await browse.continueWatching(limit: 10)
            var next = try #require(continuing.first)
            #expect(next.title == "Harbor Lights")
            #expect(next.isNextEpisode)
            #expect(next.action.kind == .play)
            #expect([next.episode?.seasonNumber, next.episode?.episodeNumber] == [1, 2])
            #expect([next.previousSeasonNumber, next.previousEpisodeNumber] == [1, 1])

            _ = try await fixture.services.library.markEpisodeWatched(
                episodeId: show.seasons[0].episodes[1].episode.id, watched: true)
            next = try #require(try await browse.continueWatching(limit: 10).first)
            #expect([next.episode?.seasonNumber, next.episode?.episodeNumber] == [2, 1])
            #expect([next.previousSeasonNumber, next.previousEpisodeNumber] == [1, 2])
            show = try await details.fetchShowDetail(id: harbor)
            #expect([show.nextUp?.seasonNumber, show.nextUp?.episodeNumber] == [2, 1])
            #expect(show.nextUp?.inProgress == false)

            show = try await details.setShowWatched(id: harbor, watched: true)
            #expect(show.seasons.flatMap(\.episodes).allSatisfy { $0.progress?.watched == true })
            show = try await details.setShowWatched(id: harbor, watched: false)
            #expect(show.seasons.flatMap(\.episodes).allSatisfy { $0.progress?.watched != true })

            // A file outside the library is called by its name.
            let loose = try await fixture.services.library.registerFile(
                sourceId: fixture.filmsId, locator: "loose.mkv")
            try await fixture.setProgress(file: loose, positionMs: 100_000, durationMs: 600_000)
            let file = try #require(try await browse.continueWatching(limit: 10).first)
            #expect(file.movie == nil && file.show == nil)
            #expect(file.title == "loose.mkv")

            await #expect(throws: LibraryError.self) { try await details.fetchMovieDetail(id: 999_999) }
            #expect(try await details.fetchLibrary().count == 5)
        }

        @Test(.timeLimit(.minutes(5))) func playTargetsPointAtTheFiles() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let items = try await fixture.items()
            let show = try await fixture.details.fetchShowDetail(id: try #require(items["Harbor Lights"]).id)
            let episode = show.seasons[1].episodes[0]
            let file = try #require(episode.fileId)
            let title = PlayTitle.episode(show: show.show.title, season: 2, episode: 1)
            let target = try await fixture.details.playTarget(fileId: file, title: title, locale: chinese)
            #expect(target.sourceId == fixture.seriesId)
            #expect(target.fileId == file)
            #expect(target.path == "Harbor Lights/Season 2/Harbor Lights S02E01.mkv")
            #expect(FileManager.default.fileExists(atPath: fixture.series.appendingPathComponent(target.path).path))
            #expect(target.title == "Harbor Lights 第 2 季第 1 集")
            let inEnglish = try await fixture.details.playTarget(fileId: file, title: title, locale: english)
            #expect(inEnglish.title == "Harbor Lights Season 2 Episode 1")
            let plain = try await fixture.details.playTarget(fileId: file, title: .file, locale: english)
            #expect(plain.title == "Harbor Lights S02E01.mkv")
        }

        @Test(.timeLimit(.minutes(5))) func aMovedFolderGoesOfflineAndComesBack() async throws {
            let fixture = try await LibraryFixture.make()
            defer { fixture.remove() }
            let browse = fixture.browse
            let updates = Recorder(browse.updates())
            let amber = try #require(try await fixture.items()["Amber Lantern"]).id
            let away = fixture.sandbox.root.appendingPathComponent("away")
            try FileManager.default.moveItem(at: fixture.films, to: away)
            // Throws, and marks the source offline.
            _ = try? await fixture.services.sources.check(sourceId: fixture.filmsId, cancel: FfiCancel())

            var overview = try await browse.overview()
            #expect(overview.offlineSources == [
                OfflineSource(sourceId: fixture.filmsId, name: "films", affectedCount: 4),
            ])
            #expect(try await fixture.items()["Amber Lantern"]?.available == false)
            #expect(try await fixture.items()["Harbor Lights"]?.available == true)
            let gone = try await fixture.details.fetchMovieDetail(id: amber)
            #expect(gone.versions.map(\.available) == [false])
            #expect(gone.versions.map(\.sourceAvailable) == [false])
            try await eventually("offline notice") { updates.values.contains(.sources) }

            // Still away: the retry returns and changes nothing.
            await browse.retryOffline()
            #expect(try await browse.overview().offlineSources.count == 1)

            try FileManager.default.moveItem(at: away, to: fixture.films)
            await browse.retryOffline()
            overview = try await browse.overview()
            #expect(overview.offlineSources.isEmpty)
            #expect(try await fixture.items()["Amber Lantern"]?.available == true)
            try await eventually("online notice") { updates.values.filter { $0 == .sources }.count == 2 }
        }
    }
}
