// Movie and show pages on top of the Rust core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated final class CoreLibraryClient: LibraryClient {
    /// Episode files read at a time.
    private static let fileReads = 8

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
        try await libraryCall {
            let services = try await host.openServices()
            let detail = try await services.library.getMovieDetail(movieId: id)
            // The artwork fields are still `String?`; they stay empty until
            // they take `ImageRef`.
            return MovieDetail(
                movie: Movie(detail.movie), versions: detail.versions.map(MovieVersion.init),
                people: detail.people.map(Credit.init),
                progress: detail.progress.map(PlaybackProgress.init))
        }
    }

    func fetchShowDetail(id: UInt64) async throws -> ShowDetail {
        try await libraryCall {
            let services = try await host.openServices()
            let detail = try await services.library.getShowDetail(showId: id)
            let files = try await Self.files(
                detail.seasons.flatMap(\.episodes).compactMap(\.fileId), services)
            let seasons = detail.seasons.map { season in
                SeasonDetail(
                    season: Season(
                        id: season.season.id, showId: season.season.showId,
                        seasonNumber: season.season.seasonNumber, title: season.season.title,
                        overview: season.season.overview),
                    episodes: season.episodes.map { episode in
                        Self.episode(episode, file: episode.fileId.flatMap { files[$0] })
                    })
            }
            let next = detail.nextUp.map { next in
                NextUp(
                    seasonId: next.seasonId, episodeId: next.episodeId,
                    seasonNumber: next.seasonNumber, episodeNumber: next.episodeNumber,
                    fileId: next.action.fileId, startMs: next.action.startMs,
                    inProgress: next.action.kind == .resume, available: next.action.available)
            }
            return ShowDetail(
                show: Show(detail.show), seasons: seasons, people: detail.people.map(Credit.init),
                nextUp: next)
        }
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

    private static func files(
        _ ids: [UInt64], _ services: CoreServices
    ) async throws -> [UInt64: FfiFileDetail] {
        let found = FileDetailBox()
        await forEachConcurrently(Array(Set(ids)), limit: fileReads) { id in
            // A file that went away leaves its episode without the details.
            if let detail = try? await services.library.getFileDetail(fileId: id) {
                found.add(detail)
            }
        }
        try Task.checkCancellation()
        return found.all
    }

    private static func episode(
        _ value: FfiEpisodeWithProgress, file: FfiFileDetail?
    ) -> EpisodeWithProgress {
        EpisodeWithProgress(
            episode: Episode(value.episode),
            progress: value.progress.map(PlaybackProgress.init), available: value.available,
            fileId: value.fileId, file: file.map { LibraryFile($0.file) },
            sourceName: value.sourceName, fileName: value.fileName, folder: value.folder,
            resolution: file?.resolution.map(ResolutionBucket.init),
            hasAtmos: file?.hasAtmos ?? false, bitRateBps: file?.bitRateBps,
            tracks: file?.tracks.map(MediaTrack.init) ?? [],
            sourceAvailable: value.sourceAvailable, durationMs: value.durationMs)
    }
}

nonisolated private final class FileDetailBox: @unchecked Sendable {
    private let lock = NSLock()
    private var details: [UInt64: FfiFileDetail] = [:]

    var all: [UInt64: FfiFileDetail] { lock.withLock { details } }

    func add(_ detail: FfiFileDetail) {
        lock.withLock { details[detail.file.id] = detail }
    }
}
