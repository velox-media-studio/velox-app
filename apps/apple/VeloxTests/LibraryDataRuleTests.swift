import Foundation
import Testing
@testable import Velox

private let english = Locale(identifier: "en")
private let chinese = Locale(identifier: "zh-Hans")

private func audio(_ language: String?, _ channels: UInt32? = nil, title: String? = nil,
                   codec: String? = nil, profile: String? = nil) -> MediaTrack {
    MediaTrack(kind: .audio, language: language, title: title, codec: codec, profile: profile,
               channels: channels)
}

private func subtitle(_ language: String?, title: String? = nil) -> MediaTrack {
    MediaTrack(kind: .subtitle, language: language, title: title)
}

private actor Gauge {
    private(set) var running = 0
    private(set) var peak = 0
    private(set) var done = 0

    func enter() {
        running += 1
        peak = max(peak, running)
    }

    func leave() {
        running -= 1
        done += 1
    }
}

@Suite struct LibraryDataRuleTests {
    @Test func aShowAsksForTheOpenedSeasonFirstAndOnlyForWhatIsMissing() {
        func season(_ id: UInt64, _ files: [UInt64], read: Set<UInt64> = []) -> SeasonDetail {
            SeasonDetail(
                season: Season(id: id, showId: 1, seasonNumber: UInt32(id), title: nil, overview: nil),
                episodes: files.map { file in
                    EpisodeWithProgress(
                        episode: Episode(
                            id: file, showId: 1, seasonId: id, seasonNumber: UInt32(id),
                            episodeNumber: UInt32(file % 1000), title: "Episode"),
                        progress: nil, available: true, fileId: file,
                        resolution: read.contains(file) ? .fullHd1080 : nil,
                        durationMs: read.contains(file) ? 1000 : nil)
                })
        }
        var show = ShowDetail(
            show: Show(id: 1, title: "Show", genres: []),
            seasons: [season(1, [11, 12]), season(2, [21, 22, 23], read: [22])], people: [])
        #expect(show.filesLackingMediaInfo == [11, 12, 21, 23])
        show.nextUp = NextUp(
            seasonId: 2, episodeId: 21, seasonNumber: 2, episodeNumber: 1, fileId: 21,
            startMs: 0, inProgress: false, available: true)
        #expect(show.filesLackingMediaInfo == [21, 23, 11, 12])
        show.seasons = [season(1, Array(1000..<1300)), season(2, [21])]
        #expect(show.filesLackingMediaInfo.count == 200)
        #expect(show.filesLackingMediaInfo.first == 21)
    }

    @Test func audioLineNamesLanguagesOnceWithTheirBestTrack() {
        let tracks = [
            audio("en", 6, codec: "ac3"), audio("eng", 8, codec: "truehd", profile: "Dolby Atmos"),
            audio("zh", 6), subtitle("fr"),
        ]
        #expect(TrackSummary.audio(tracks, locale: chinese) == "英语 Atmos 7.1、国语 5.1")
        #expect(TrackSummary.audio(tracks, locale: english) == "English Atmos 7.1, Mandarin 5.1")
        #expect(TrackSummary.audio([subtitle("en")], locale: english) == nil)
    }

    @Test func atmosOfTheFileGoesToTheWidestDolbyTrack() {
        let tracks = [audio("ja", 2, codec: "aac"), audio("en", 6, codec: "eac3")]
        #expect(TrackSummary.audio(tracks, fileHasAtmos: true, locale: english)
            == "Japanese Stereo, English Atmos 5.1")
        #expect(TrackSummary.audio(tracks, locale: english) == "Japanese Stereo, English 5.1")
    }

    @Test func missingLanguagesUseTheTitleOrSayUnknown() {
        #expect(TrackSummary.audio([audio(nil, title: "Commentary")], locale: chinese) == "Commentary")
        #expect(TrackSummary.audio([audio(nil)], locale: chinese) == "未知语言")
        #expect(TrackSummary.audio([audio("und")], locale: english) == "Unknown language")
    }

    @Test func moreThanThreeLanguagesAreCounted() {
        let tracks = ["en", "ja", "fr", "de", "ko"].map { audio($0) }
        #expect(TrackSummary.audio(tracks, locale: chinese) == "英语、日语、法语 等 5 种")
        #expect(TrackSummary.audio(tracks, locale: english)
            == "English, Japanese, French and more (5 in all)")
        #expect(TrackSummary.audio(Array(tracks.prefix(3)), locale: chinese) == "英语、日语、法语")
    }

    @Test func subtitlesTellTheTwoWrittenFormsApart() {
        let tracks = [
            subtitle("zh", title: "简体"), subtitle("zh-Hans"), subtitle("chi", title: "繁體 CHT"),
            subtitle("zh-TW"), subtitle("en"), subtitle("en"),
        ]
        #expect(TrackSummary.subtitles(tracks, locale: chinese) == "简体中文、繁体中文、英文")
        #expect(TrackSummary.subtitles([subtitle("zh")], locale: english) == "Chinese")
        #expect(TrackSummary.subtitles([subtitle("zh-Hans-TW")], locale: chinese) == "简体中文")
        #expect(TrackSummary.subtitles([subtitle("zh-Hant-CN")], locale: chinese) == "繁体中文")
        #expect(TrackSummary.subtitles([audio("en")], locale: english) == nil)
    }

    @Test func playTitlesNameTheEpisode() {
        let episode = PlayTitle.episode(show: "Harbor Lights", season: 1, episode: 5)
        #expect(episode.text(fileName: "a.mkv", locale: chinese) == "Harbor Lights 第 1 季第 5 集")
        #expect(episode.text(fileName: "a.mkv", locale: english) == "Harbor Lights Season 1 Episode 5")
        let special = PlayTitle.episode(show: "Harbor Lights", season: 0, episode: 2)
        #expect(special.text(fileName: "a.mkv", locale: chinese) == "Harbor Lights 特别篇第 2 集")
        #expect(PlayTitle.movie("Amber Lantern").text(fileName: "a.mkv", locale: english) == "Amber Lantern")
        let part = PlayTitle.movie("Amber Lantern", part: 2)
        #expect(part.text(fileName: "a.mkv", locale: chinese) == "Amber Lantern 第 2 段")
        #expect(part.text(fileName: "a.mkv", locale: english) == "Amber Lantern Part 2")
        let both = PlayTitle.episode(show: "Harbor Lights", season: 1, episode: 5, end: 6)
        #expect(both.text(fileName: "a.mkv", locale: chinese) == "Harbor Lights 第 1 季第 5–6 集")
        #expect(PlayTitle.file.text(fileName: "a.mkv", locale: english) == "a.mkv")
    }

    @Test func aContinueItemWithOnlyAFileIsCalledByItsName() {
        let file = LibraryFile(
            id: 1, sourceId: 1, locator: "folder/clip one.mkv", metadata: FileMetadata(sizeBytes: 1))
        let item = ContinueItem(
            file: file, fileId: 1, available: true, positionMs: 1, durationMs: 2,
            lastActivityAtEpochSec: 0,
            action: PlayAction(kind: .resume, fileId: 1, startMs: 1, available: true))
        #expect(item.title == "clip one.mkv")
    }

    @Test func workRunsAtMostFourAtATime() async {
        let gauge = Gauge()
        await forEachConcurrently(Array(0..<12), limit: 4) { _ in
            await gauge.enter()
            try? await Task.sleep(for: .milliseconds(20))
            await gauge.leave()
        }
        #expect(await gauge.peak == 4)
        #expect(await gauge.done == 12)
    }

    @Test func cancellingStartsNoMoreWork() async {
        let gauge = Gauge()
        let work = Task {
            await forEachConcurrently(Array(0..<12), limit: 4) { _ in
                await gauge.enter()
                try? await Task.sleep(for: .seconds(30))
                await gauge.leave()
            }
        }
        while await gauge.running < 4 { await Task.yield() }
        work.cancel()
        await work.value
        #expect(await gauge.done == 4)
    }
}

@Test func animationIsOfferedOnlyWhenThereIsSomeOrItIsChosen() {
    var overview = LibraryOverview(hasSources: true)
    #expect(overview.filterCategories(selected: .all) == [.all, .movie, .show])
    #expect(overview.filterCategories(selected: .animation) == WallCategory.allCases)
    overview.animationCount = 1
    #expect(overview.filterCategories(selected: .all) == WallCategory.allCases)
}
