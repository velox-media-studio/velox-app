#if DEBUG
import Foundation

nonisolated enum SampleBehavior: Sendable {
    case normal
    case loading
    case failOnce
}

nonisolated struct SampleScenario: Sendable {
    let caseName: String
    let behavior: SampleBehavior
}

actor SampleLibraryClient: LibraryClient {
    let scenario: SampleScenario
    private var movies: [UInt64: MovieDetail]
    private var shows: [UInt64: ShowDetail]
    private let items: [LibraryItem]
    private var failureStartedAt: Date?
    /// Titles marked here. The case dresses a title up only until then, or
    /// reading it again would take the mark back off.
    private var markedMovies: Set<UInt64> = []
    private var markedShows: Set<UInt64> = []

    init(scenario: SampleScenario) {
        self.scenario = scenario
        self.movies = SampleData.movieDetails
        self.shows = SampleData.showDetails
        self.items = SampleData.libraryItems
    }

    func fetchLibrary() async throws -> [LibraryItem] {
        if scenario.behavior == .loading {
            try await Task.sleep(for: .seconds(3600))
        }
        try failIfNeeded()
        return items
    }

    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail {
        if scenario.behavior == .loading {
            try await Task.sleep(for: .seconds(3600))
        }
        try failIfNeeded()
        guard let base = movies[id] else { throw LibraryError.notFound }
        return markedMovies.contains(id) ? base : SampleData.applyCase(scenario.caseName, to: base)
    }

    func fetchShowDetail(id: UInt64) async throws -> ShowDetail {
        if scenario.behavior == .loading {
            try await Task.sleep(for: .seconds(3600))
        }
        try failIfNeeded()
        guard let base = shows[id] else { throw LibraryError.notFound }
        return markedShows.contains(id) ? base : SampleData.applySeriesCase(scenario.caseName, to: base)
    }

    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail {
        guard let base = movies[id] else { throw LibraryError.notFound }
        var updated = markedMovies.contains(id) ? base : SampleData.applyCase(scenario.caseName, to: base)
        if watched {
            let duration = updated.movie.runtimeMs ?? updated.progress?.durationMs ?? 0
            let fileId = updated.progress?.fileId ?? updated.versions.first(where: \.available)?.file.id ?? updated.versions.first?.file.id
            updated.progress = PlaybackProgress(positionMs: duration, durationMs: duration, watched: true, fileId: fileId, updatedAtEpochSec: SampleData.nowEpoch())
            for index in updated.versions.indices {
                updated.versions[index].resumePositionMs = 0
            }
        } else {
            updated.progress = nil
            for index in updated.versions.indices {
                updated.versions[index].resumePositionMs = 0
            }
        }
        movies[id] = updated
        markedMovies.insert(id)
        return updated
    }

    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail {
        guard let base = shows[id] else { throw LibraryError.notFound }
        var updated = markedShows.contains(id) ? base : SampleData.applySeriesCase(scenario.caseName, to: base)
        let stamp = SampleData.nowEpoch()
        for seasonIndex in updated.seasons.indices {
            for episodeIndex in updated.seasons[seasonIndex].episodes.indices {
                var item = updated.seasons[seasonIndex].episodes[episodeIndex]
                if watched {
                    let duration = item.episode.runtimeMs ?? item.progress?.durationMs ?? 0
                    item.progress = PlaybackProgress(positionMs: duration, durationMs: duration, watched: true, fileId: item.fileId, updatedAtEpochSec: stamp + Int64(seasonIndex * 100 + episodeIndex))
                } else {
                    item.progress = nil
                }
                updated.seasons[seasonIndex].episodes[episodeIndex] = item
            }
        }
        updated = SampleData.recomputingNextUp(updated)
        shows[id] = updated
        markedShows.insert(id)
        return updated
    }

    private func failIfNeeded() throws {
        guard scenario.behavior == .failOnce else { return }
        if let start = failureStartedAt {
            if Date().timeIntervalSince(start) < 2.0 {
                throw LibraryError.unavailable
            }
        } else {
            failureStartedAt = Date()
            throw LibraryError.unavailable
        }
    }
}

nonisolated enum SampleData {
    static let fogID: UInt64 = 1
    static let routeID: UInt64 = 2
    static let ferryID: UInt64 = 3
    static let craterID: UInt64 = 4
    static let saltID: UInt64 = 5
    static let gearID: UInt64 = 6
    static let kiteID: UInt64 = 7
    static let gardenID: UInt64 = 8
    static let boothID: UInt64 = 9
    static let snowID: UInt64 = 10
    static let wellID: UInt64 = 11
    static let tunnelID: UInt64 = 12
    static let seaID: UInt64 = 13
    static let campID: UInt64 = 14
    static let clockID: UInt64 = 15
    static let signalShowID: UInt64 = 101
    static let lanternShowID: UInt64 = 102
    static let whaleShowID: UInt64 = 103
    static let thousandShowID: UInt64 = 104
    static let twelveSeasonShowID: UInt64 = 105

    static func nowEpoch() -> Int64 { Int64(Date().timeIntervalSince1970) }

    static let movieList: [MovieDetail] = [
        makeMovie(
            id: fogID, title: "雾港", en: "FOG HARBOR", year: 2025, genre: "悬疑", runtimeSec: 7122,
            overview: "灯塔熄灭的那一夜，港口没有等回任何一艘船。守塔人的女儿回到岛上，发现航海日志少了一页。她沿着潮水退去后露出的旧栈桥，一间一间敲开还亮着灯的屋子，问的是同一句话：那晚，谁最后看见过灯？",
            art: "art_fog", logo: "title_fog", progressSec: 4360,
            cast: ["沈叙", "林归帆", "顾南舟", "何未", "秦渡"],
            versions: [
                makeVersion(id: 1001, sourceId: 2, locator: "movies/fog-2160p.mkv", sizeGB: 62.4, width: 3840, height: 2160, hdr: .dolbyVision, audio: "atmos", channels: 8, runtimeSec: 7122, sourceName: "书房 Jellyfin", resumePositionMs: 4_360_000, bitrateMbps: 62.4),
                makeVersion(id: 1002, sourceId: 1, locator: "movies/fog-1080p.mkv", sizeGB: 9.8, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 7122, sourceName: "客厅 NAS", resumePositionMs: 1_200_000)
            ]
        ),
        makeMovie(
            id: routeID, title: "长夜航线", en: "RED EYE", year: 2024, genre: "惊悚", runtimeSec: 6420,
            overview: "凌晨两点的跨洋航班上，第 41 排多出了一位没有登记的乘客。",
            art: "art_route", progressSec: 2714,
            cast: ["林归帆", "秦渡"],
            versions: [
                makeVersion(id: 2001, sourceId: 1, locator: "movies/red-eye-2160p.mkv", sizeGB: 44.2, width: 3840, height: 2160, hdr: .dolbyVision, audio: "atmos", channels: 8, runtimeSec: 6420, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: ferryID, title: "末班渡轮", en: "LAST FERRY", year: 2023, genre: "剧情", runtimeSec: 7560,
            overview: "停航前的最后一班渡轮，船长答应多等一个人十分钟。",
            art: "art_ferry",
            cast: ["顾南舟", "何未"],
            versions: [
                makeVersion(id: 3001, sourceId: 1, locator: "movies/last-ferry-1080p.mkv", sizeGB: 8.6, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 7560, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: craterID, title: "环形山来信", en: "LETTERS FROM THE CRATER", year: 2026, genre: "科幻", runtimeSec: 7860,
            overview: "月球邮局只剩一名邮递员，他收到一封寄给未来的信。",
            art: "art_crater",
            cast: ["沈叙", "顾南舟"],
            versions: [
                makeVersion(id: 4001, sourceId: 2, locator: "movies/crater-2160p.mkv", sizeGB: 58.1, width: 3840, height: 2160, hdr: .hdr10Plus, audio: "atmos", channels: 8, runtimeSec: 7860, sourceName: "书房 Jellyfin", bitrateMbps: 58.1)
            ]
        ),
        makeMovie(
            id: saltID, title: "盐湖以西", en: "WEST OF SALT", year: 2022, genre: "公路", runtimeSec: 5940,
            overview: "一辆旧车，两个不说话的人，和一片看不到边的盐湖。",
            art: "art_salt", progressSec: 5940, watched: true,
            cast: ["林归帆", "何未"],
            versions: [
                makeVersion(id: 5001, sourceId: 1, locator: "movies/west-of-salt-1080p.mkv", sizeGB: 6.9, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 5940, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: gearID, title: "青鸟与齿轮", en: "BLUEBIRD & GEAR", year: 2025, genre: "动画", runtimeSec: 6240,
            overview: "会修钟的女孩捡到一只不会飞的机械青鸟，整座城市的时间开始倒着走。",
            art: "art_gear",
            cast: ["沈叙", "秦渡"],
            versions: [
                makeVersion(id: 6001, sourceId: 2, locator: "movies/bluebird-gear-2160p.mkv", sizeGB: 18.4, width: 2560, height: 1440, hdr: .hlg, audio: "atmos", channels: 8, runtimeSec: 6240, sourceName: "书房 Jellyfin", bitrateMbps: 23.6)
            ]
        ),
        makeMovie(
            id: kiteID, title: "十一月的风筝", en: "NOVEMBER KITE", year: 2021, genre: "家庭", runtimeSec: 6720,
            overview: "父亲离家那年留下的风筝，被孩子在十一月重新放上了天。",
            art: "art_kite",
            cast: ["顾南舟", "何未"],
            versions: [
                makeVersion(id: 7001, sourceId: 1, locator: "movies/november-kite-1080p.mkv", sizeGB: 7.3, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 6720, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: gardenID, title: "失重花园", en: "ZERO-G GARDEN", year: 2026, genre: "科幻", runtimeSec: 6900,
            overview: "轨道温室失去重力控制，最后一位园丁决定不离开。",
            art: "art_garden",
            cast: ["沈叙", "林归帆"],
            versions: [
                makeVersion(id: 8001, sourceId: 4, locator: "movies/zero-g-garden-2160p.mkv", sizeGB: 41.6, width: 3840, height: 2160, hdr: .dolbyVision, audio: "atmos", channels: 8, runtimeSec: 6900, sourceName: "老家 WebDAV", sourceAvailable: false, available: false)
            ]
        ),
        makeMovie(
            id: boothID, title: "午夜放映员", en: "MIDNIGHT PROJECTION", year: 2024, genre: "剧情", runtimeSec: 5880,
            overview: "老影院停业前夜，放映员在最后一卷胶片里看见了自己。",
            art: "art_booth", progressSec: 1066,
            cast: ["沈叙", "秦渡"],
            versions: [
                makeVersion(id: 9001, sourceId: 1, locator: "movies/midnight-projection-1080p.mkv", sizeGB: 8.1, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 5880, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: snowID, title: "北纬四十度的雪", en: "SNOW AT FORTY NORTH", year: 2023, genre: "爱情", runtimeSec: 7320,
            overview: "大雪封住了铁路，两个陌生人在小站等同一班车。",
            art: "art_snow",
            cast: ["林归帆", "顾南舟"],
            versions: [
                makeVersion(id: 10001, sourceId: 1, locator: "movies/snow-forty-north-1080p.mkv", sizeGB: 9.2, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 7320, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: wellID, title: "回声井", en: "ECHO WELL", year: 2022, genre: "惊悚", runtimeSec: 5580,
            overview: "干涸三十年的老井里，每晚都传来同一个孩子的回声。",
            art: "art_well",
            cast: ["何未", "秦渡"],
            versions: [
                makeVersion(id: 11001, sourceId: 2, locator: "movies/echo-well-2160p.mkv", sizeGB: 39.7, width: 3840, height: 2160, hdr: .dolbyVision, audio: "atmos", channels: 8, runtimeSec: 5580, sourceName: "书房 Jellyfin", bitrateMbps: 39.7)
            ]
        ),
        makeMovie(
            id: tunnelID, title: "红隧道", en: "RED TUNNEL", year: 2024, genre: "动作", runtimeSec: 6060,
            overview: "一条还没通车的隧道，一场不能停下来的追逐。",
            art: "art_tunnel",
            cast: ["沈叙", "林归帆"],
            versions: [
                makeVersion(id: 12001, sourceId: 2, locator: "movies/red-tunnel-2160p.mkv", sizeGB: 46.3, width: 3840, height: 2160, hdr: .hdr10, audio: "atmos", channels: 8, runtimeSec: 6060, sourceName: "书房 Jellyfin", bitrateMbps: 46.3)
            ]
        ),
        makeMovie(
            id: seaID, title: "三分之一的海", en: "A THIRD OF THE SEA", year: 2023, genre: "剧情", runtimeSec: 6540,
            overview: "三姐弟继承了一片海，却只分到各自的三分之一。",
            art: "art_sea",
            cast: ["顾南舟", "何未"],
            versions: [
                makeVersion(id: 13001, sourceId: 1, locator: "movies/third-of-the-sea-1080p.mkv", sizeGB: 8.8, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 6540, sourceName: "客厅 NAS")
            ]
        ),
        makeMovie(
            id: campID, title: "最后一个夏令营", en: "LAST CAMP", year: 2021, genre: "喜剧", runtimeSec: 5760,
            overview: "营地明天就要拆了，今晚谁也不肯先睡。",
            art: "art_camp",
            cast: ["林归帆", "秦渡"],
            versions: [
                makeVersion(id: 14001, sourceId: 2, locator: "movies/last-camp-2160p.mkv", sizeGB: 35.5, width: 3840, height: 2160, hdr: .dolbyVision, audio: "atmos", channels: 8, runtimeSec: 5760, sourceName: "书房 Jellyfin", bitrateMbps: 35.5)
            ]
        ),
        makeMovie(
            id: clockID, title: "钟楼十三响", en: "THIRTEEN", year: 2022, genre: "悬疑", runtimeSec: 7020,
            overview: "小镇的钟楼在半夜敲了十三下，第二天少了一个人。",
            art: "art_clock",
            cast: ["沈叙", "顾南舟"],
            versions: [
                makeVersion(id: 15001, sourceId: 1, locator: "movies/thirteen-1080p.mkv", sizeGB: 9.6, width: 1920, height: 1080, hdr: .sdr, audio: "ac3", channels: 6, runtimeSec: 7020, sourceName: "客厅 NAS")
            ]
        )
    ]

    static let showList: [ShowDetail] = [
        makeSignalShow(),
        makeLanternShow(),
        makeWhaleShow(),
        makeThousandShow(),
        makeTwelveSeasonShow()
    ]

    static let movieDetails: [UInt64: MovieDetail] = Dictionary(uniqueKeysWithValues: movieList.map { ($0.movie.id, $0) })
    static let showDetails: [UInt64: ShowDetail] = Dictionary(uniqueKeysWithValues: showList.map { ($0.show.id, $0) })

    static let libraryItems: [LibraryItem] = movieList.map { detail in
        LibraryItem(
            mediaType: .movie,
            id: detail.movie.id,
            title: detail.movie.title,
            originalTitle: detail.movie.originalTitle,
            year: detail.movie.year,
            watched: detail.progress?.isEffectivelyWatched ?? false,
            available: detail.versions.contains(where: \.available),
            posterImage: detail.posterImage
        )
    } + showList.map { detail in
        LibraryItem(
            mediaType: .show,
            id: detail.show.id,
            title: detail.show.title,
            originalTitle: detail.show.originalTitle,
            year: detail.show.year,
            watched: detail.nextUp == nil,
            available: detail.seasons.flatMap(\.episodes).contains(where: \.available),
            posterImage: detail.posterImage
        )
    }

    static let continueWatching: ContinueWatchingItem? = {
        guard let fog = movieDetails[fogID] else { return nil }
        return ContinueWatchingItem(
            movie: fog.movie,
            show: nil,
            episode: nil,
            available: true,
            positionMs: fog.progress?.positionMs ?? 0,
            durationMs: fog.movie.runtimeMs ?? 0,
            updatedAtEpochSec: 1_760_000_000,
            posterImage: fog.posterImage,
            fileId: fog.versions.first(where: \.available)?.file.id
        )
    }()

    static func movieID(forCase name: String) -> UInt64 {
        switch name {
        case "noBackdrop", "posterOnly": craterID
        case "noOverview": ferryID
        case "noCast": routeID
        case "singleVersion", "originalOnly": snowID
        case "watched": saltID
        case "unwatched": routeID
        case "sourceOffline": gardenID
        case "longTitle", "colorTitle": gearID
        case "noArtwork": clockID
        case "mixedOffline": fogID
        case "englishLongTitle": routeID
        case "rewatch", "duplicateCast": fogID
        default: fogID
        }
    }

    static func showID(forCase name: String) -> UInt64 {
        switch name {
        case "singleSeason": whaleShowID
        case "sixtyEpisodes", "allWatched", "showOffline": lanternShowID
        case "thousandEpisodes": thousandShowID
        case "twelveSeasons": twelveSeasonShowID
        case "specials": signalShowID
        default: signalShowID
        }
    }

    static func applyCase(_ name: String, to detail: MovieDetail) -> MovieDetail {
        var result = detail
        switch name {
        case "noBackdrop", "posterOnly":
            result.backdropImage = nil
        case "noArtwork":
            result.backdropImage = nil
            result.posterImage = nil
            result.titleLogoImage = nil
        case "noOverview":
            result.movie.overview = nil
        case "noCast":
            result.people = []
        case "singleVersion", "originalOnly":
            result.versions = Array(result.versions.prefix(1))
        case "unwatched":
            result.progress = nil
            for index in result.versions.indices { result.versions[index].resumePositionMs = 0 }
        case "watched":
            if let duration = result.movie.runtimeMs {
                result.progress = PlaybackProgress(positionMs: duration, durationMs: duration, watched: true, fileId: result.versions.first?.file.id)
                for index in result.versions.indices { result.versions[index].resumePositionMs = 0 }
            }
        case "sourceOffline":
            result.versions = result.versions.map { version in
                var updated = version
                updated.sourceAvailable = false
                updated.available = false
                return updated
            }
        case "mixedOffline":
            if result.versions.count > 1 {
                for index in result.versions.indices.dropFirst() {
                    result.versions[index].sourceAvailable = false
                    result.versions[index].available = false
                }
            }
        case "longTitle":
            result.movie.title = "青鸟与齿轮：一座倒着走的城与不会飞的机械鸟"
            result.titleLogoImage = nil
        case "colorTitle":
            result.titleLogoImage = .asset("title_color")
            result.movie.title = "青鸟与齿轮"
            result.progress = nil
        case "englishLongTitle":
            result.movie.title = "A Very Long English Title That Wraps Across Lines"
            result.movie.originalTitle = "A Very Long English Title That Wraps Across Lines"
            result.titleLogoImage = nil
            result.progress = nil
        case "rewatch":
            if let duration = result.movie.runtimeMs {
                let fileId = result.progress?.fileId ?? result.versions.first?.file.id
                result.progress = PlaybackProgress(positionMs: duration, durationMs: duration, watched: true, fileId: fileId, updatedAtEpochSec: 1_760_000_000)
            }
        case "duplicateCast":
            if let first = result.people.first {
                var duplicate = first
                duplicate.character = "另一个角色"
                result.people.append(duplicate)
                result.people.append(Credit(person: Person(id: 9999, name: "导演"), role: "director", department: "directing", character: nil, order: 99))
            }
        default:
            break
        }
        return result
    }

    static func applySeriesCase(_ name: String, to detail: ShowDetail) -> ShowDetail {
        switch name {
        case "allWatched":
            var result = detail
            for seasonIndex in result.seasons.indices {
                for episodeIndex in result.seasons[seasonIndex].episodes.indices {
                    let item = result.seasons[seasonIndex].episodes[episodeIndex]
                    let runtime = item.episode.runtimeMs ?? 0
                    result.seasons[seasonIndex].episodes[episodeIndex].progress = PlaybackProgress(
                        positionMs: runtime, durationMs: runtime, watched: true,
                        fileId: item.fileId, updatedAtEpochSec: 1_760_000_000 + Int64(seasonIndex * 100 + episodeIndex)
                    )
                }
            }
            return recomputingNextUp(result)
        case "showOffline":
            var result = detail
            for seasonIndex in result.seasons.indices {
                for episodeIndex in result.seasons[seasonIndex].episodes.indices {
                    result.seasons[seasonIndex].episodes[episodeIndex].available = false
                }
            }
            return recomputingNextUp(result)
        case "specials":
            var result = detail
            let specials = [
                makeEpisode(id: 999_001, showId: detail.show.id, seasonId: 999_000, seasonNumber: 0, episodeNumber: 1, title: "花絮：停电夜", overview: "录音棚停电的那一晚，磁带还在转。", runtimeMs: 18 * 60 * 1000, progress: nil, fileId: 999_101),
                makeEpisode(id: 999_002, showId: detail.show.id, seasonId: 999_000, seasonNumber: 0, episodeNumber: 2, title: "花絮：旧录音机", overview: "道具间里找出的第一台录音机。", runtimeMs: 12 * 60 * 1000, progress: nil, fileId: 999_102)
            ]
            result.seasons = [SeasonDetail(season: Season(id: 999_000, showId: detail.show.id, seasonNumber: 0, title: nil, overview: nil), episodes: specials)]
            return recomputingNextUp(result)
        default:
            return recomputingNextUp(detail)
        }
    }

    static func recomputingNextUp(_ detail: ShowDetail) -> ShowDetail {
        var result = detail
        let all: [(season: Season, episode: EpisodeWithProgress)] = detail.seasons.flatMap { season in
            season.episodes.map { (season.season, $0) }
        }
        guard !all.isEmpty else { result.nextUp = nil; return result }
        let nonSpecial = all.filter { !isSpecialSeason($0.season.seasonNumber) }
        let candidates = nonSpecial.isEmpty ? all : nonSpecial
        guard !candidates.isEmpty else { result.nextUp = nil; return result }

        func nextUp(for entry: (season: Season, episode: EpisodeWithProgress), startMs: UInt64, inProgress: Bool) -> NextUp {
            NextUp(
                seasonId: entry.season.id,
                episodeId: entry.episode.episode.id,
                seasonNumber: entry.season.seasonNumber,
                episodeNumber: entry.episode.episode.episodeNumber,
                fileId: entry.episode.fileId,
                startMs: startMs,
                inProgress: inProgress,
                available: entry.episode.available
            )
        }

        let latest = candidates.compactMap { entry -> (entry: (season: Season, episode: EpisodeWithProgress), updated: Int64)? in
            guard let progress = entry.episode.progress, let updated = progress.updatedAtEpochSec else { return nil }
            return (entry, updated)
        }.max { $0.updated < $1.updated }

        if let latest {
            let item = latest.entry.episode
            if let progress = item.progress, PlaybackRule.isInProgress(progress) {
                result.nextUp = nextUp(for: latest.entry, startMs: progress.positionMs, inProgress: true)
                return result
            }
            if let progress = item.progress, progress.isEffectivelyWatched {
                if let index = candidates.firstIndex(where: { $0.episode.episode.id == item.episode.id }) {
                    if let next = candidates.dropFirst(index + 1).first(where: { !($0.episode.progress?.isEffectivelyWatched ?? false) }) {
                        result.nextUp = nextUp(for: next, startMs: 0, inProgress: false)
                    } else {
                        result.nextUp = nil
                    }
                    return result
                }
            }
            // Latest record is neither finished nor resume-worthy: stay on that episode.
            result.nextUp = nextUp(for: latest.entry, startMs: 0, inProgress: false)
            return result
        }

        if let first = candidates.first(where: { !($0.episode.progress?.isEffectivelyWatched ?? false) }) {
            if let progress = first.episode.progress, PlaybackRule.isInProgress(progress) {
                result.nextUp = nextUp(for: first, startMs: progress.positionMs, inProgress: true)
            } else {
                result.nextUp = nextUp(for: first, startMs: 0, inProgress: false)
            }
        } else {
            result.nextUp = nil
        }
        return result
    }

    static func isSpecialSeason(_ number: UInt32) -> Bool {
        number == 0
    }

    private static func makeMovie(
        id: UInt64,
        title: String,
        en: String,
        year: UInt16,
        genre: String,
        runtimeSec: UInt64,
        overview: String?,
        art: String,
        logo: String? = nil,
        progressSec: UInt64? = nil,
        watched: Bool = false,
        cast: [String] = [],
        versions: [MovieVersion]
    ) -> MovieDetail {
        let runtimeMs = runtimeSec * 1000
        var adjustedVersions = versions
        let firstAvailableId = adjustedVersions.first(where: \.available)?.file.id ?? adjustedVersions.first?.file.id
        if let progressSec, !watched {
            for index in adjustedVersions.indices where adjustedVersions[index].resumePositionMs == nil {
                adjustedVersions[index].resumePositionMs = progressSec * 1000
            }
        }
        let progress: PlaybackProgress? = progressSec.map { position in
            PlaybackProgress(
                positionMs: position * 1000,
                durationMs: runtimeMs,
                watched: watched,
                fileId: firstAvailableId,
                updatedAtEpochSec: watched ? 1_759_000_000 : 1_760_000_000
            )
        }
        return MovieDetail(
            movie: Movie(
                id: id,
                title: title,
                originalTitle: en,
                year: year,
                overview: overview,
                runtimeMs: runtimeMs,
                rating: nil,
                genres: [genre]
            ),
            versions: adjustedVersions,
            people: makeCast(cast),
            progress: progress,
            backdropImage: .asset(art),
            posterImage: .asset(art),
            titleLogoImage: logo.map(ImageRef.asset),
            audioSummaryKey: "sample.audio.fog",
            subtitleSummaryKey: "sample.subtitle.zhEn"
        )
    }

    private static func makeCast(_ names: [String]) -> [Credit] {
        names.enumerated().map { index, name in
            Credit(
                person: Person(id: UInt64(1000 + index), name: name),
                role: "cast",
                department: nil,
                character: nil,
                order: Int64(index)
            )
        }
    }

    private static func qualitiesFor(
        sourceName: String,
        sourceAvailable: Bool,
        bitrateMbps: Double
    ) -> [MediaQuality] {
        var qualities = [MediaQuality(id: "original", bitrateMbps: bitrateMbps, labelKey: nil, directPlay: true)]
        if sourceAvailable && sourceName.contains("Jellyfin") {
            qualities.append(MediaQuality(id: "1080p", bitrateMbps: 12, labelKey: "detail.quality.1080", directPlay: false))
            qualities.append(MediaQuality(id: "720p", bitrateMbps: 4, labelKey: "detail.quality.720", directPlay: false))
            qualities.append(MediaQuality(id: "480p", bitrateMbps: 1.5, labelKey: "detail.quality.480", directPlay: false))
        }
        return qualities
    }

    private static func makeVersion(
        id: UInt64,
        sourceId: UInt64,
        locator: String,
        sizeGB: Double,
        width: UInt32,
        height: UInt32,
        hdr: HdrFormat,
        audio: String,
        channels: UInt32,
        runtimeSec: UInt64,
        sourceName: String,
        sourceAvailable: Bool = true,
        available: Bool = true,
        resumePositionMs: UInt64? = nil,
        bitrateMbps: Double? = nil
    ) -> MovieVersion {
        let computedBitrate = bitrateMbps ?? ((sizeGB * 8_000) / Double(max(runtimeSec, 1)))
        var version = MovieVersion(
            file: LibraryFile(
                id: id,
                sourceId: sourceId,
                locator: locator,
                metadata: FileMetadata(
                    sizeBytes: UInt64((sizeGB * 1_000_000_000).rounded()),
                    durationMs: runtimeSec * 1000,
                    width: width,
                    height: height,
                    videoCodec: "hevc",
                    hdrFormat: hdr,
                    audioCodec: audio,
                    audioChannels: channels
                )
            ),
            sourceName: sourceName,
            sourceAvailable: sourceAvailable,
            available: available,
            manualLink: false,
            resumePositionMs: resumePositionMs,
            qualities: qualitiesFor(sourceName: sourceName, sourceAvailable: sourceAvailable, bitrateMbps: computedBitrate)
        )
        version.badges = SampleQuality.badges(metadata: version.file.metadata)
        return version
    }

    private static func makeSignalShow() -> ShowDetail {
        let signalTitles = ["静默", "杂音", "重复", "呼号", "中继", "偏移", "第七个", "回波"]
        let signalOverviews = [
            "电台停播十年后，第一段信号准时响起。",
            "录音带里混进了一个不属于值班员的声音。",
            "每段信号都在重复同一组数字，只差一位。",
            "他们查到了呼号的主人，可那个人还没出生。",
            "山顶的中继站里，有人比他们先到。",
            "信号开始提前，每晚早三分钟。",
            "第七段信号来了，里面有明天的天气和一个名字。",
            "有人决定不再回答。"
        ]
        let season2Titles = ["延迟", "回执", "盲区", "同频", "落点", "回声", "门后", "未寄出"]
        let runtime: UInt64 = 50 * 60 * 1000
        let season1Episodes = (0..<8).map { index -> EpisodeWithProgress in
            let number = UInt32(index + 1)
            let minutes = index == 3 ? 50 : 50 + (((index * 7) % 5) - 2)
            let episodeRuntime = UInt64(minutes * 60 * 1000)
            let progress: PlaybackProgress?
            switch index {
            case 0..<3:
                progress = PlaybackProgress(positionMs: episodeRuntime, durationMs: episodeRuntime, watched: true, fileId: 101_000 + UInt64(number), updatedAtEpochSec: 1_750_000_000 + Int64(index))
            case 3:
                progress = PlaybackProgress(positionMs: UInt64(Double(episodeRuntime) * 0.54), durationMs: episodeRuntime, watched: false, fileId: 101_000 + UInt64(number), updatedAtEpochSec: 1_760_000_000)
            default:
                progress = nil
            }
            return makeEpisode(
                id: 101_000 + UInt64(number),
                showId: signalShowID,
                seasonId: 101_001,
                seasonNumber: 1,
                episodeNumber: number,
                title: signalTitles[index],
                overview: signalOverviews[index],
                runtimeMs: episodeRuntime,
                progress: progress,
                fileId: 501_000 + UInt64(number)
            )
        }
        let season2Episodes = (0..<8).map { index -> EpisodeWithProgress in
            let number = UInt32(index + 1)
            return makeEpisode(
                id: 101_100 + UInt64(number),
                showId: signalShowID,
                seasonId: 101_002,
                seasonNumber: 2,
                episodeNumber: number,
                title: season2Titles[index],
                overview: "第二季第 \(number) 集。信号从三天后传来，而回答的人越来越少了。",
                runtimeMs: runtime,
                progress: nil,
                fileId: 501_100 + UInt64(number)
            )
        }
        var detail = recomputingNextUp(ShowDetail(
            show: Show(
                id: signalShowID,
                title: "第七个信号",
                originalTitle: "THE SEVENTH SIGNAL",
                year: 2026,
                overview: "废弃的无线电台每晚准时响起六段信号。第七段，是从三天后传来的。",
                rating: nil,
                genres: ["悬疑"]
            ),
            seasons: [
                SeasonDetail(season: Season(id: 101_001, showId: signalShowID, seasonNumber: 1, title: nil, overview: nil), episodes: season1Episodes),
                SeasonDetail(season: Season(id: 101_002, showId: signalShowID, seasonNumber: 2, title: nil, overview: nil), episodes: season2Episodes)
            ],
            people: [],
            backdropImage: .asset("art_signal"),
            posterImage: .asset("art_signal"),
            titleLogoImage: nil
        ))
        detail.badges = [.uhd4k, .hdr, .dolbyVision, .dolbyAtmos, .surround51]
        return detail
    }

    private static func makeLanternShow() -> ShowDetail {
        let baseTitles = ["点灯", "渡口", "狐火", "借伞", "石阶", "雾中来客", "归潮", "不归山"]
        let baseOverviews = [
            "新来的巡夜人接过一盏不能熄的灯。",
            "末班船载来一位没有影子的客人。",
            "山腰亮起第二盏灯，可巡夜人只有一个。",
            "雨夜里，有人来还三十年前借走的伞。",
            "石阶今晚多了一级。",
            "雾里的脚步声停在了门前。",
            "潮水退得太远，露出了旧村子。",
            "灯灭了一次。"
        ]
        let runtime: UInt64 = 24 * 60 * 1000
        let watchedCount = 36
        let currentNumber = 37
        let episodes = (0..<60).map { index -> EpisodeWithProgress in
            let number = UInt32(index + 1)
            let title = index < baseTitles.count ? baseTitles[index] : "夜灯 \(number)"
            let overview = index < baseOverviews.count ? baseOverviews[index] : "第 \(number) 夜，巡夜人沿着山与海的交界处走得更远了一些。"
            let progress: PlaybackProgress?
            if index < watchedCount {
                progress = PlaybackProgress(positionMs: runtime, durationMs: runtime, watched: true, fileId: 601_000 + UInt64(number), updatedAtEpochSec: 1_750_000_000 + Int64(index))
            } else if Int(number) == currentNumber {
                progress = PlaybackProgress(positionMs: runtime / 2, durationMs: runtime, watched: false, fileId: 601_000 + UInt64(number), updatedAtEpochSec: 1_760_000_000)
            } else {
                progress = nil
            }
            return makeEpisode(
                id: 102_000 + UInt64(number),
                showId: lanternShowID,
                seasonId: 102_001,
                seasonNumber: 1,
                episodeNumber: number,
                title: title,
                overview: overview,
                runtimeMs: runtime,
                progress: progress,
                fileId: 601_000 + UInt64(number)
            )
        }
        var detail = recomputingNextUp(ShowDetail(
            show: Show(
                id: lanternShowID,
                title: "山海巡夜人",
                originalTitle: "NIGHT WARDEN",
                year: 2025,
                overview: "山与海的交界处，巡夜人提着一盏不能熄的灯。",
                rating: nil,
                genres: ["动画"]
            ),
            seasons: [
                SeasonDetail(season: Season(id: 102_001, showId: lanternShowID, seasonNumber: 1, title: nil, overview: nil), episodes: episodes)
            ],
            people: [],
            backdropImage: .asset("art_lantern"),
            posterImage: .asset("art_lantern"),
            titleLogoImage: .asset("title_lantern")
        ))
        detail.badges = [.hd1080]
        return detail
    }

    private static func makeWhaleShow() -> ShowDetail {
        let titles = ["折纸", "海风", "蓝纸", "纸鲸", "潮汐", "回家"]
        let runtime: UInt64 = 24 * 60 * 1000
        let episodes = (0..<6).map { index -> EpisodeWithProgress in
            let number = UInt32(index + 1)
            let progress: PlaybackProgress?
            let fileId = UInt64(701_000 + Int(number))
            switch index {
            case 0, 1:
                progress = PlaybackProgress(positionMs: runtime, durationMs: runtime, watched: true, fileId: fileId, updatedAtEpochSec: 1_750_000_000 + Int64(index))
            case 2:
                progress = PlaybackProgress(positionMs: UInt64(Double(runtime) * 0.4), durationMs: runtime, watched: false, fileId: fileId, updatedAtEpochSec: 1_760_000_000)
            default:
                progress = nil
            }
            return makeEpisode(
                id: 103_000 + UInt64(number),
                showId: whaleShowID,
                seasonId: 103_001,
                seasonNumber: 1,
                episodeNumber: number,
                title: titles[index],
                overview: "美术教室的一张蓝纸，被折成了一头想回海里的鲸。",
                runtimeMs: runtime,
                progress: progress,
                fileId: fileId
            )
        }
        var detail = recomputingNextUp(ShowDetail(
            show: Show(
                id: whaleShowID,
                title: "纸上的鲸",
                originalTitle: "PAPER WHALE",
                year: 2025,
                overview: "美术教室的一张蓝纸，被折成了一头想回海里的鲸。",
                rating: nil,
                genres: ["动画"]
            ),
            seasons: [
                SeasonDetail(season: Season(id: 103_001, showId: whaleShowID, seasonNumber: 1, title: nil, overview: nil), episodes: episodes)
            ],
            people: [],
            backdropImage: .asset("art_whale"),
            posterImage: .asset("art_whale"),
            titleLogoImage: nil
        ))
        detail.badges = [.hd720]
        return detail
    }

    private static func makeThousandShow() -> ShowDetail {
        let runtime: UInt64 = 24 * 60 * 1000
        let episodes = (0..<1200).map { index -> EpisodeWithProgress in
            let number = UInt32(index + 1)
            return makeEpisode(
                id: 801_000 + UInt64(number),
                showId: thousandShowID,
                seasonId: 801_001,
                seasonNumber: 1,
                episodeNumber: number,
                title: "第 \(number) 夜",
                overview: "一千二百个夜晚，档案室里的灯一盏一盏亮起。",
                runtimeMs: runtime,
                progress: nil,
                fileId: 901_000 + UInt64(number)
            )
        }
        return recomputingNextUp(ShowDetail(
            show: Show(
                id: thousandShowID,
                title: "千夜档案馆",
                originalTitle: "THOUSAND NIGHTS",
                year: 2026,
                overview: "一千二百个夜晚，档案室里的灯一盏一盏亮起。",
                rating: nil,
                genres: ["悬疑"]
            ),
            seasons: [
                SeasonDetail(season: Season(id: 801_001, showId: thousandShowID, seasonNumber: 1, title: nil, overview: nil), episodes: episodes)
            ],
            people: [],
            backdropImage: .asset("art_signal"),
            posterImage: .asset("art_signal"),
            titleLogoImage: nil
        ))
    }

    private static func makeTwelveSeasonShow() -> ShowDetail {
        let runtime: UInt64 = 45 * 60 * 1000
        let seasons = (1...12).map { seasonNumber -> SeasonDetail in
            let seasonId = UInt64(1_000_000 + seasonNumber)
            let episodes = (1...6).map { episodeNumber -> EpisodeWithProgress in
                let id = seasonId * 100 + UInt64(episodeNumber)
                let isCurrent = seasonNumber == 12 && episodeNumber == 2
                let progress = isCurrent
                    ? PlaybackProgress(positionMs: runtime / 3, durationMs: runtime, watched: false, fileId: id + 500_000, updatedAtEpochSec: 1_760_000_000)
                    : nil
                return makeEpisode(
                    id: id,
                    showId: twelveSeasonShowID,
                    seasonId: seasonId,
                    seasonNumber: UInt32(seasonNumber),
                    episodeNumber: UInt32(episodeNumber),
                    title: "第 \(seasonNumber) 季 · 第 \(episodeNumber) 集",
                    overview: "十二个季节，六段回忆。",
                    runtimeMs: runtime,
                    progress: progress,
                    fileId: id + 500_000
                )
            }
            return SeasonDetail(
                season: Season(id: seasonId, showId: twelveSeasonShowID, seasonNumber: UInt32(seasonNumber), title: nil, overview: nil),
                episodes: episodes
            )
        }
        return recomputingNextUp(ShowDetail(
            show: Show(
                id: twelveSeasonShowID,
                title: "十二季",
                originalTitle: "TWELVE SEASONS",
                year: 2024,
                overview: "十二个季节，每一季都在同一个小镇重新开始。",
                rating: nil,
                genres: ["剧情"]
            ),
            seasons: seasons,
            people: [],
            backdropImage: .asset("art_camp"),
            posterImage: .asset("art_camp"),
            titleLogoImage: nil
        ))
    }

    private static func makeEpisode(
        id: UInt64,
        showId: UInt64,
        seasonId: UInt64,
        seasonNumber: UInt32,
        episodeNumber: UInt32,
        title: String,
        overview: String?,
        runtimeMs: UInt64,
        progress: PlaybackProgress?,
        fileId: UInt64?
    ) -> EpisodeWithProgress {
        let file = LibraryFile(
            id: fileId ?? id,
            sourceId: 2,
            locator: "shows/\(showId)/season-\(seasonNumber)/episode-\(String(format: "%02d", episodeNumber)).mkv",
            metadata: FileMetadata(
                sizeBytes: UInt64(Double(runtimeMs) * 1_250_000),
                durationMs: runtimeMs,
                width: 3840,
                height: 2160,
                videoCodec: "hevc",
                hdrFormat: .dolbyVision,
                audioCodec: "atmos",
                audioChannels: 8
            )
        )
        return EpisodeWithProgress(
            episode: Episode(
                id: id,
                showId: showId,
                seasonId: seasonId,
                seasonNumber: seasonNumber,
                episodeNumber: episodeNumber,
                title: title,
                originalTitle: nil,
                overview: overview,
                runtimeMs: runtimeMs,
                rating: nil
            ),
            progress: progress,
            available: true,
            fileId: fileId ?? id,
            stillImage: nil,
            file: file,
            sourceName: "书房 Jellyfin"
        )
    }
}

#endif
