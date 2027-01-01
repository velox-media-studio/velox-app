import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

#if canImport(SQLite3)
import SQLite3
#endif

/// A track as the core would have read it from a file header.
nonisolated struct FixtureTrack {
    var kind: String
    var codec: String
    var language: String
    var channels: Int?

    static func audio(_ codec: String, _ language: String, _ channels: Int) -> FixtureTrack {
        FixtureTrack(kind: "audio", codec: codec, language: language, channels: channels)
    }

    static func subtitle(_ language: String) -> FixtureTrack {
        FixtureTrack(kind: "subtitle", codec: "subrip", language: language)
    }
}

/// A 1x1 picture.
nonisolated let tinyPicture = Data(base64Encoded:
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpiQAAAAABJRU5ErkJggg==")!

nonisolated struct FixtureMovie {
    var title: String
    var year: Int
    var rating: Double
    var genres: [String]
    var width: UInt64 = 1920
    var height: UInt64 = 1080
    var hdr = false
    var tracks: [FixtureTrack] = []

    static let amber = FixtureMovie(
        title: "Amber Lantern", year: 2019, rating: 8.1, genres: ["Drama"], width: 3840,
        height: 2160, hdr: true,
        tracks: [
            .audio("truehd", "en", 8), .audio("eac3", "zh", 6),
            .subtitle("zh-Hans"), .subtitle("en"),
        ])
    static let brass = FixtureMovie(title: "Brass Orchard", year: 2022, rating: 6.4, genres: ["Comedy"])
    static let cinder = FixtureMovie(
        title: "Cinder Atlas", year: 2021, rating: 9.0, genres: ["Animation", "Drama"],
        width: 1280, height: 720)
    static let dapple = FixtureMovie(title: "Dapple Station", year: 2015, rating: 7.2, genres: ["Drama"])

    var nfo: String {
        "<movie><title>\(title)</title><year>\(year)</year><rating>\(rating)</rating>"
            + genres.map { "<genre>\($0)</genre>" }.joined() + "</movie>"
    }
}

/// Writes `data` and pads the file, sparsely, to the size that counts as a video.
nonisolated func writeVideo(_ data: Data, to url: URL) throws {
    try data.write(to: url)
    let handle = try FileHandle(forWritingTo: url)
    try handle.truncate(atOffset: 4 * 1024 * 1024)
    try handle.close()
}

/// Two sources: `films`, with a movie per folder, and `series`, with one show
/// of two seasons. `Camera/loose.mkv` has no NFO and stays out of the library,
/// as anything in a camera folder does.
@MainActor
final class LibraryFixture {
    let sandbox: Sandbox
    let films: URL
    let series: URL
    var host: CoreHost
    var services: CoreServices
    var filmsId: UInt64 = 0
    var seriesId: UInt64 = 0
    /// Titles in the order they were added, over a second apart.
    static let addOrder = ["Dapple Station", "Brass Orchard", "Harbor Lights", "Amber Lantern", "Cinder Atlas"]

    var browse: CoreLibraryBrowseClient { CoreLibraryBrowseClient(host: host) }
    var details: CoreLibraryClient { CoreLibraryClient(host: host) }

    private init(sandbox: Sandbox, host: CoreHost, services: CoreServices) throws {
        self.sandbox = sandbox
        self.host = host
        self.services = services
        films = try sandbox.folder("films")
        series = try sandbox.folder("series")
    }

    static func make() async throws -> LibraryFixture {
        let sandbox = try Sandbox()
        let (host, services) = try await openHost(sandbox)
        let fixture = try LibraryFixture(sandbox: sandbox, host: host, services: services)
        try fixture.write(.dapple)
        fixture.filmsId = try await fixture.add(fixture.films, kind: .movie)
        try await fixture.scan(fixture.filmsId)
        try await fixture.pause()
        try fixture.write(.brass)
        try await fixture.scan(fixture.filmsId)
        try await fixture.pause()
        try fixture.writeShow()
        fixture.seriesId = try await fixture.add(fixture.series, kind: .show)
        try await fixture.scan(fixture.seriesId)
        for movie in [FixtureMovie.amber, .cinder] {
            try await fixture.pause()
            try fixture.write(movie)
            try await fixture.scan(fixture.filmsId)
        }
        let camera = fixture.films.appendingPathComponent("Camera", isDirectory: true)
        try FileManager.default.createDirectory(at: camera, withIntermediateDirectories: true)
        try writeVideo(Data(), to: camera.appendingPathComponent("loose.mkv"))
        try await fixture.scan(fixture.filmsId)
        return fixture
    }

    func remove() {
        host.shutdown()
        sandbox.remove()
    }

    private func pause() async throws {
        try await Task.sleep(for: .milliseconds(1100))
    }

    func write(_ movie: FixtureMovie) throws {
        let folder = films.appendingPathComponent(movie.title, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try writeVideo(Data(), to: folder.appendingPathComponent(movie.title + ".mkv"))
        try Data(movie.nfo.utf8).write(to: folder.appendingPathComponent(movie.title + ".nfo"))
        for picture in ["poster.jpg", "fanart.jpg"] {
            try tinyPicture.write(to: folder.appendingPathComponent(picture))
        }
    }

    private func writeShow() throws {
        let show = series.appendingPathComponent("Harbor Lights", isDirectory: true)
        try FileManager.default.createDirectory(at: show, withIntermediateDirectories: true)
        try Data("<tvshow><title>Harbor Lights</title><year>2020</year><rating>7.8</rating><genre>Drama</genre></tvshow>".utf8)
            .write(to: show.appendingPathComponent("tvshow.nfo"))
        try tinyPicture.write(to: show.appendingPathComponent("poster.jpg"))
        for season in 1...2 {
            let folder = show.appendingPathComponent("Season \(season)", isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            for episode in 1...2 {
                let name = "Harbor Lights S0\(season)E0\(episode)"
                try writeVideo(Data(), to: folder.appendingPathComponent(name + ".mkv"))
                let nfo = "<episodedetails><title>Part \(season).\(episode)</title>"
                    + "<season>\(season)</season><episode>\(episode)</episode></episodedetails>"
                try Data(nfo.utf8).write(to: folder.appendingPathComponent(name + ".nfo"))
            }
        }
    }

    private func add(_ folder: URL, kind: FfiFolderKind) async throws -> UInt64 {
        let address = try host.folders.add(folder)
        let draft = try await services.sources.startConnect(draft: localDraft(address)).result()
        let source = try await draft.save(
            name: folder.lastPathComponent, checkOnOpen: false, selections: [])
        try await services.library.setFolderInLibrary(
            sourceId: source.id, path: "", included: true, kind: kind)
        return source.id
    }

    func scan(_ source: UInt64) async throws {
        try await scanAndWait(source, host, services)
    }

    /// Items by title.
    func items() async throws -> [String: WallItem] {
        let page = try await browse.page(WallQuery(sort: .title, direction: .ascending), offset: 0, limit: 100)
        return Dictionary(uniqueKeysWithValues: page.items.map { ($0.title, $0) })
    }

    /// Records how far a file was played, as a player would.
    func setProgress(file: UInt64, positionMs: UInt64, durationMs: UInt64, watched: Bool = false) async throws {
        let now = Int64(Date().timeIntervalSince1970)
        try await services.library.undoWatchedChange(change: FfiWatchedChange(previous: [
            FfiWatchedFileState(fileId: file, state: FfiPlayState(
                fileId: file, positionMs: positionMs, durationMs: durationMs, watched: watched,
                lastPlayedAtEpochSec: now, updatedAtEpochSec: now)),
        ]))
    }

    #if canImport(SQLite3)
    /// Rewrites when a movie was added, which the core offers no call for.
    func setAdded(movie: UInt64, epoch: Int64) async throws {
        try await edit("UPDATE movies SET added_at_epoch_sec = \(epoch) WHERE id = \(movie)")
    }

    /// Records what reading the file headers would find. The core reads them
    /// only to match a title by its length, which needs the network.
    func writeProbes() async throws {
        var statements: [String] = []
        func probe(_ pattern: String, _ width: UInt64, _ height: UInt64, _ hdr: Bool,
                   _ seconds: Int, _ tracks: [FixtureTrack]) {
            statements.append(
                "UPDATE files SET width = \(width), height = \(height), "
                    + "hdr_format = '\(hdr ? "hdr10" : "sdr")', duration_ms = \(seconds * 1000), "
                    + "probed = 1 WHERE locator LIKE '\(pattern)'")
            for (index, track) in tracks.enumerated() {
                statements.append(
                    "INSERT INTO file_tracks (file_id, kind, ordering, stream_index, language, codec, channels) "
                        + "SELECT id, '\(track.kind)', \(index), \(index + 1), '\(track.language)', "
                        + "'\(track.codec)', \(track.channels.map(String.init) ?? "NULL") "
                        + "FROM files WHERE locator LIKE '\(pattern)'")
            }
        }
        for movie in [FixtureMovie.amber, .brass, .cinder, .dapple] {
            probe("\(movie.title)/\(movie.title).mkv", movie.width, movie.height, movie.hdr, 6000, movie.tracks)
        }
        probe("Harbor Lights/%.mkv", 1920, 1080, false, 1800, [.audio("aac", "en", 2), .subtitle("en")])
        try await edit(statements.joined(separator: "; "))
    }

    /// Changes the database while the core is closed.
    private func edit(_ sql: String) async throws {
        host.shutdown()
        var database: OpaquePointer?
        #expect(sqlite3_open(sandbox.settings.databaseURL.path, &database) == SQLITE_OK)
        #expect(sqlite3_exec(database, sql, nil, nil, nil) == SQLITE_OK)
        sqlite3_close(database)
        (host, services) = try await openHost(sandbox)
    }
    #endif
}

@MainActor
func scanAndWait(_ source: UInt64, _ host: CoreHost, _ services: CoreServices) async throws {
    let states = Recorder(host.events.scanChanges())
    try services.core.startScan(sourceId: source, path: nil)
    try await eventually("scan of source \(source)", within: 300) {
        states.values.contains { $0.sourceId == source && $0.phase.isFinal }
    }
}
