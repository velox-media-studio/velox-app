import Foundation

/// A file to hand to the player. `path` is relative to the source, without a
/// leading slash, as `FfiPlayerSession.openSourceFile` takes it.
nonisolated struct LibraryPlayTarget: Hashable, Sendable {
    var sourceId: UInt64
    var path: String
    var fileId: UInt64
    var title: String
}

/// What is being played, as the screen that starts it knows it.
nonisolated enum PlayTitle: Hashable, Sendable {
    case movie(String)
    case episode(show: String, season: UInt32, episode: UInt32)
    /// Nothing but the file: its name is the title.
    case file

    @MainActor
    func text(fileName: String, locale: Locale) -> String {
        switch self {
        case .movie(let title):
            return title
        case .episode(let show, let season, let episode):
            let key = season == 0 ? "play.title.special" : "play.title.episode"
            let template = L10n.template(key, locale: locale)
            return season == 0
                ? String(format: template, locale: locale, show, Int64(episode))
                : String(format: template, locale: locale, show, Int64(season), Int64(episode))
        case .file:
            return fileName
        }
    }
}
