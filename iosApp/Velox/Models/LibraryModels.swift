import Foundation

nonisolated protocol LibraryClient: Sendable {
    func fetchLibrary() async throws -> [LibraryItem]
    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail
    func fetchShowDetail(id: UInt64) async throws -> ShowDetail
    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail
    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail
    /// Everything known about a file; nil where there is nothing to add to
    /// what a page already has.
    func fileMetadata(fileId: UInt64) async throws -> FileMetadata?
}

nonisolated extension LibraryClient {
    func fileMetadata(fileId: UInt64) async throws -> FileMetadata? { nil }
}

nonisolated enum LibraryError: Error, LocalizedError {
    case unavailable
    case notFound

    var errorDescription: String? {
        switch self {
        case .unavailable: "Library unavailable"
        case .notFound: "Item not found"
        }
    }
}

nonisolated enum MediaType: String, Codable, Hashable, Sendable {
    case movie
    case show
}

nonisolated enum HdrFormat: String, Codable, Hashable, Sendable {
    case sdr = "Sdr"
    case hdr10 = "Hdr10"
    case hdr10Plus = "Hdr10Plus"
    case hlg = "Hlg"
    case dolbyVision = "DolbyVision"
}

nonisolated struct PlaybackProgress: Codable, Hashable, Sendable {
    var positionMs: UInt64
    var durationMs: UInt64
    var watched: Bool
    var fileId: UInt64? = nil
    var updatedAtEpochSec: Int64? = nil

    var ratio: Double {
        guard durationMs > 0 else { return 0 }
        return min(1, max(0, Double(positionMs) / Double(durationMs)))
    }

    var isEffectivelyWatched: Bool {
        watched || ratio >= 0.90
    }

    var remainingMs: UInt64 {
        durationMs > positionMs ? durationMs - positionMs : 0
    }
}

nonisolated enum PlaybackRule {
    static let minimumResumeMs: UInt64 = 60_000

    static func isInProgress(positionMs: UInt64, durationMs: UInt64) -> Bool {
        guard durationMs > 0 else { return false }
        return positionMs >= minimumResumeMs && Double(positionMs) < Double(durationMs) * 0.90
    }

    static func isInProgress(_ progress: PlaybackProgress?) -> Bool {
        guard let progress else { return false }
        return isInProgress(positionMs: progress.positionMs, durationMs: progress.durationMs)
    }

    static func isFinished(_ progress: PlaybackProgress?) -> Bool {
        guard let progress else { return false }
        return progress.isEffectivelyWatched && !isInProgress(progress)
    }

    static func resumeStart(positionMs: UInt64?, durationMs: UInt64) -> UInt64 {
        guard let positionMs, isInProgress(positionMs: positionMs, durationMs: durationMs) else { return 0 }
        return positionMs
    }

    enum Action: Equatable {
        case play
        case resume(UInt64)
        case replay
    }

    static func action(resumePositionMs: UInt64?, durationMs: UInt64, watched: Bool) -> Action {
        let start = resumeStart(positionMs: resumePositionMs, durationMs: durationMs)
        if start > 0 { return .resume(start) }
        return watched ? .replay : .play
    }
}

nonisolated struct FileMetadata: Codable, Hashable, Sendable {
    var sizeBytes: UInt64
    var durationMs: UInt64?
    var width: UInt32?
    var height: UInt32?
    var videoCodec: String?
    var hdrFormat: HdrFormat?
    var audioCodec: String?
    var audioChannels: UInt32?
}

nonisolated struct LibraryFile: Codable, Hashable, Sendable {
    var id: UInt64
    var sourceId: UInt64
    var locator: String
    var metadata: FileMetadata

    var fileName: String { locator.split(separator: "/").last.map(String.init) ?? locator }
}

nonisolated enum ResolutionBucket: String, Codable, Hashable, Sendable {
    case sd, hd720, fullHd1080, qhd1440, uhd4K
}

/// One audio, video or subtitle track of a file.
nonisolated struct MediaTrack: Codable, Hashable, Sendable {
    enum Kind: String, Codable, Hashable, Sendable { case video, audio, subtitle }

    var kind: Kind
    var language: String? = nil
    var title: String? = nil
    var codec: String? = nil
    var profile: String? = nil
    var channels: UInt32? = nil
    var isDefault = false
    var isForced = false
    var isExternal = false
}

nonisolated struct MediaQuality: Codable, Hashable, Sendable, Identifiable {
    var id: String
    var bitrateMbps: Double
    var labelKey: String?
    var directPlay: Bool
}

nonisolated struct MovieVersion: Codable, Hashable, Sendable {
    var file: LibraryFile
    var sourceName: String
    var sourceAvailable: Bool
    var available: Bool
    var manualLink: Bool
    var resumePositionMs: UInt64? = nil
    var qualities: [MediaQuality] = []
    var fileName: String? = nil
    var folder: String? = nil
    /// Which part this is, for a movie split over several files.
    var part: UInt32? = nil
    var resolution: ResolutionBucket? = nil
    var hasAtmos = false
    var bitRateBps: UInt64? = nil
    var tracks: [MediaTrack] = []
    var durationMs: UInt64? = nil
    var badges: [QualityBadge] = []

    var hasMultipleQualities: Bool { qualities.count > 1 }
}

nonisolated struct Person: Codable, Hashable, Sendable {
    var id: UInt64
    var name: String
}

nonisolated struct Credit: Codable, Hashable, Sendable {
    var person: Person
    var role: String
    var department: String?
    var character: String?
    var order: Int64
}

nonisolated struct Movie: Codable, Hashable, Sendable {
    var id: UInt64
    var title: String
    var originalTitle: String?
    var year: UInt16?
    var overview: String?
    var runtimeMs: UInt64?
    var rating: Double?
    var genres: [String]
}

nonisolated struct MovieDetail: Codable, Hashable, Sendable {
    var movie: Movie
    var versions: [MovieVersion]
    var people: [Credit]
    var progress: PlaybackProgress?
    // Fields not yet exposed by crates/velox-model/src/library.rs.
    var backdropImage: ImageRef?
    var posterImage: ImageRef?
    var titleLogoImage: ImageRef?
    var audioSummaryKey: String?
    var subtitleSummaryKey: String?
}

nonisolated struct Show: Codable, Hashable, Sendable {
    var id: UInt64
    var title: String
    var originalTitle: String?
    var year: UInt16?
    var overview: String?
    var rating: Double?
    var genres: [String]
}

nonisolated struct Episode: Codable, Hashable, Sendable {
    var id: UInt64
    var showId: UInt64
    var seasonId: UInt64
    var seasonNumber: UInt32
    var episodeNumber: UInt32
    var title: String
    var originalTitle: String?
    var overview: String?
    var runtimeMs: UInt64?
    var rating: Double?
}

nonisolated struct EpisodeWithProgress: Codable, Hashable, Sendable {
    var episode: Episode
    var progress: PlaybackProgress?
    var available: Bool
    var fileId: UInt64? = nil
    var stillImage: ImageRef? = nil
    var file: LibraryFile? = nil
    var sourceName: String? = nil
    var fileName: String? = nil
    var folder: String? = nil
    var part: UInt32? = nil
    var resolution: ResolutionBucket? = nil
    var hasAtmos = false
    var bitRateBps: UInt64? = nil
    var tracks: [MediaTrack] = []
    var sourceAvailable = true
    var durationMs: UInt64? = nil
}

nonisolated struct Season: Codable, Hashable, Sendable {
    var id: UInt64
    var showId: UInt64
    var seasonNumber: UInt32
    var title: String?
    var overview: String?
}

nonisolated struct SeasonDetail: Codable, Hashable, Sendable {
    var season: Season
    var episodes: [EpisodeWithProgress]
}

nonisolated struct NextUp: Codable, Hashable, Sendable {
    var seasonId: UInt64
    var episodeId: UInt64
    var seasonNumber: UInt32
    var episodeNumber: UInt32
    var fileId: UInt64?
    var startMs: UInt64
    var inProgress: Bool
    var available: Bool
}

nonisolated struct ShowDetail: Codable, Hashable, Sendable {
    var show: Show
    var seasons: [SeasonDetail]
    var people: [Credit]
    var nextUp: NextUp? = nil
    var badges: [QualityBadge] = []
    // Fields not yet exposed by crates/velox-model/src/library.rs.
    var backdropImage: ImageRef?
    var posterImage: ImageRef?
    var titleLogoImage: ImageRef?
}

nonisolated struct LibraryItem: Codable, Hashable, Identifiable, Sendable {
    var mediaType: MediaType
    var id: UInt64
    var title: String
    var originalTitle: String?
    var year: UInt16?
    var watched: Bool
    var available: Bool
    // Missing from LibraryItem in library.rs: cached poster reference.
    var posterImage: ImageRef?
}

nonisolated struct ContinueWatchingItem: Codable, Hashable, Sendable {
    var movie: Movie?
    var show: Show?
    var episode: Episode?
    var available: Bool
    var positionMs: UInt64
    var durationMs: UInt64
    var updatedAtEpochSec: Int64
    // Missing from ContinueWatchingItem in library.rs: cached artwork reference.
    var posterImage: ImageRef?
    var fileId: UInt64? = nil
}

nonisolated struct PlayerContext: Hashable, Sendable {
    var title: String
    var startMs: UInt64
    var qualityLabelKey: String?
    /// What to hand the player; nil on sample screens.
    var target: PlayTarget? = nil
    var file: PlayFileHint? = nil
    var localFilePath: String? = nil
    /// Start at the beginning, whatever was watched before.
    var fromStart = false
    /// Whether the picture is taller than wide, where the library knows.
    var videoIsUpright: Bool? = nil
    /// The show of an episode.
    var showTitle: String? = nil
}

nonisolated struct LibraryMoreActions: OptionSet, Sendable {
    let rawValue: Int
    static let rematch = LibraryMoreActions(rawValue: 1 << 0)
    static let showInSource = LibraryMoreActions(rawValue: 1 << 1)
}

nonisolated enum CastCuration {
    static func actors(from people: [Credit], limit: Int = 20) -> [Credit] {
        var seen = Set<UInt64>()
        var result: [Credit] = []
        for credit in people.sorted(by: { $0.order < $1.order }) {
            guard credit.role.lowercased() == "cast" else { continue }
            guard seen.insert(credit.person.id).inserted else { continue }
            result.append(credit)
            if result.count >= limit { break }
        }
        return result
    }
}

/// The season a show page stays on while the show changes under it.
nonisolated enum SeasonSelection {
    /// The one already chosen while it still exists; otherwise the season of
    /// the episode up next, or the first.
    static func resolved(current: UInt64?, in detail: ShowDetail) -> UInt64 {
        let ids = detail.seasons.map(\.season.id)
        if let current, ids.contains(current) { return current }
        if let next = detail.nextUp?.seasonId, ids.contains(next) { return next }
        return ids.first ?? 0
    }
}

nonisolated enum VersionSelection {
    static func qualityScore(_ version: MovieVersion) -> Double {
        let metadata = version.file.metadata
        let pixels = Double(metadata.width ?? 0) * Double(metadata.height ?? 0)
        let hdr: Double
        switch metadata.hdrFormat {
        case .dolbyVision: hdr = 5
        case .hdr10Plus: hdr = 4
        case .hdr10: hdr = 3
        case .hlg: hdr = 2
        case .sdr, .none: hdr = 1
        }
        let bitrate = version.qualities.map(\.bitrateMbps).max()
            ?? version.bitRateBps.map { Double($0) / 1_000_000 } ?? 0
        return pixels + hdr * 1_000_000 + bitrate * 10
    }

    static func bestAvailable(in versions: [MovieVersion]) -> MovieVersion? {
        versions.filter(\.available).max { qualityScore($0) < qualityScore($1) }
    }

    static func resolvedVersionId(versions: [MovieVersion], progressFileId: UInt64?, currentId: UInt64?) -> UInt64? {
        if let currentId, let current = versions.first(where: { $0.file.id == currentId }), current.available {
            return current.file.id
        }
        if let best = bestAvailable(in: versions) {
            return best.file.id
        }
        if let currentId, versions.contains(where: { $0.file.id == currentId }) {
            return currentId
        }
        return versions.first?.file.id
    }

    static func preferredInitialId(versions: [MovieVersion], progressFileId: UInt64?) -> UInt64? {
        if let progressFileId, let match = versions.first(where: { $0.file.id == progressFileId && $0.available }) {
            return match.file.id
        }
        if let best = bestAvailable(in: versions) { return best.file.id }
        return versions.first?.file.id
    }
}

nonisolated struct EmptyLibraryClient: LibraryClient {
    func fetchLibrary() async throws -> [LibraryItem] { [] }
    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail { throw LibraryError.notFound }
    func fetchShowDetail(id: UInt64) async throws -> ShowDetail { throw LibraryError.notFound }
    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail { throw LibraryError.notFound }
    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail { throw LibraryError.notFound }
}

nonisolated enum LibraryRoute: Hashable, Sendable {
    case movie(UInt64)
    case show(UInt64)
    case player(PlayerContext)
}

// Files a page asks the core to read before the rest of the library. The core
// ignores those it has already read.
nonisolated extension MovieDetail {
    var filesLackingMediaInfo: [UInt64] {
        versions.filter { $0.file.metadata.durationMs == nil || $0.file.metadata.width == nil }
            .map(\.file.id)
    }
}

nonisolated extension ShowDetail {
    /// The season the page opens on comes first. The core remembers 200.
    var filesLackingMediaInfo: [UInt64] {
        let opened = seasons.first { $0.season.id == nextUp?.seasonId } ?? seasons.first
        let ordered = seasons.filter { $0.season.id == opened?.season.id }
            + seasons.filter { $0.season.id != opened?.season.id }
        let lacking = ordered.flatMap(\.episodes)
            .filter { $0.durationMs == nil || $0.resolution == nil }
            .compactMap(\.fileId)
        return Array(lacking.prefix(200))
    }
}
