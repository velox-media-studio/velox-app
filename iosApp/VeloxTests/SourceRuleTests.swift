// History, scrolling, the rail, file names and the sample client's slow cases.
// Foundation only.
import Foundation
import Observation
import Testing
@testable import Velox

@Suite("Partly watched files")
struct FolderResumeTests {
    /// Less than a minute in, or nine tenths through, is not being watched.
    @Test(arguments: [(2_000, nil), (59_999, nil), (60_000, 60_000), (161_999, 161_999), (162_000, nil)])
    func onlyAStartedFileShowsWhereItStopped(position: UInt64, shown: UInt64?) {
        var entry = FolderEntry(name: "a.mp4", path: "a.mp4", isFolder: false)
        entry.progress = PlayState(fileId: 1, positionMs: position, durationMs: 180_000, watched: false)
        #expect(entry.resumeMs == shown)
        #expect((entry.progressFraction == nil) == (shown == nil))
    }
}

@Suite("Back and forward")
struct SourceHistoryTests {
    private func route(_ path: String) -> SourceRoute { .folder(FolderRef(sourceId: 1, path: path)) }

    @Test func eachStepKeepsItsIdentityAndOnlyTwentyAreKept() {
        var history = SourceHistory()
        history.push(route("a"))
        let first = history.step
        history.push(route("b"))
        history.back()
        #expect(history.step == first)

        for n in 0..<30 { history.push(route("f\(n)")) }
        #expect(history.steps.count == 20)
        #expect(history.current == route("f29"))
        #expect(Set(history.steps.map(\.id)).count == 20)
        history.back()
        #expect(history.current == route("f28"))
    }
}

@MainActor
@Suite("Large folders")
struct FolderScrollTests {
    private nonisolated final class Flag: @unchecked Sendable { var fired = false }

    @Test func rowsAreOnlyToldWhenTheTopRowChanges() {
        let scroll = FolderScroll()
        scroll.move(to: 100, rowHeight: 74)
        let rows = Flag()
        let rail = Flag()
        withObservationTracking { _ = scroll.firstRow } onChange: { rows.fired = true }
        withObservationTracking { _ = scroll.offset } onChange: { rail.fired = true }
        scroll.move(to: 140, rowHeight: 74)
        #expect(rail.fired)
        #expect(!rows.fired)
        scroll.move(to: 150, rowHeight: 74)
        #expect(rows.fired)
        #expect(scroll.firstRow == 2)
    }
}

@Suite("Fast-scroll rail")
struct RailTests {
    private let utc = TimeZone(identifier: "UTC")!
    private let zh = Locale(identifier: "zh-Hans")
    /// 2020-01-01 and a year.
    private let start: Int64 = 1_577_836_800
    private let year: Int64 = 31_622_400

    private func files(_ count: Int, _ make: (Int) -> (String, Int64)) -> [FolderEntry] {
        (0..<count).map { i in
            let (name, date) = make(i)
            return videoEntry(name, modified: date)
        }
    }

    @Test func initialsNeedThreeThatDoNotComeBack() {
        let three = files(300) { (["a", "b", "c"][$0 / 100] + "\($0)", start) }
        #expect(RailScale.ofNames(three, timeZone: utc) == .initials)
        let two = files(300) { (["a", "b"][$0 / 150] + "\($0)", start) }
        #expect(RailScale.ofNames(two, timeZone: utc) == .plain)
        let split = files(300) { (["a", "b", "c", "a"][$0 / 75] + "\($0)", start) }
        #expect(RailScale.ofNames(split, timeZone: utc) == .plain)
    }

    @Test(arguments: [Int64(1), -1])
    func yearsWhenDatesRunWithTheNames(direction: Int64) {
        let entries = files(300) { ("VID_\($0)", start + 4 * year + direction * Int64($0) * year / 100) }
        #expect(RailScale.ofNames(entries, timeZone: utc) == .years)
    }

    @Test func noScaleWhenDatesJumpOrStayInOneYear() {
        let mixed = files(300) { ("VID_\($0)", start + Int64($0 % 7) * year) }
        #expect(RailScale.ofNames(mixed, timeZone: utc) == .plain)
        let oneYear = files(300) { ("VID_\($0)", start + Int64($0) * 60) }
        #expect(RailScale.ofNames(oneYear, timeZone: utc) == .plain)
    }

    @Test func theBubbleSaysTheSameKindOfThingAsTheScale() {
        let entry = videoEntry("VID_20240703_120000.mp4", modified: 1_720_008_000)
        func text(_ scale: RailScale, _ detailed: Bool) -> String {
            RailLabel.text(
                for: entry, field: .name, scale: scale, detailed: detailed, locale: zh, timeZone: utc
            )
        }
        #expect(text(.initials, true) == "V")
        #expect(text(.years, false) == "2024")
        #expect(text(.years, true) == "2024 年 7 月")
        #expect(text(.plain, false) == "")
        #expect(text(.plain, true) == "VID_20240703")
    }
}

@Suite("File names and tags")
struct FileNameTests {
    @Test(arguments: [
        ("剧 第05集.mkv", "第05集"), ("剧 第5话.mkv", "第5话"), ("劇 第5話.mkv", "第5話"),
        ("Show.EP05.1080p.mkv", "EP05"), ("Show E05.mkv", "E05"), ("Show [05][1080p].mkv", "[05]"),
        ("Show - 05.mkv", " - 05"), ("Show.S01E02.mkv", "S01E02"), ("片.花絮.3.mkv", ".花絮.3"),
    ])
    func episodeNumbersAreKept(name: String, key: String) {
        #expect(FileNameParts(name).key == key)
    }

    @Test(arguments: [
        "Film.2024.1080p.mkv", "Film [2024].mkv", "Film [1080].mkv", "Film [720].mkv",
        "Film - 2160 .mkv", "Film - 720 .mkv", "FILE05.mkv",
    ])
    func yearsAndPictureSizesAreNotEpisodes(name: String) {
        #expect(FileNameParts(name).key == "")
    }

    @Test(arguments: [
        ("a.2160p.mkv", [FileBadge.uhd]), ("a 4k.mkv", [.uhd]), ("a_UHD_b.mkv", [.uhd]),
        ("a_4K60_HDR.mkv", [.uhd, .hdr]), ("a.DV.mkv", [.dolbyVision]), ("a DoVi HDR.mkv", [.dolbyVision]),
        ("a.HDR10+.mkv", [.hdr]), ("a.hdr10.mkv", [.hdr]), ("a-HLG.mkv", [.hdr]),
        ("Advent.HDRip.4Kids.mkv", []), ("tape.dv", []),
    ])
    func tagsCountAsWholeWords(name: String, badges: [FileBadge]) {
        #expect(FileBadge.badges(in: name) == badges)
    }

    @Test func playFromStartIsOfferedOnlyWithProgress() {
        var entry = videoEntry("a.mkv")
        #expect(!entry.offersPlayFromStart)
        entry.progress = PlayState(fileId: 0, positionMs: 65_000, durationMs: 180_000, watched: false)
        #expect(entry.offersPlayFromStart)
        entry.watched = true
        #expect(!entry.offersPlayFromStart)
    }
}

@Suite("Sample client slow cases")
struct SampleClientTests {
    private let movies = FolderRef(sourceId: SampleSourcesClient.nasID, path: "影音/电影")

    private func read(_ name: String) async throws -> [FolderSnapshot] {
        let client = SampleSourcesClient(caseName: name)
        let listing = client.openFolder(movies, order: FolderOrder(), showAll: false)
        #expect(client.activity.reading == 1)
        var all: [FolderSnapshot] = []
        while let next = try await listing.next() { all.append(next) }
        #expect(client.activity == .init(reading: 0, reads: 1, counting: 0))
        return all
    }

    @Test func slowGrowsFromNothing() async throws {
        let all = try await read("slow")
        #expect(all.map(\.complete) == [false, false, true])
        #expect(all[0].entries.isEmpty)
        #expect(all[1].entries.count < all[2].entries.count)
    }

    @Test func slowCachedShowsOldContentFirst() async throws {
        let all = try await read("slowcached")
        #expect(all.map(\.stale) == [true, false])
        #expect(all.map(\.refreshProblem) == [nil, nil])
    }

    @Test func slowOfflineEndsWithAProblem() async throws {
        let all = try await read("slowoffline")
        #expect(all.map(\.refreshProblem) == [nil, .offline])
        #expect(all.map(\.stale) == [true, true])
    }

    @Test func countsAreCounted() async throws {
        let client = SampleSourcesClient()
        let counts = client.summarize(source: movies.sourceId, paths: ["影音/电影"])
        #expect(client.activity.counting == 1)
        while try await counts.next() != nil {}
        #expect(client.activity.counting == 0)
        client.summarize(source: movies.sourceId, paths: ["影音/电影"]).cancel()
        #expect(client.activity.counting == 0)
    }
}

@Suite("Names shown in full")
struct WrappableNameTests {
    private let gap = "\u{200B}"

    @Test func theExtensionStaysWithTheWordBeforeIt() {
        #expect(FileNameParts.wrappable("Film.7.1.mkv") == "Film.\(gap)7.1.mkv")
        #expect(FileNameParts.wrappable("Film.2025.2160p.mkv") == "Film.\(gap)2025.\(gap)2160p.mkv")
        #expect(FileNameParts.wrappable("a_b") == "a_\(gap)b")
    }
}
