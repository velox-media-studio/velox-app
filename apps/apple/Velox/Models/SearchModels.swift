// What the search page shows, and where it gets it from.
import Foundation

/// The search of the library: the core, or sample data.
nonisolated protocol SearchClient: Sendable {
    /// The results for what is typed now. A later call replaces this one, which
    /// then throws `CancellationError`; cancelling a task alone does not stop
    /// the query. Calls take their place in the order they are made.
    @MainActor func search(_ query: SearchQuery) async throws -> SearchResults
    /// The movies and shows a person is in, newest first.
    func personWorks(id: UInt64) async throws -> [SearchMedia]
}

/// Stands in where there is no core.
nonisolated struct EmptySearchClient: SearchClient {
    @MainActor func search(_ query: SearchQuery) async throws -> SearchResults { SearchResults() }
    func personWorks(id: UInt64) async throws -> [SearchMedia] { [] }
}

/// The folder the user is looking at, so that matches inside it come first.
nonisolated struct SearchScope: Hashable, Sendable {
    var sourceId: UInt64
    /// Relative to the source root; empty means the root.
    var folder: String
}

nonisolated struct SearchQuery: Hashable, Sendable {
    var text: String
    var scope: SearchScope? = nil
    /// The most each group holds.
    var limit: Int = 20
}

nonisolated struct SearchGroup<Item: Hashable & Sendable>: Hashable, Sendable {
    var items: [Item] = []
    /// More matched than the limit allowed.
    var hasMore = false
}

nonisolated struct SearchResults: Hashable, Sendable {
    /// Folders and videos inside the current folder, shallow ones first.
    var here = SearchGroup<SearchFile>()
    /// The closest movie or show, when a title matched.
    var best: SearchMedia?
    var media = SearchGroup<SearchMedia>()
    var episodes = SearchGroup<SearchEpisode>()
    /// Folders and video files that nothing above stands for.
    var files = SearchGroup<SearchFile>()
    var people = SearchGroup<SearchPerson>()

    var isEmpty: Bool {
        best == nil && here.items.isEmpty && media.items.isEmpty && episodes.items.isEmpty
            && files.items.isEmpty && people.items.isEmpty
    }
}

/// A movie or show.
nonisolated struct SearchMedia: Hashable, Identifiable, Sendable {
    var mediaType: MediaType
    var mediaId: UInt64
    var title: String
    var originalTitle: String?
    var year: UInt16?
    /// At most two.
    var genres: [String]
    var poster: ImageRef?
    /// Movies only: where playback stopped.
    var progress: PlaybackProgress?
    /// Shows only: the episode to watch next.
    var nextUp: NextUp?
    var watched: Bool
    /// A source that could play it is online.
    var available: Bool
    /// The actor it matched through, when its title did not match.
    var matchedPerson: String?

    var id: String { "\(mediaType.rawValue)-\(mediaId)" }
}

nonisolated struct SearchEpisode: Hashable, Identifiable, Sendable {
    var id: UInt64
    var showId: UInt64
    var showTitle: String
    var seasonNumber: UInt32
    var episodeNumber: UInt32
    var title: String
    var still: ImageRef?
    /// The file that would play.
    var fileId: UInt64
    var progress: PlaybackProgress?
    var watched: Bool
    var available: Bool
}

/// A folder or video file whose name matched.
nonisolated struct SearchFile: Hashable, Identifiable, Sendable {
    /// What a file has been recognised as.
    enum Owner: Hashable, Sendable {
        case movie(id: UInt64, title: String)
        case episode(
            id: UInt64, showId: UInt64, showTitle: String, seasonNumber: UInt32,
            episodeNumber: UInt32, title: String)
    }

    var sourceId: UInt64
    var sourceName: String
    /// Relative to the source root, including the name.
    var path: String
    /// Set when the library knows the file and can play it by number.
    var fileId: UInt64?
    var isDirectory: Bool
    var sizeBytes: UInt64
    var owner: Owner?
    /// The source is online.
    var available: Bool

    var id: String { "\(sourceId)/\(isDirectory ? "d" : "f")/\(location)" }
    /// Set when `path` is only what the file is called.
    var openPath: String? = nil
    /// Where the file is in its source, for opening it. Never shown.
    var location: String { openPath ?? path }
    /// The names of the folders above and of the file, for sources whose
    /// paths are ids.
    var shownNames: [String]? = nil

    var name: String { shownNames?.last ?? path.split(separator: "/").last.map(String.init) ?? path }
}

nonisolated struct SearchPerson: Hashable, Identifiable, Sendable {
    var id: UInt64
    var name: String
    var avatar: ImageRef?
    /// The movies and shows that can be seen.
    var workCount: Int
}
