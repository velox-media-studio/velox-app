// Movie and show pages on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreLibraryClient: LibraryClient {
    private let host: CoreHost

    init(host: CoreHost) {
        self.host = host
    }

    func fetchLibrary() async throws -> [LibraryItem] {
        try await libraryCall {
            let services = try await host.openServices()
            let page = try await services.library.getLibraryPage(query: FfiLibraryQuery(
                filter: FfiLibraryFilter(
                    mediaType: nil, sourceId: nil, watched: nil, genre: nil, yearMin: nil,
                    yearMax: nil, resolution: nil, hdrFormat: nil, keyword: nil),
                sort: .addedAt, direction: .desc, limit: .max, offset: 0))
            return page.items.map { item in
                LibraryItem(
                    mediaType: MediaType(item.mediaType), id: item.id, title: item.title,
                    originalTitle: item.originalTitle, year: item.year, watched: item.watched,
                    available: item.available)
            }
        }
    }

    func fetchMovieDetail(id: UInt64) async throws -> MovieDetail {
        let found = try await libraryCall {
            let services = try await host.openServices()
            let detail = try await services.library.getMovieDetail(movieId: id)
            let movie = MovieDetail(
                movie: Movie(detail.movie), versions: detail.versions.map(MovieVersion.init),
                people: detail.people.map(Credit.init),
                progress: detail.progress.map(PlaybackProgress.init),
                backdropImage: picture(detail.backdrop), posterImage: picture(detail.poster),
                titleLogoImage: picture(detail.logo))
            Self.readFirst(movie.filesLackingMediaInfo, services)
            return movie
        }
        // A title taken out of the library is still known, but has no file.
        guard !found.versions.isEmpty else { throw LibraryError.notFound }
        return found
    }

    func fetchShowDetail(id: UInt64) async throws -> ShowDetail {
        let found = try await libraryCall {
            let services = try await host.openServices()
            let detail = try await services.library.getShowDetail(showId: id)
            let seasons = detail.seasons.map { season in
                SeasonDetail(
                    season: Season(
                        id: season.season.id, showId: season.season.showId,
                        seasonNumber: season.season.seasonNumber, title: season.season.title,
                        overview: season.season.overview),
                    episodes: season.episodes.map(Self.episode))
            }
            let next = detail.nextUp.map { next in
                NextUp(
                    seasonId: next.seasonId, episodeId: next.episodeId,
                    seasonNumber: next.seasonNumber, episodeNumber: next.episodeNumber,
                    fileId: next.action.fileId, startMs: next.action.startMs,
                    inProgress: next.action.kind == .resume, available: next.action.available)
            }
            let show = ShowDetail(
                show: Show(detail.show), seasons: seasons, people: detail.people.map(Credit.init),
                nextUp: next, backdropImage: picture(detail.backdrop),
                posterImage: picture(detail.poster), titleLogoImage: picture(detail.logo))
            Self.readFirst(show.filesLackingMediaInfo, services)
            return show
        }
        guard found.seasons.contains(where: { $0.episodes.contains { $0.fileId != nil } }) else {
            throw LibraryError.notFound
        }
        return found
    }

    func setMovieWatched(id: UInt64, watched: Bool) async throws -> MovieDetail {
        try await libraryCall {
            let services = try await host.openServices()
            _ = try await services.library.markMovieWatched(movieId: id, watched: watched)
        }
        return try await fetchMovieDetail(id: id)
    }

    func setShowWatched(id: UInt64, watched: Bool) async throws -> ShowDetail {
        try await libraryCall {
            let services = try await host.openServices()
            _ = try await services.library.markShowWatched(showId: id, watched: watched)
        }
        return try await fetchShowDetail(id: id)
    }

    /// What to hand the player for a file.
    func playTarget(fileId: UInt64, title: PlayTitle, locale: Locale) async throws -> LibraryPlayTarget {
        let detail = try await libraryCall {
            let services = try await host.openServices()
            return try await services.library.getFileDetail(fileId: fileId)
        }
        let text = await title.text(fileName: detail.fileName, locale: locale)
        return LibraryPlayTarget(
            sourceId: detail.file.sourceId,
            path: detail.file.locator.split(separator: "/").joined(separator: "/"),
            fileId: fileId, title: text)
    }

    /// A file in full, with its tracks: what an episode list leaves out.
    func fileDetail(fileId: UInt64) async throws -> (file: LibraryFile, tracks: [MediaTrack]) {
        try await libraryCall {
            let services = try await host.openServices()
            let detail = try await services.library.getFileDetail(fileId: fileId)
            return (LibraryFile(detail.file), detail.tracks.map(MediaTrack.init))
        }
    }

    func fileMetadata(fileId: UInt64) async throws -> FileMetadata? {
        try await fileDetail(fileId: fileId).file.metadata
    }

    /// Returns at once; what is read arrives as a library change.
    private static func readFirst(_ fileIds: [UInt64], _ services: CoreServices) {
        if !fileIds.isEmpty {
            services.core.readMediaInfo(fileIds: fileIds)
        }
    }

    private static func episode(_ value: FfiEpisodeWithProgress) -> EpisodeWithProgress {
        // The list carries size and colour of a file; `fileDetail` has the rest.
        var file: LibraryFile?
        if let id = value.fileId, let sourceId = value.sourceId, let locator = value.locator,
           let size = value.sizeBytes {
            file = LibraryFile(
                id: id, sourceId: sourceId, locator: locator,
                metadata: FileMetadata(sizeBytes: size, hdrFormat: value.hdrFormat.map(HdrFormat.init)))
        }
        return EpisodeWithProgress(
            episode: Episode(value.episode),
            progress: value.progress.map(PlaybackProgress.init), available: value.available,
            fileId: value.fileId, stillImage: picture(value.still), file: file,
            sourceName: value.sourceName, fileName: value.fileName, folder: value.folder,
            resolution: value.resolution.map(ResolutionBucket.init),
            hasAtmos: value.hasAtmos, bitRateBps: value.bitRateBps,
            sourceAvailable: value.sourceAvailable, durationMs: value.durationMs)
    }
}
