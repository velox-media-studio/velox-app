// Search on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreSearchClient: SearchClient {
    private let host: CoreHost

    init(host: CoreHost) {
        self.host = host
    }

    @MainActor func search(_ query: SearchQuery) async throws -> SearchResults {
        let services: CoreServices
        do {
            services = try await host.openServices()
        } catch {
            throw LibraryError.unavailable
        }
        try Task.checkCancellation()
        // Taken on the main actor, before anything else suspends, so that the
        // latest input wins.
        let ticket = services.library.beginSearch()
        return try await Self.run(query, ticket, services)
    }

    private static func run(
        _ query: SearchQuery, _ ticket: FfiSearchTicket, _ services: CoreServices
    ) async throws -> SearchResults {
        try await libraryCall {
            let results = try await services.library.search(
                ticket: ticket, text: query.text,
                scope: query.scope.map {
                    FfiSearchScope(sourceId: $0.sourceId, folder: $0.folder)
                },
                limit: UInt32(clamping: query.limit))
            try Task.checkCancellation()
            return SearchResults(results)
        }
    }

    func personWorks(id: UInt64) async throws -> [SearchMedia] {
        try await libraryCall {
            let services = try await host.openServices()
            return try await services.library.personWorks(personId: id).map(SearchMedia.init)
        }
    }
}

nonisolated extension SearchResults {
    init(_ value: FfiSearchResults) {
        self.init(
            here: SearchGroup(
                items: value.here.items.map(SearchFile.init), hasMore: value.here.hasMore),
            best: value.best.map(SearchMedia.init),
            media: SearchGroup(
                items: value.media.items.map(SearchMedia.init), hasMore: value.media.hasMore),
            episodes: SearchGroup(
                items: value.episodes.items.map(SearchEpisode.init),
                hasMore: value.episodes.hasMore),
            files: SearchGroup(
                items: value.files.items.map(SearchFile.init), hasMore: value.files.hasMore),
            people: SearchGroup(
                items: value.people.items.map(SearchPerson.init), hasMore: value.people.hasMore))
    }
}

nonisolated extension SearchMedia {
    init(_ value: FfiSearchMedia) {
        let watched = value.watched
        self.init(
            mediaType: MediaType(value.mediaType), mediaId: value.id, title: value.title,
            originalTitle: value.originalTitle, year: value.year, genres: value.genres,
            poster: picture(value.poster),
            progress: value.progress.map { PlaybackProgress($0, watched: watched) },
            nextUp: value.nextUp.map(NextUp.init), watched: watched, available: value.available,
            matchedPerson: value.matchedPerson)
    }
}

nonisolated extension SearchEpisode {
    init(_ value: FfiSearchEpisode) {
        let watched = value.watched
        self.init(
            id: value.episodeId, showId: value.showId, showTitle: value.showTitle,
            seasonNumber: value.seasonNumber, episodeNumber: value.episodeNumber,
            title: value.title, still: picture(value.still), fileId: value.fileId,
            progress: value.progress.map { PlaybackProgress($0, watched: watched) },
            watched: watched, available: value.available)
    }
}

nonisolated extension PlaybackProgress {
    init(_ value: FfiSearchProgress, watched: Bool) {
        self.init(positionMs: value.positionMs, durationMs: value.durationMs, watched: watched)
    }
}

nonisolated extension SearchFile {
    init(_ value: FfiSearchFile) {
        self.init(
            sourceId: value.sourceId, sourceName: value.sourceName, path: value.path,
            fileId: value.fileId, isDirectory: value.isDir, sizeBytes: value.sizeBytes,
            owner: value.owner.map(Owner.init), available: value.available)
        // A media server file comes with its name as the path, and says
        // separately where it is.
        if let open = value.openPath {
            openPath = open
            shownNames = [value.path]
        }
    }
}

nonisolated extension SearchFile.Owner {
    init(_ value: FfiSearchFileOwner) {
        switch value {
        case .movie(let movieId, let title):
            self = .movie(id: movieId, title: title)
        case .episode(let episodeId, let showId, let showTitle, let season, let number, let title):
            self = .episode(
                id: episodeId, showId: showId, showTitle: showTitle, seasonNumber: season,
                episodeNumber: number, title: title)
        }
    }
}

nonisolated extension SearchPerson {
    init(_ value: FfiSearchPerson) {
        self.init(
            id: value.id, name: value.name, avatar: picture(value.avatar),
            workCount: Int(value.workCount))
    }
}
