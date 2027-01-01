#if DEBUG
import Foundation

/// The made-up titles of the design prototype, shared with the poster drawing.
nonisolated struct SampleTitle: Sendable {
    let key: String
    let id: UInt64
    let title: String
    let english: String
    let year: Int
    let genre: String
    let rating: Double
    var seasons: UInt32 = 0

    var mediaType: MediaType { seasons > 0 ? .show : .movie }
    var art: ImageRef { .asset("art_\(key)") }
}

nonisolated enum SampleWall {
    static let titles: [SampleTitle] = [
        SampleTitle(key: "fog", id: 1, title: "雾港", english: "FOG HARBOR", year: 2025, genre: "悬疑", rating: 8.6),
        SampleTitle(key: "route", id: 2, title: "长夜航线", english: "RED EYE", year: 2024, genre: "惊悚", rating: 7.1),
        SampleTitle(key: "ferry", id: 3, title: "末班渡轮", english: "LAST FERRY", year: 2023, genre: "剧情", rating: 7.9),
        SampleTitle(key: "crater", id: 4, title: "环形山来信", english: "LETTERS FROM THE CRATER", year: 2026, genre: "科幻", rating: 7.8),
        SampleTitle(key: "salt", id: 5, title: "盐湖以西", english: "WEST OF SALT", year: 2022, genre: "公路", rating: 7.6),
        SampleTitle(key: "gear", id: 6, title: "青鸟与齿轮", english: "BLUEBIRD & GEAR", year: 2025, genre: "动画", rating: 8.0),
        SampleTitle(key: "kite", id: 7, title: "十一月的风筝", english: "NOVEMBER KITE", year: 2021, genre: "家庭", rating: 8.2),
        SampleTitle(key: "garden", id: 8, title: "失重花园", english: "ZERO-G GARDEN", year: 2026, genre: "科幻", rating: 7.2),
        SampleTitle(key: "signal", id: 101, title: "第七个信号", english: "THE SEVENTH SIGNAL", year: 2026, genre: "悬疑", rating: 8.4, seasons: 2),
        SampleTitle(key: "lantern", id: 102, title: "山海巡夜人", english: "NIGHT WARDEN", year: 2025, genre: "动画", rating: 8.9, seasons: 2),
        SampleTitle(key: "booth", id: 9, title: "午夜放映员", english: "MIDNIGHT PROJECTION", year: 2024, genre: "剧情", rating: 8.1),
        SampleTitle(key: "snow", id: 10, title: "北纬四十度的雪", english: "SNOW AT FORTY NORTH", year: 2023, genre: "爱情", rating: 7.7),
        SampleTitle(key: "well", id: 11, title: "回声井", english: "ECHO WELL", year: 2022, genre: "惊悚", rating: 6.6),
        SampleTitle(key: "tunnel", id: 12, title: "红隧道", english: "RED TUNNEL", year: 2024, genre: "动作", rating: 6.9),
        SampleTitle(key: "sea", id: 13, title: "三分之一的海", english: "A THIRD OF THE SEA", year: 2023, genre: "剧情", rating: 7.5),
        SampleTitle(key: "whale", id: 103, title: "纸上的鲸", english: "PAPER WHALE", year: 2025, genre: "动画", rating: 8.3),
        SampleTitle(key: "camp", id: 14, title: "最后一个夏令营", english: "LAST CAMP", year: 2021, genre: "喜剧", rating: 7.0),
        SampleTitle(key: "clock", id: 15, title: "钟楼十三响", english: "THIRTEEN", year: 2022, genre: "悬疑", rating: 7.4),
    ]

    static func title(_ key: String) -> SampleTitle {
        titles.first { $0.key == key } ?? titles[0]
    }

    /// Newest first, as the prototype lists them.
    static let addedOrder = [
        "garden", "signal", "crater", "lantern", "whale", "gear", "fog", "tunnel", "sea",
        "ferry", "route", "clock", "salt", "snow", "booth", "well", "camp", "kite",
    ]
    static let started: Set<String> = ["fog", "route", "booth", "signal", "lantern"]
    static let longUnwatched: Set<String> = ["kite", "camp", "well", "snow", "salt", "ferry"]
    static let uhd: Set<String> = ["fog", "route", "crater", "tunnel", "booth", "garden", "signal"]
    static let hdr: Set<String> = ["fog", "route", "crater", "tunnel", "signal"]
    static let offline: Set<String> = ["crater", "gear", "sea", "ferry", "clock"]
    static let withoutPoster: Set<String> = ["signal", "gear", "sea", "clock", "salt"]

    /// Ids of generated titles start here, far above anything a database hands
    /// out; the remainder picks which detail page a tap opens.
    static let generatedBase: UInt64 = 1 << 52

    static func detailID(_ id: UInt64) -> UInt64 {
        id >= generatedBase ? (id - generatedBase) % 1000 : id
    }
}

/// One entry of the sample library with what the filters need to know.
nonisolated struct SampleEntry: Sendable {
    var item: WallItem
    var key: String
    var isUnwatched: Bool
    var isLongUnwatched: Bool

    var category: WallCategory {
        if item.genres.contains("动画") { return .animation }
        return item.mediaType == .show ? .show : .movie
    }

    func matches(_ query: WallQuery) -> Bool {
        (query.category == .all || query.category == category)
            && (!query.unwatched || isUnwatched)
            && (!query.longUnwatched || isLongUnwatched)
            && (!query.uhd4K || SampleWall.uhd.contains(key))
            && (!query.hdr || SampleWall.hdr.contains(key))
            && (query.year == nil || item.year.map(Int.init) == query.year)
            && (query.genre == nil || item.genres.contains(query.genre ?? ""))
    }
}

/// The prototype's generator, so large sample walls read the same.
nonisolated struct SampleRandom {
    private var state: UInt32

    init(seed: UInt32) { state = seed }

    mutating func next() -> Double {
        state &+= 0x6D2B_79F5
        var t = (state ^ (state >> 15)) &* (state | 1)
        t = (t &+ ((t ^ (t >> 7)) &* (t | 61))) ^ t
        return Double(t ^ (t >> 14)) / 4_294_967_296
    }

    mutating func index(_ count: Int) -> Int { Int(next() * Double(count)) }
}

nonisolated enum SampleLibrary {
    static func monthStart(_ monthsSinceZero: Int, calendar: Calendar) -> Int64 {
        let parts = DateComponents(year: monthsSinceZero / 12, month: monthsSinceZero % 12 + 1, day: 15)
        return Int64(calendar.date(from: parts)?.timeIntervalSince1970 ?? 0)
    }

    private static func item(_ title: SampleTitle, id: UInt64, name: String, english: String?,
                             year: Int, rating: Double, letter: String, added: Int64) -> WallItem {
        WallItem(
            mediaType: title.mediaType, id: id, title: name, originalTitle: english,
            year: UInt16(year), overview: nil, rating: rating, genres: [title.genre],
            addedAtEpochSec: added, watched: false, lastPlayedAtEpochSec: nil, available: true,
            indexLetter: letter, poster: title.art, progressPercent: nil,
            seasonCount: title.seasons > 0 ? title.seasons : nil, unwatchedEpisodes: nil
        )
    }

    /// The eighteen titles, newest first.
    static func shelf(calendar: Calendar = .current) -> [SampleEntry] {
        let letters = ["fog": "W", "route": "C", "ferry": "M", "crater": "H", "salt": "Y", "gear": "Q",
                       "kite": "S", "garden": "S", "signal": "D", "lantern": "S", "booth": "W", "snow": "B",
                       "well": "H", "tunnel": "H", "sea": "S", "whale": "Z", "camp": "Z", "clock": "Z"]
        return SampleWall.addedOrder.enumerated().map { position, key in
            let title = SampleWall.title(key)
            var value = item(
                title, id: title.id, name: title.title, english: title.english, year: title.year,
                rating: title.rating, letter: letters[key] ?? "#",
                added: monthStart(2026 * 12 + 11, calendar: calendar) - Int64(position) * 3600
            )
            if key == "fog" { value.progressPercent = 61 }
            if key == "route" { value.progressPercent = 42 }
            if key == "signal" { value.unwatchedEpisodes = 13 }
            if key == "lantern" { value.unwatchedEpisodes = 11 }
            return SampleEntry(
                item: value, key: key,
                isUnwatched: !SampleWall.started.contains(key),
                isLongUnwatched: SampleWall.longUnwatched.contains(key)
            )
        }
    }

    /// Thousands of titles built from the eighteen pictures.
    static func generated(count: Int, calendar: Calendar = .current) -> [SampleEntry] {
        var random = SampleRandom(seed: 20_261_230)
        let prefixes: [(String, [String])] = [
            ("A", ["安静的", "暗巷"]), ("B", ["北方", "白色"]), ("C", ["长街", "春天的"]),
            ("D", ["冬日", "地下"]), ("E", ["二月", "二楼的"]), ("F", ["风中的", "废弃"]),
            ("G", ["孤岛", "归途"]), ("H", ["黑色", "海边的"]), ("I", ["Island", "Iron"]),
            ("J", ["旧日", "静默"]), ("K", ["空荡的", "开往"]), ("L", ["蓝色", "临时"]),
            ("M", ["迷雾", "木星"]), ("N", ["南方", "逆光"]), ("O", ["Orchard", "Orbit"]),
            ("P", ["漂流的", "平原"]), ("Q", ["秋天的", "七月"]), ("R", ["日落", "人间"]),
            ("S", ["深海", "失踪的"]), ("T", ["铁皮", "听见"]), ("U", ["Under", "Upper"]),
            ("V", ["Velvet", "Violet"]), ("W", ["无名", "午后"]), ("X", ["雪夜", "消失的"]),
            ("Y", ["远方", "雨季"]), ("Z", ["纸上", "最后的"]), ("#", ["1987", "404 号"]),
        ]
        let nouns = ["车站", "灯塔", "来信", "房间", "海岸", "证人", "夜班", "电台",
                     "地图", "河流", "钟声", "合唱团", "邮局", "花园", "船长", "邻居"]
        let english = ["Road", "Harbor", "Letters", "Station", "Garden", "Radio"]
        let tails = ["", "往事", "手记", "之夜"]
        let weighted = prefixes.flatMap { letter, words -> [(String, [String])] in
            let weight = "IOUV".contains(letter) ? 1
                : (letter == "E" || letter == "#") ? 2
                : "BHSXYZJLD".contains(letter) ? 9 : 5
            return Array(repeating: (letter, words), count: weight)
        }
        var taken = Set<String>()
        var result: [SampleEntry] = []
        result.reserveCapacity(count)
        for index in 0..<count {
            var letter = ""
            var name = ""
            var attempts = 0
            repeat {
                let pick = weighted[random.index(weighted.count)]
                let isEnglish = pick.1[0].first?.isASCII == true && pick.1[0].first?.isLetter == true
                letter = pick.0
                let start = pick.1[random.index(2)]
                if isEnglish {
                    name = start + " " + english[random.index(english.count)]
                } else {
                    let noun = nouns[random.index(nouns.count)]
                    name = start + noun + tails[random.index(tails.count)]
                }
                attempts += 1
            } while taken.contains(name) && attempts < 30
            if taken.contains(name) { name += " \(2 + random.index(3))" }
            taken.insert(name)
            let months = Int(pow(1 - Double(index) / Double(count), 1.25) * 69)
            let base = SampleWall.titles[random.index(SampleWall.titles.count)]
            let year = 2026 - Int(pow(random.next(), 2.2) * 64)
            let month = 24243 + months
            let rating = Double(50 + random.index(45)) / 10
            var value = item(
                base, id: SampleWall.generatedBase + UInt64(index) * 1000 + base.id, name: name,
                english: nil, year: year, rating: rating, letter: letter,
                added: monthStart(month, calendar: calendar) - Int64(index % 1000)
            )
            value.seasonCount = nil
            result.append(SampleEntry(
                item: value, key: base.key,
                isUnwatched: index % 3 != 0,
                isLongUnwatched: month < 24290 && index % 3 != 0
            ))
        }
        return result
    }

    static func sorted(_ entries: [SampleEntry], query: WallQuery) -> [SampleEntry] {
        let chinese = Locale(identifier: "zh-Hans-CN")
        let letterRank: (String) -> Int = { $0 == "#" ? 99 : Int($0.unicodeScalars.first?.value ?? 99) }
        // Every order below is the default one; reversing flips the result.
        let ordered = entries.enumerated().sorted { a, b in
            let x = a.element.item, y = b.element.item
            switch query.sort {
            case .addedAt:
                if x.addedAtEpochSec != y.addedAtEpochSec { return x.addedAtEpochSec > y.addedAtEpochSec }
            case .title:
                let left = letterRank(x.indexLetter), right = letterRank(y.indexLetter)
                if left != right { return left < right }
                let order = x.title.compare(y.title, options: [.numeric], range: nil, locale: chinese)
                if order != .orderedSame { return order == .orderedAscending }
            case .year:
                if x.year != y.year { return (x.year ?? 0) > (y.year ?? 0) }
            case .rating:
                if x.rating != y.rating { return (x.rating ?? 0) > (y.rating ?? 0) }
            }
            return a.offset < b.offset
        }.map(\.element)
        return query.direction == query.sort.defaultDirection ? ordered : ordered.reversed()
    }
}

/// Plays the states of the design prototype; `caseName` is its hash.
actor SampleLibraryBrowseClient: LibraryBrowseClient {
    static let scanStart = 11

    private var caseName: String
    private var sourceName = "客厅 NAS"
    private var listeners: [AsyncStream<LibraryUpdate>.Continuation] = []
    private let entries: [SampleEntry]
    private let now: Date
    private var recognized = SampleLibraryBrowseClient.scanStart
    private var revision: UInt64 = 1
    private var failures: Int
    private var cache: (query: WallQuery, items: [WallItem])?

    init(caseName: String, now: Date = Date()) {
        self.caseName = caseName
        self.now = now
        failures = caseName == "error" ? 1 : 0
        switch caseName {
        case "big", "scrub": entries = SampleLibrary.generated(count: 3214)
        case "tenk": entries = SampleLibrary.generated(count: 10_000)
        case "pictures", "pictures-none":
            entries = SampleLibrary.generated(count: 600).enumerated().map { index, entry in
                var entry = entry
                entry.item.poster = .core(UInt64(index))
                return entry
            }
        default:
            entries = SampleLibrary.shelf().map { entry in
                var entry = entry
                if caseName == "none" { entry.item.progressPercent = nil }
                if caseName == "off" && SampleWall.offline.contains(entry.key) { entry.item.available = false }
                if caseName == "text" && SampleWall.withoutPoster.contains(entry.key) { entry.item.poster = nil }
                return entry
            }
        }
    }

    private var isLarge: Bool { entries.count > 1000 }

    private var scanned: [SampleEntry] {
        let found = Array(entries.prefix(recognized))
        // The last two found have no picture yet.
        return found.enumerated().map { index, entry in
            var entry = entry
            if index >= found.count - 2 && recognized < entries.count { entry.item.poster = nil }
            return entry
        }
    }

    private var progress: ScanProgress? {
        guard caseName == "scan", recognized < entries.count else { return nil }
        return ScanProgress(sourceName: sourceName, recognized: recognized,
                            scannedFiles: recognized + 3, totalFiles: 105)
    }

    func overview() async throws -> LibraryOverview {
        if failures > 0 {
            failures -= 1
            throw LibraryError.unavailable
        }
        if caseName.hasPrefix("nosource") { return LibraryOverview(hasSources: false) }
        var overview = LibraryOverview(hasSources: true)
        if caseName == "unk" {
            overview.unrecognized = UnrecognizedSummary(sourceId: 2, sourceName: "客厅 NAS", folder: "影音", videoCount: 38)
            return overview
        }
        let shown = caseName == "scan" ? scanned : entries
        if isLarge || caseName == "scan" {
            overview.allCount = shown.count
            overview.movieCount = shown.filter { $0.category == .movie }.count
            overview.showCount = shown.filter { $0.category == .show }.count
            overview.animationCount = shown.filter { $0.category == .animation }.count
        } else {
            (overview.allCount, overview.movieCount, overview.showCount, overview.animationCount) = (214, 128, 61, 25)
        }
        let years = Dictionary(grouping: shown.compactMap { $0.item.year.map(Int.init) }, by: { $0 })
        overview.years = years.map { YearCount(year: $0.key, count: $0.value.count) }.sorted { $0.year > $1.year }
        let genres = SampleWall.titles.map(\.genre).reduce(into: [String]()) { list, genre in
            if !list.contains(genre) { list.append(genre) }
        }
        overview.genres = genres.compactMap { genre in
            let count = shown.filter { $0.item.genres.contains(genre) }.count
            return count > 0 ? GenreCount(genre: genre, count: count) : nil
        }
        if caseName == "off" {
            overview.offlineSources = [OfflineSource(sourceId: 3, name: "老家 WebDAV", affectedCount: 38)]
        }
        overview.scan = progress
        return overview
    }

    private func wall(_ query: WallQuery) -> [WallItem] {
        if caseName == "unk" || caseName.hasPrefix("nosource") { return [] }
        if caseName == "scan" {
            // Discovery order.
            return scanned.filter { $0.matches(query) }.map(\.item)
        }
        if let cache, cache.query == query { return cache.items }
        let items = SampleLibrary.sorted(entries.filter { $0.matches(query) }, query: query).map(\.item)
        cache = (query, items)
        return items
    }

    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        let items = wall(query)
        let start = min(max(0, offset), items.count)
        let end = min(start + max(0, limit), items.count)
        var shown = Array(items[start..<end])
        if query.posterBadges {
            for index in shown.indices {
                if case .asset(let name) = shown[index].poster {
                    shown[index].badges = SampleQuality.posters[name.replacingOccurrences(of: "art_", with: "")] ?? []
                }
            }
        }
        return WallPage(items: shown, total: items.count, revision: revision)
    }

    func sections(_ query: WallQuery) async throws -> [WallSection] {
        WallSectioning.sections(for: wall(query), sort: query.sort, calendar: .current)
    }

    func continueWatching(limit: Int) async throws -> [ContinueItem] {
        if ["none", "text", "unk", "nosource", "nosources", "scan"].contains(caseName) { return [] }
        let calendar = Calendar.current
        let lastNight = calendar.date(byAdding: .day, value: -1, to: calendar.startOfDay(for: now))
            .flatMap { calendar.date(byAdding: .hour, value: 21, to: $0) } ?? now
        let stamp = Int64(lastNight.timeIntervalSince1970)
        var items = [
            continueItem("fog", position: 4_360_000, duration: 7_120_000, at: stamp, fileId: 1001),
            continueItem("signal", position: 1_620_000, duration: 3_000_000, at: stamp - 100, episode: 4),
            continueItem("lantern", position: 1_025_000, duration: 1_385_000, at: stamp - 200, episode: 6),
            continueItem("booth", position: 1_067_000, duration: 5_927_000, at: stamp - 300),
            continueItem("route", position: 2_694_000, duration: 6_414_000, at: stamp - 400),
        ]
        items[0].pauseFrame = .asset("art_fog")
        if caseName == "next" {
            // Two shows whose last episode was finished; only the first says
            // which one that was.
            var first = continueItem("signal", position: 0, duration: 2_880_000, at: stamp,
                                     fileId: 1002, episode: 6)
            first.episode?.seasonNumber = 2
            first.previousEpisodeNumber = 5
            items[1] = continueItem("lantern", position: 0, duration: 2_880_000, at: stamp - 100, episode: 6)
            items[0] = first
            items.remove(at: 2)
        }
        return Array(items.prefix(limit))
    }

    private func continueItem(_ key: String, position: UInt64, duration: UInt64, at stamp: Int64,
                              fileId: UInt64 = 0, episode: UInt32? = nil) -> ContinueItem {
        let title = SampleWall.title(key)
        var item = ContinueItem(
            fileId: fileId, available: true, positionMs: position, durationMs: duration,
            lastActivityAtEpochSec: stamp,
            action: PlayAction(kind: .resume, fileId: fileId, startMs: position, available: true)
        )
        item.poster = title.art
        item.backdrop = title.art
        if let episode {
            item.show = Show(id: title.id, title: title.title, originalTitle: title.english,
                             year: UInt16(title.year), overview: nil, rating: title.rating, genres: [title.genre])
            item.episode = Episode(id: title.id * 100 + UInt64(episode), showId: title.id, seasonId: title.id * 10,
                                   seasonNumber: 1, episodeNumber: episode, title: "", originalTitle: nil,
                                   overview: nil, runtimeMs: duration, rating: nil)
            item.still = title.art
        } else {
            item.movie = Movie(id: title.id, title: title.title, originalTitle: title.english,
                               year: UInt16(title.year), overview: nil, runtimeMs: duration,
                               rating: title.rating, genres: [title.genre])
        }
        return item
    }

    /// The scan finds one more title every couple of seconds.
    nonisolated func updates() -> AsyncStream<LibraryUpdate> {
        AsyncStream { continuation in
            let task = Task {
                guard await self.startsScanning(continuation) else { return }
                try? await Task.sleep(for: .seconds(8))
                while !Task.isCancelled, let update = await self.scanStep() {
                    for item in update { continuation.yield(item) }
                    try? await Task.sleep(for: .seconds(2))
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func startsScanning(_ continuation: AsyncStream<LibraryUpdate>.Continuation) -> Bool {
        listeners.append(continuation)
        return caseName == "scan"
    }

    /// The first source was added: the wall starts filling.
    func sourceAdded(name: String) async {
        guard caseName.hasPrefix("nosource") else { return }
        caseName = "scan"
        sourceName = name
        revision += 1
        for listener in listeners {
            listener.yield(.scan(progress))
            listener.yield(.changed(revision))
        }
    }

    private func scanStep() -> [LibraryUpdate]? {
        guard recognized < entries.count else { return nil }
        recognized += 1
        revision += 1
        return [.scan(progress), .changed(revision)]
    }

    func retryOffline() async {
        try? await Task.sleep(for: .milliseconds(300))
    }
}
#endif
