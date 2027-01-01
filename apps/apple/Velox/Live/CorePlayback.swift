// Between the player's list and what the screens say about it.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated extension FfiPlayTarget {
    init(_ target: PlayTarget) {
        switch target {
        case .movie(let movieId, let fileId): self = .movie(movieId: movieId, fileId: fileId)
        case .episode(let episodeId, let fileId): self = .episode(episodeId: episodeId, fileId: fileId)
        case .file(let sourceId, let path, let fileId):
            self = .file(sourceId: sourceId, path: path, fileId: fileId)
        }
    }
}

extension PlayTitle {
    /// The title of an item of the list.
    static func name(of kind: FfiQueueItemKind, locale: Locale) -> String {
        switch kind {
        case .movie(let title, let part):
            PlayTitle.movie(title, part: part).text(fileName: "", locale: locale)
        case .episode(let show, let season, let episode, let end, _):
            PlayTitle.episode(show: show, season: season, episode: episode, end: end)
                .text(fileName: "", locale: locale)
        case .file(let name):
            PlayTitle.file.text(fileName: name, locale: locale)
        }
    }
}

nonisolated extension PlaybackProblem {
    /// Why an item reached later in the list could not be opened.
    init(_ category: FfiOpenErrorCategory) {
        switch category {
        case .unauthorized: self = .wrongPassword
        case .permissionDenied: self = .permissionDenied
        case .notFound: self = .gone
        case .unreachable, .timeout, .interrupted, .transient: self = .offline
        case .certificateUntrusted: self = .certificate
        case .io, .sourceChanged, .unsupported, .invalidResponse, .invalidRange, .tooLarge, .other:
            self = .other
        }
    }
}
