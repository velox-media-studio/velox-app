// What every play button of the library asks for. Foundation only.
import Foundation

nonisolated extension PlayerContext {
    /// "Carry on" of a title that was left, or whose next episode is due. A
    /// file that belongs to no title is played as a file.
    @MainActor
    static func continuing(_ item: ContinueItem, locale: Locale) -> PlayerContext {
        let title: PlayTitle
        let target: PlayTarget?
        if let movie = item.movie {
            title = .movie(movie.title)
            target = .movie(movieId: movie.id, fileId: nil)
        } else if let episode = item.episode {
            title = item.show.map {
                .episode(show: $0.title, season: episode.seasonNumber, episode: episode.episodeNumber)
            } ?? .file
            target = .episode(episodeId: episode.id, fileId: nil)
        } else {
            title = .file
            target = item.file.map {
                .file(sourceId: $0.sourceId, path: PlayFileHint($0).path, fileId: item.action.fileId)
            }
        }
        return PlayerContext(
            title: title.text(fileName: item.file?.fileName ?? item.title, locale: locale),
            startMs: item.action.startMs, qualityLabelKey: "detail.original",
            target: target, file: item.file.map { PlayFileHint($0) }, videoIsUpright: item.file?.metadata.isUpright,
            showTitle: item.show?.title)
    }

    /// `picked` is the version the user chose on the page, if they did.
    static func movie(
        _ detail: MovieDetail, fileId: UInt64, picked: UInt64? = nil, startMs: UInt64,
        fromStart: Bool = false, qualityLabelKey: String? = "detail.original"
    ) -> PlayerContext {
        PlayerContext(
            title: detail.movie.title, startMs: fromStart ? 0 : startMs,
            qualityLabelKey: qualityLabelKey,
            target: .movie(movieId: detail.movie.id, fileId: picked == fileId ? fileId : nil),
            file: detail.versions.first { $0.file.id == fileId }.map { PlayFileHint($0.file) },
            fromStart: fromStart,
            videoIsUpright: detail.versions.first { $0.file.id == fileId }?.file.metadata.isUpright)
    }

    /// Nil for an episode without a file.
    @MainActor
    static func episode(
        _ item: EpisodeWithProgress, of show: Show, startMs: UInt64, locale: Locale
    ) -> PlayerContext? {
        guard item.fileId != nil else { return nil }
        let title = PlayTitle.episode(
            show: show.title, season: item.episode.seasonNumber, episode: item.episode.episodeNumber)
        return PlayerContext(
            title: title.text(fileName: item.fileName ?? "", locale: locale), startMs: startMs,
            qualityLabelKey: "detail.original",
            target: .episode(episodeId: item.episode.id, fileId: nil),
            file: item.file.map { PlayFileHint($0) }, showTitle: show.title)
    }
}

nonisolated extension FileMetadata {
    /// Nil without a size. Says nothing about rotation, which the player finds out.
    var isUpright: Bool? {
        guard let width, let height, width > 0, height > 0 else { return nil }
        return height > width
    }
}

nonisolated extension ContinueItem {
    /// The page about this title; nil for a file that belongs to none.
    var detailRoute: LibraryRoute? {
        if let movie { return .movie(movie.id) }
        if let id = show?.id ?? episode?.showId { return .show(id) }
        return nil
    }

    /// What a tap does. A title that cannot be played opens its page instead;
    /// a file without one still goes to the player, which says what is wrong.
    var opensDetail: Bool { !action.available && detailRoute != nil }
}
