import Foundation

// What the library page reads. Field names follow the records in
// crates/velox-ffi/src/library/types.rs without their `Ffi` prefix, so a
// client backed by the core only has to copy values across.
//
// This file and the other LibraryBrowse files in Models stay free of SwiftUI
// and the generated bindings so their logic can be tested on any platform.

/// Where the library page gets its data.
nonisolated protocol LibraryBrowseClient: Sendable {
    /// Counts per category, the years and genres there are, which sources are
    /// offline and whether there is any source at all.
    func overview() async throws -> LibraryOverview
    /// One page of the wall, with the total and the revision it was read at.
    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage
    /// The labels the scrubber shows and the item each one starts at.
    func sections(_ query: WallQuery) async throws -> [WallSection]
    func continueWatching(limit: Int) async throws -> [ContinueItem]
    func updates() -> AsyncStream<LibraryUpdate>
    /// Tries the offline sources again.
    func retryOffline() async
}

// MARK: - Images

/// Every picture the page draws.
nonisolated enum ImageRef: Codable, Hashable, Sendable {
    /// A named image in the app's asset catalog.
    case asset(String)
    /// An image id of the core.
    case core(UInt64)
}

// MARK: - Query

/// The categories do not overlap: movies, shows and animation add up to all.
/// Animation is anything with the animation genre, whether a movie or a show.
nonisolated enum WallCategory: String, CaseIterable, Hashable, Sendable {
    case all, movie, show, animation
}

nonisolated enum WallSort: String, CaseIterable, Hashable, Sendable {
    case addedAt, title, year, rating

    /// Newest first, A to Z, newest year first, highest rating first.
    var defaultDirection: SortDirection {
        self == .title ? .ascending : .descending
    }
}

nonisolated enum SortDirection: String, Hashable, Sendable {
    case ascending, descending

    var reversed: SortDirection { self == .ascending ? .descending : .ascending }
}

nonisolated struct WallQuery: Hashable, Sendable {
    var category: WallCategory = .all
    var unwatched = false
    /// Added a long while ago and never played.
    var longUnwatched = false
    var uhd4K = false
    var hdr = false
    var year: Int?
    var genre: String?
    var sort: WallSort = .addedAt
    var direction: SortDirection = .descending
    /// Whether cards are to carry their quality badges.
    var posterBadges = false

    /// A category or any filter narrows the wall; sorting does not.
    var isFiltered: Bool {
        category != .all || unwatched || longUnwatched || uhd4K || hdr || year != nil || genre != nil
    }

    /// The same sorting with every category and filter removed.
    var cleared: WallQuery {
        WallQuery(sort: sort, direction: direction, posterBadges: posterBadges)
    }
}

// MARK: - Wall

nonisolated struct WallItemKey: Hashable, Sendable {
    var mediaType: MediaType
    var id: UInt64
}

/// `FfiLibraryItem`.
nonisolated struct WallItem: Hashable, Sendable {
    var mediaType: MediaType
    var id: UInt64
    var title: String
    var originalTitle: String?
    var year: UInt16?
    var overview: String?
    var rating: Double?
    var genres: [String]
    var addedAtEpochSec: Int64
    var watched: Bool
    var lastPlayedAtEpochSec: Int64?
    var available: Bool
    var indexLetter: String
    var poster: ImageRef?
    var progressPercent: UInt8?
    var seasonCount: UInt32?
    var unwatchedEpisodes: UInt32?
    /// Only filled when the query asks for poster marks.
    var badges: [QualityBadge] = []

    /// Movie and show ids come from different tables and can be equal.
    var key: WallItemKey { WallItemKey(mediaType: mediaType, id: id) }
}

/// `FfiLibraryPage`.
nonisolated struct WallPage: Hashable, Sendable {
    var items: [WallItem]
    var total: Int
    var revision: UInt64
}

/// What one run of the wall is called while scrubbing.
nonisolated enum WallSectionLabel: Hashable, Sendable {
    /// "A" to "Z", or "#".
    case letter(String)
    case year(Int?)
    case month(year: Int, month: Int)
    case rating(Double?)
}

nonisolated struct WallSection: Hashable, Sendable {
    var label: WallSectionLabel
    var startIndex: Int
}

// MARK: - Continue watching

/// `FfiPlayAction`.
nonisolated struct PlayAction: Hashable, Sendable {
    enum Kind: Hashable, Sendable { case play, resume, replay }

    var kind: Kind
    var fileId: UInt64
    var startMs: UInt64
    var available: Bool
}

/// `FfiContinueWatchingItem`.
nonisolated struct ContinueItem: Hashable, Sendable {
    var movie: Movie?
    var show: Show?
    var episode: Episode?
    var file: LibraryFile?
    var fileId: UInt64
    var available: Bool
    var positionMs: UInt64
    var durationMs: UInt64
    var lastActivityAtEpochSec: Int64
    var poster: ImageRef?
    var backdrop: ImageRef?
    var logo: ImageRef?
    var still: ImageRef?
    /// The frame playback stopped on.
    var pauseFrame: ImageRef?
    var action: PlayAction
    /// The episode that was finished before this one, when it is known.
    var previousSeasonNumber: UInt32? = nil
    var previousEpisodeNumber: UInt32?

    /// An episode that is next in line and has not been started.
    var isNextEpisode: Bool { episode != nil && positionMs == 0 }

    var key: WallItemKey {
        if let movie { return WallItemKey(mediaType: .movie, id: movie.id) }
        return WallItemKey(mediaType: .show, id: show?.id ?? episode?.showId ?? 0)
    }
    var title: String { movie?.title ?? show?.title ?? file?.fileName ?? "" }
    var originalTitle: String? { movie?.originalTitle ?? show?.originalTitle }
    var remainingMs: UInt64 { durationMs > positionMs ? durationMs - positionMs : 0 }
    var progressRatio: Double {
        durationMs > 0 ? min(1, Double(positionMs) / Double(durationMs)) : 0
    }
}

// MARK: - Overview

nonisolated struct YearCount: Hashable, Sendable {
    var year: Int
    var count: Int
}

nonisolated struct GenreCount: Hashable, Sendable {
    var genre: String
    var count: Int
}

nonisolated struct OfflineSource: Hashable, Sendable {
    var sourceId: UInt64
    var name: String
    /// Items that cannot be played until this source is back.
    var affectedCount: Int
}

/// The first scan of the library. Later scans are reported by the sources page.
nonisolated struct ScanProgress: Hashable, Sendable {
    var sourceName: String
    var recognized: Int
    var scannedFiles: Int
    /// Nil until the source has been walked.
    var totalFiles: Int?
}

/// A finished scan that recognized nothing.
nonisolated struct UnrecognizedSummary: Hashable, Sendable {
    var sourceId: UInt64
    var sourceName: String
    /// The folder that was scanned, relative to the source.
    var folder: String
    var videoCount: Int
}

nonisolated struct LibraryOverview: Hashable, Sendable {
    var hasSources: Bool
    var allCount = 0
    var movieCount = 0
    var showCount = 0
    var animationCount = 0
    /// Newest first.
    var years: [YearCount] = []
    var genres: [GenreCount] = []
    var offlineSources: [OfflineSource] = []
    /// Set while the first scan runs.
    var scan: ScanProgress?
    /// Set when there are sources and files but no recognized title.
    var unrecognized: UnrecognizedSummary?

    /// Sources, but nothing to show and nothing on the way: a first scan that
    /// failed, or folders without a video.
    var isBare: Bool { hasSources && allCount == 0 && scan == nil && unrecognized == nil }

    /// The categories the sidebar lists under the library: those with something in them.
    var sidebarCategories: [WallCategory] {
        [.movie, .show, .animation].filter { count($0) > 0 }
    }

    /// The categories offered above the wall: animation only once there is
    /// some, or while it is the one chosen.
    func filterCategories(selected: WallCategory) -> [WallCategory] {
        WallCategory.allCases.filter { $0 != .animation || animationCount > 0 || selected == .animation }
    }

    func count(_ category: WallCategory) -> Int {
        switch category {
        case .all: allCount
        case .movie: movieCount
        case .show: showCount
        case .animation: animationCount
        }
    }
}

nonisolated enum LibraryUpdate: Hashable, Sendable {
    /// The database moved to this revision.
    case changed(UInt64)
    /// Progress of the first scan; nil once it is over.
    case scan(ScanProgress?)
    /// Sources were added, removed, or went on or offline.
    case sources
}

// MARK: - No data

/// Stands in until the app is connected to the core.
nonisolated struct EmptyLibraryBrowseClient: LibraryBrowseClient {
    func overview() async throws -> LibraryOverview { LibraryOverview(hasSources: false) }
    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        WallPage(items: [], total: 0, revision: 0)
    }
    func sections(_ query: WallQuery) async throws -> [WallSection] { [] }
    func continueWatching(limit: Int) async throws -> [ContinueItem] { [] }
    func updates() -> AsyncStream<LibraryUpdate> { AsyncStream { $0.finish() } }
    func retryOffline() async {}
}
