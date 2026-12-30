import Foundation
import Testing
@testable import Velox

@Suite("Velox formatting")
struct FormattingTests {
    private let zh = Locale(identifier: "zh-Hans")
    private let en = Locale(identifier: "en")

    @Test func clockFormatsHoursAndMinutes() {
        #expect(VeloxFormat.clock(seconds: 4360) == "1:12:40")
        #expect(VeloxFormat.clock(seconds: 754) == "12:34")
        #expect(VeloxFormat.clock(milliseconds: 4_360_000) == "1:12:40")
    }

    @Test func durationTextChineseAndEnglish() {
        #expect(VeloxFormat.durationText(seconds: 7122, locale: zh) == "1 小时 59 分")
        #expect(VeloxFormat.durationText(seconds: 7122, locale: en) == "1 hr 59 min")
        #expect(VeloxFormat.durationText(seconds: 3000, locale: zh) == "50 分钟")
        #expect(VeloxFormat.durationText(seconds: 3000, locale: en) == "50 min")
        #expect(VeloxFormat.durationText(seconds: 20, locale: zh) == "1 分钟")
        #expect(VeloxFormat.durationText(seconds: 90, locale: zh) == "2 分钟")
        #expect(VeloxFormat.durationText(seconds: 29 * 60 + 29, locale: zh) == "29 分钟")
        #expect(VeloxFormat.durationText(seconds: 29 * 60 + 31, locale: zh) == "30 分钟")
    }

    @Test func remainingTextChineseAndEnglish() {
        #expect(VeloxFormat.remainingText(seconds: 2760, locale: zh) == "还剩 46 分钟")
        #expect(VeloxFormat.remainingText(seconds: 2760, locale: en) == "46 min left")
        #expect(VeloxFormat.remainingText(seconds: 3720, locale: zh) == "还剩 1 小时 2 分")
        #expect(VeloxFormat.remainingText(seconds: 3720, locale: en) == "1 hr 2 min left")
        #expect(VeloxFormat.remainingText(seconds: 30, locale: zh) == "还剩 30 秒")
        #expect(VeloxFormat.remainingText(seconds: 30, locale: en) == "30 sec left")
        #expect(VeloxFormat.remainingText(seconds: 60, locale: zh) == "还剩 1 分钟")
        #expect(VeloxFormat.remainingText(seconds: 61, locale: zh) == "还剩 2 分钟")
        #expect(VeloxFormat.remainingText(seconds: 4860, locale: zh) == "还剩 1 小时 21 分")
        #expect(VeloxFormat.remainingText(seconds: 4861, locale: zh) == "还剩 1 小时 22 分")
    }

    @Test func fileSizeChineseAndEnglish() {
        #expect(VeloxFormat.fileSize(bytes: 62_400_000_000, locale: zh) == "62.4 GB")
        #expect(VeloxFormat.fileSize(bytes: 62_400_000_000, locale: en) == "62.4 GB")
        #expect(VeloxFormat.fileSize(bytes: 9_800_000_000, locale: zh) == "9.8 GB")
        #expect(VeloxFormat.fileSize(bytes: 812_000_000, locale: en) == "812 MB")
        #expect(VeloxFormat.fileSize(bytes: 62_000_000_000, locale: zh) == "62 GB")
        #expect(VeloxFormat.fileSize(bytes: 1_050_000, locale: zh) == "1.1 MB")
        #expect(VeloxFormat.fileSize(bytes: 1_000_000, locale: zh) == "1 MB")
    }

    @Test func episodeAndSeasonNumbersChineseAndEnglish() {
        #expect(VeloxFormat.episodeNumber(4, locale: zh) == "第 4 集")
        #expect(VeloxFormat.episodeNumber(4, locale: en) == "Episode 4")
        #expect(VeloxFormat.seasonNumber(1, locale: zh) == "第 1 季")
        #expect(VeloxFormat.seasonNumber(1, locale: en) == "Season 1")
        #expect(VeloxFormat.seasonCount(1, locale: zh) == "1 季")
        #expect(VeloxFormat.seasonCount(1, locale: en) == "1 Season")
        #expect(VeloxFormat.seasonCount(2, locale: zh) == "2 季")
        #expect(VeloxFormat.seasonCount(2, locale: en) == "2 Seasons")
        #expect(VeloxFormat.episodeTitle(number: 3, title: "静默", locale: zh) == "3. 静默")
        #expect(VeloxFormat.playEpisode(4, locale: zh) == "播放第 4 集")
        #expect(VeloxFormat.resumeEpisode(4, locale: zh) == "接着放第 4 集")
        #expect(VeloxFormat.seasonEpisode(season: 2, episode: 1, locale: zh) == "第 2 季第 1 集")
        #expect(VeloxFormat.replayEpisode(1, locale: zh) == "重看第 1 集")
    }

    @Test func channelLabels() {
        #expect(VeloxSpec.channelLabel(1, locale: zh) == "单声道")
        #expect(VeloxSpec.channelLabel(2, locale: zh) == "立体声")
        #expect(VeloxSpec.channelLabel(6, locale: zh) == "5.1")
        #expect(VeloxSpec.channelLabel(7, locale: zh) == "6.1")
        #expect(VeloxSpec.channelLabel(8, locale: zh) == "7.1")
        #expect(VeloxSpec.channelLabel(3, locale: zh) == "3 声道")
        #expect(VeloxSpec.channelLabel(0, locale: zh) == nil)
        #expect(VeloxSpec.channelLabel(nil, locale: zh) == nil)
    }

    @Test func resolutionLabels() {
        #expect(VeloxSpec.resolutionLabel(width: 3840, height: 1600) == "4K")
        #expect(VeloxSpec.resolutionLabel(width: 3840, height: 2160) == "4K")
        #expect(VeloxSpec.resolutionLabel(width: 2560, height: 1440) == "1440p")
        #expect(VeloxSpec.resolutionLabel(width: 1920, height: 800) == "1080p")
        #expect(VeloxSpec.resolutionLabel(width: 1280, height: 720) == "720p")
        #expect(VeloxSpec.resolutionLabel(width: 854, height: 480) == "SD")
        #expect(VeloxSpec.resolutionLabel(width: 640, height: 360) == "SD")
        #expect(VeloxSpec.resolutionLabel(width: nil, height: 1080) == nil)
        #expect(VeloxSpec.resolutionLabel(width: 1920, height: nil) == nil)
        #expect(VeloxSpec.resolutionLabel(width: 0, height: 0) == nil)
    }

    @Test func hdrLabels() {
        #expect(VeloxSpec.hdrLabel(.dolbyVision, locale: zh) == "杜比视界")
        #expect(VeloxSpec.hdrLabel(.hdr10, locale: zh) == "HDR10")
        #expect(VeloxSpec.hdrLabel(.hdr10Plus, locale: zh) == "HDR10+")
        #expect(VeloxSpec.hdrLabel(.hlg, locale: zh) == "HLG")
        #expect(VeloxSpec.hdrLabel(.sdr, locale: zh) == nil)
    }

    @Test func specLabelsTable() {
        let metadata = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 3840, height: 1600, videoCodec: "hevc", hdrFormat: .hdr10Plus, audioCodec: "atmos", audioChannels: 8)
        #expect(VeloxSpec.specLabels(for: metadata, locale: zh) == ["4K", "HDR10+", "全景声"])
        let hd = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 2560, height: 1440, videoCodec: "hevc", hdrFormat: .hlg, audioCodec: "ac3", audioChannels: 6)
        #expect(VeloxSpec.specLabels(for: hd, locale: zh) == ["1440p", "HLG", "5.1"])
        let missing = FileMetadata(sizeBytes: 10, durationMs: 1000, width: nil, height: nil, videoCodec: nil, hdrFormat: nil, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.specLabels(for: missing, locale: zh).isEmpty)
    }

    @Test func versionTitleTable() {
        let dv = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 3840, height: 2160, videoCodec: "hevc", hdrFormat: .dolbyVision, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.versionTitle(for: dv, fileName: "fog-2160p.mkv", locale: zh) == "4K 杜比视界")
        #expect(VeloxSpec.versionTitle(for: dv, fileName: "fog-2160p.mkv", locale: en) == "4K Dolby Vision")
        let hd = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 1920, height: 1080, videoCodec: "hevc", hdrFormat: .sdr, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.versionTitle(for: hd, fileName: "fog-1080p.mkv", locale: zh) == "1080p")
        let hlg = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 2560, height: 1440, videoCodec: "hevc", hdrFormat: .hlg, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.versionTitle(for: hlg, fileName: "fog-1440p.mkv", locale: zh) == "1440p HLG")
        let missing = FileMetadata(sizeBytes: 10, durationMs: 1000, width: nil, height: nil, videoCodec: nil, hdrFormat: nil, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.versionTitle(for: missing, fileName: "fog-mystery.mkv", locale: zh) == "fog-mystery.mkv")
        #expect(VeloxSpec.versionTitle(for: missing, fileName: "fog-mystery.mkv", locale: zh) != "SD")
        let sd = FileMetadata(sizeBytes: 10, durationMs: 1000, width: 854, height: 480, videoCodec: "h264", hdrFormat: .sdr, audioCodec: nil, audioChannels: nil)
        #expect(VeloxSpec.versionTitle(for: sd, fileName: "old.mkv", locale: zh) == "SD")
    }

    @Test func seasonDisplayNameTable() {
        #expect(VeloxFormat.seasonDisplayName(number: 0, title: nil, locale: zh) == "特别篇")
        #expect(VeloxFormat.seasonDisplayName(number: 0, title: nil, locale: en) == "Specials")
        #expect(VeloxFormat.seasonDisplayName(number: 0, title: "花絮集", locale: zh) == "花絮集")
        #expect(VeloxFormat.seasonDisplayName(number: 2, title: "回响", locale: zh) == "回响")
        #expect(VeloxFormat.seasonDisplayName(number: 2, title: nil, locale: zh) == "第 2 季")
        #expect(VeloxFormat.resumeSeasonEpisode(season: 2, episode: 3, locale: zh) == "接着放第 2 季第 3 集")
    }

    @Test func playbackRuleTable() {
        struct Row {
            let position: UInt64?
            let duration: UInt64
            let watched: Bool
            let inProgress: Bool
            let action: PlaybackRule.Action
        }
        let rows: [Row] = [
            Row(position: nil, duration: 7_122_000, watched: false, inProgress: false, action: .play),
            Row(position: 59_999, duration: 7_122_000, watched: false, inProgress: false, action: .play),
            Row(position: 60_000, duration: 7_122_000, watched: false, inProgress: true, action: .resume(60_000)),
            Row(position: 4_360_000, duration: 7_122_000, watched: false, inProgress: true, action: .resume(4_360_000)),
            Row(position: 4_360_000, duration: 7_122_000, watched: true, inProgress: true, action: .resume(4_360_000)),
            Row(position: 6_409_800, duration: 7_122_000, watched: false, inProgress: false, action: .play),
            Row(position: 7_122_000, duration: 7_122_000, watched: true, inProgress: false, action: .replay),
            Row(position: 7_122_000, duration: 7_122_000, watched: false, inProgress: false, action: .play),
            Row(position: nil, duration: 7_122_000, watched: true, inProgress: false, action: .replay)
        ]
        for row in rows {
            #expect(PlaybackRule.isInProgress(positionMs: row.position ?? 0, durationMs: row.duration) == row.inProgress)
            #expect(PlaybackRule.action(resumePositionMs: row.position, durationMs: row.duration, watched: row.watched) == row.action)
        }
        #expect(!PlaybackRule.isFinished(PlaybackProgress(positionMs: 4_360_000, durationMs: 7_122_000, watched: true)))
        #expect(PlaybackRule.isFinished(PlaybackProgress(positionMs: 7_122_000, durationMs: 7_122_000, watched: true)))
    }

    @Test func bitrateFormatting() {
        #expect(MovieDetailLoadedView.bitrateText(62.4) == "62")
        #expect(MovieDetailLoadedView.bitrateText(12) == "12")
        #expect(MovieDetailLoadedView.bitrateText(9.8) == "9.8")
        #expect(MovieDetailLoadedView.bitrateText(1.5) == "1.5")
        #expect(MovieDetailLoadedView.bitrateText(0) == "—")
    }

    @Test func castDeduplicatesAndFilters() {
        let credits = [
            Credit(person: Person(id: 1, name: "甲"), role: "cast", department: nil, character: "A", order: 1),
            Credit(person: Person(id: 2, name: "乙"), role: "director", department: "directing", character: nil, order: 0),
            Credit(person: Person(id: 1, name: "甲"), role: "cast", department: nil, character: "B", order: 2),
            Credit(person: Person(id: 3, name: "丙"), role: "cast", department: nil, character: "C", order: 3)
        ]
        let actors = CastCuration.actors(from: credits, limit: 20)
        #expect(actors.map(\.person.id) == [1, 3])
        let many = (0..<30).map { index in
            Credit(person: Person(id: UInt64(index), name: "演员\(index)"), role: "cast", department: nil, character: nil, order: Int64(index))
        }
        #expect(CastCuration.actors(from: many, limit: 20).count == 20)
    }

    @Test func accessibilityTitleMinimum() {
        #expect(VeloxSpec.heroTitleSize(for: "长夜航线", compact: true, bodySize: 60, scale: 1.2) >= 60 * 1.15)
        #expect(VeloxSpec.heroTitleSize(for: "雾港", compact: true, bodySize: 15, scale: 1) == 85)
        #expect(VeloxSpec.heroTitleSize(for: "长夜航线", compact: false, bodySize: 50, scale: 1) >= 50 * 1.15)
    }

    @Test func versionSelectionPicksBestAvailable() {
        func makeVersion(id: UInt64, width: UInt32, height: UInt32, hdr: HdrFormat, available: Bool) -> MovieVersion {
            MovieVersion(
                file: LibraryFile(id: id, sourceId: 1, locator: "movies/\(id).mkv", metadata: FileMetadata(sizeBytes: 1, durationMs: 1_000, width: width, height: height, videoCodec: "hevc", hdrFormat: hdr, audioCodec: "ac3", audioChannels: 6)),
                sourceName: "源\(id)", sourceAvailable: available, available: available, manualLink: false, resumePositionMs: nil, qualities: []
            )
        }
        let versions = [
            makeVersion(id: 1, width: 3840, height: 2160, hdr: .dolbyVision, available: false),
            makeVersion(id: 2, width: 1920, height: 1080, hdr: .sdr, available: true),
            makeVersion(id: 3, width: 2560, height: 1440, hdr: .sdr, available: true)
        ]
        #expect(VersionSelection.bestAvailable(in: versions)?.file.id == 3)
        #expect(VersionSelection.resolvedVersionId(versions: versions, progressFileId: 1, currentId: 1) == 3)
        #expect(VersionSelection.resolvedVersionId(versions: versions, progressFileId: 1, currentId: 2) == 2)
        #expect(VersionSelection.preferredInitialId(versions: versions, progressFileId: 1) == 3)
        let allOffline = versions.map { v -> MovieVersion in var copy = v; copy.available = false; return copy }
        #expect(VersionSelection.bestAvailable(in: allOffline) == nil)
        #expect(VersionSelection.resolvedVersionId(versions: allOffline, progressFileId: 1, currentId: 2) == 2)
    }

    @Test func macDetailSmallWindowUsesSingleScroll() {
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 680, height: 700))
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 1060, height: 600))
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 580, height: 600))
        #expect(!VeloxMetrics.usesMacDetailSingleScroll(width: 1060, height: 800))
        #expect(!VeloxMetrics.usesMacDetailSingleScroll(width: 900, height: 800))
    }

    @Test func titleSizeTable() {
        #expect(VeloxSpec.titleSize(for: "雾港", compact: true) == 85)
        #expect(VeloxSpec.titleSize(for: "雾港", compact: false) == 95)
        #expect(VeloxSpec.titleSize(for: "雾港长夜", compact: true) == 64)
        #expect(VeloxSpec.titleSize(for: "雾港长夜", compact: false) == 71)
        #expect(VeloxSpec.titleSize(for: "雾港长夜航", compact: true) == 55)
        #expect(VeloxSpec.titleSize(for: "雾港长夜航", compact: false) == 62)
        #expect(VeloxSpec.titleSize(for: "一二三四五六", compact: true) == 47)
        #expect(VeloxSpec.titleSize(for: "一二三四五六", compact: false) == 53)
        #expect(VeloxSpec.titleSize(for: "一二三四五六七八九十十一", compact: true) == 36)
        #expect(VeloxSpec.titleSize(for: "一二三四五六七八九十十一", compact: false) == 44)
        #expect(VeloxSpec.titleSize(for: "FOG", compact: true) == 85) // 3 letters = 1.65 -> 2 units
        #expect(VeloxSpec.titleSize(for: "FOG H", compact: true) == 64) // 5 chars * 0.55 = 2.75 -> 3 units
    }

    @Test func nextUpRules() {
        let runtime: UInt64 = 600_000
        let e1 = showEpisode(id: 1, season: 1, number: 1, watched: true, updated: 10, runtime: runtime)
        let e2 = showEpisode(id: 2, season: 1, number: 2, watched: false, updated: 20, runtime: runtime)
        let e3 = showEpisode(id: 3, season: 1, number: 3, watched: false, updated: nil, runtime: runtime)
        let detail = makeShow([e1, e2, e3])
        #expect(SampleData.recomputingNextUp(detail).nextUp?.episodeNumber == 2)
        #expect(SampleData.recomputingNextUp(detail).nextUp?.inProgress == false)

        let inProgress = showEpisode(id: 4, season: 1, number: 2, watched: false, updated: 30, positionMs: 300_000, runtime: runtime)
        let detail2 = makeShow([e1, inProgress, e3])
        #expect(SampleData.recomputingNextUp(detail2).nextUp?.episodeNumber == 2)
        #expect(SampleData.recomputingNextUp(detail2).nextUp?.inProgress == true)
        #expect(SampleData.recomputingNextUp(detail2).nextUp?.startMs == 300_000)

        // Latest record is neither finished nor resume-worthy: stay on it.
        let barelyStarted = showEpisode(id: 5, season: 1, number: 2, watched: false, updated: 40, positionMs: 1_000, runtime: runtime)
        let detailBarely = makeShow([e1, barelyStarted, e3])
        #expect(SampleData.recomputingNextUp(detailBarely).nextUp?.episodeNumber == 2)
        #expect(SampleData.recomputingNextUp(detailBarely).nextUp?.inProgress == false)

        // Specials are skipped when regular episodes exist.
        let special = showEpisode(id: 50, season: 0, number: 1, watched: false, updated: 50, runtime: runtime)
        let showWithSpecial = makeShow([special], seasonNumber: 0)
        let mixed = mergedShow([[special], [e1, e2, e3]])
        #expect(SampleData.recomputingNextUp(mixed).nextUp?.seasonNumber == 1)
        #expect(SampleData.recomputingNextUp(mixed).nextUp?.episodeNumber == 2)

        // Only specials: specials are eligible.
        #expect(SampleData.recomputingNextUp(showWithSpecial).nextUp?.seasonNumber == 0)
        #expect(SampleData.recomputingNextUp(showWithSpecial).nextUp?.episodeNumber == 1)

        // No progress records but manual watched flags: first unwatched.
        let manualWatched = showEpisode(id: 70, season: 1, number: 1, watched: true, updated: nil, runtime: runtime)
        let manualUnwatched = showEpisode(id: 71, season: 1, number: 2, watched: false, updated: nil, runtime: runtime)
        let manual = makeShow([manualWatched, manualUnwatched])
        #expect(SampleData.recomputingNextUp(manual).nextUp?.episodeNumber == 2)
        #expect(SampleData.recomputingNextUp(manual).nextUp?.inProgress == false)

        let allWatched = makeShow([
            showEpisode(id: 11, season: 1, number: 1, watched: true, updated: 1, runtime: runtime),
            showEpisode(id: 12, season: 1, number: 2, watched: true, updated: 2, runtime: runtime)
        ])
        #expect(SampleData.recomputingNextUp(allWatched).nextUp == nil)

        let none = makeShow([showEpisode(id: 21, season: 1, number: 1, watched: false, updated: nil, runtime: runtime)])
        #expect(SampleData.recomputingNextUp(none).nextUp?.episodeNumber == 1)
    }

    private func showEpisode(id: UInt64, season: UInt32, number: UInt32, watched: Bool, updated: Int64?, positionMs: UInt64 = 0, runtime: UInt64 = 600_000) -> EpisodeWithProgress {
        let progress: PlaybackProgress?
        if !watched && positionMs == 0 {
            progress = nil
        } else {
            progress = PlaybackProgress(
                positionMs: watched ? runtime : positionMs,
                durationMs: runtime,
                watched: watched,
                fileId: id + 100,
                updatedAtEpochSec: updated
            )
        }
        return EpisodeWithProgress(
            episode: Episode(id: id, showId: 50, seasonId: UInt64(season), seasonNumber: season, episodeNumber: number, title: "E\(number)", originalTitle: nil, overview: nil, runtimeMs: runtime, rating: nil),
            progress: progress,
            available: true,
            fileId: id + 100,
            stillImage: nil,
            file: nil
        )
    }

    private func makeShow(_ episodes: [EpisodeWithProgress], seasonNumber: UInt32 = 1) -> ShowDetail {
        ShowDetail(
            show: Show(id: 50, title: "测试", originalTitle: nil, year: 2025, overview: nil, rating: nil, genres: []),
            seasons: [SeasonDetail(season: Season(id: UInt64(seasonNumber), showId: 50, seasonNumber: seasonNumber, title: nil, overview: nil), episodes: episodes)],
            people: [],
            nextUp: nil,
            backdropImage: nil,
            posterImage: nil,
            titleLogoImage: nil
        )
    }

    private func mergedShow(_ seasons: [[EpisodeWithProgress]]) -> ShowDetail {
        ShowDetail(
            show: Show(id: 50, title: "测试", originalTitle: nil, year: 2025, overview: nil, rating: nil, genres: []),
            seasons: seasons.enumerated().map { index, episodes in
                SeasonDetail(season: Season(id: UInt64(index), showId: 50, seasonNumber: UInt32(index), title: nil, overview: nil), episodes: episodes)
            },
            people: [],
            nextUp: nil,
            backdropImage: nil,
            posterImage: nil,
            titleLogoImage: nil
        )
    }

}
