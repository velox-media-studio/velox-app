import Foundation

/// What to play, as the screen that starts it knows it. The player takes it as
/// the core's `FfiPlayTarget` and builds the list around it.
nonisolated enum PlayTarget: Hashable, Sendable {
    /// `fileId` is a version the user picked; without one the core chooses.
    case movie(movieId: UInt64, fileId: UInt64?)
    case episode(episodeId: UInt64, fileId: UInt64?)
    /// A file of a source. `path` is relative to the source.
    case file(sourceId: UInt64, path: String, fileId: UInt64?)
}

/// Where the file about to play is expected to be, to name it if it does not
/// open.
nonisolated struct PlayFileHint: Hashable, Sendable {
    var sourceId: UInt64
    var path: String

    init(sourceId: UInt64, path: String) {
        self.sourceId = sourceId
        self.path = path.split(separator: "/").joined(separator: "/")
    }

    init(_ file: LibraryFile) {
        self.init(sourceId: file.sourceId, path: file.locator)
    }
}

/// What is being played, to name it on screen.
nonisolated enum PlayTitle: Hashable, Sendable {
    /// `part` is set for a film split into parts.
    case movie(String, part: UInt32? = nil)
    /// `end` is set when one file holds several episodes.
    case episode(show: String, season: UInt32, episode: UInt32, end: UInt32? = nil)
    /// Nothing but the file: its name is the title.
    case file

    @MainActor
    func text(fileName: String, locale: Locale) -> String {
        func filled(_ key: String, _ arguments: CVarArg...) -> String {
            String(format: L10n.template(key, locale: locale), locale: locale, arguments: arguments)
        }
        switch self {
        case .movie(let title, let part):
            return part.map { filled("play.title.part", title, Int64($0)) } ?? title
        case .episode(let show, let season, let episode, let end):
            if let end, end > episode {
                return season == 0
                    ? filled("play.title.specialRange", show, Int64(episode), Int64(end))
                    : filled("play.title.episodeRange", show, Int64(season), Int64(episode), Int64(end))
            }
            return season == 0
                ? filled("play.title.special", show, Int64(episode))
                : filled("play.title.episode", show, Int64(season), Int64(episode))
        case .file:
            return fileName
        }
    }
}
