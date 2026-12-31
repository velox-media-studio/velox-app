// Starting a film or an episode of the library: what every play button asks
// for, and what happens between the tap and the player. Foundation only.
import Foundation
import Observation

nonisolated extension PlayerContext {
    /// "Carry on" of a title that was left, or whose next episode is due.
    @MainActor
    static func continuing(_ item: ContinueItem, locale: Locale) -> PlayerContext {
        let title: PlayTitle = if let movie = item.movie {
            .movie(movie.title)
        } else if let show = item.show, let episode = item.episode {
            .episode(show: show.title, season: episode.seasonNumber, episode: episode.episodeNumber)
        } else {
            .file
        }
        return PlayerContext(
            title: title.text(fileName: item.file?.fileName ?? item.title, locale: locale),
            startMs: item.action.startMs, qualityLabelKey: "detail.original",
            fileId: item.action.fileId, videoIsUpright: item.file?.metadata.isUpright)
    }

    static func movie(
        _ detail: MovieDetail, fileId: UInt64, startMs: UInt64, fromStart: Bool = false,
        qualityLabelKey: String? = "detail.original"
    ) -> PlayerContext {
        PlayerContext(
            title: detail.movie.title, startMs: fromStart ? 0 : startMs,
            qualityLabelKey: qualityLabelKey, fileId: fileId, fromStart: fromStart,
            videoIsUpright: detail.versions.first { $0.file.id == fileId }?.file.metadata.isUpright)
    }

    /// Nil for an episode without a file.
    @MainActor
    static func episode(
        _ item: EpisodeWithProgress, of show: Show, startMs: UInt64, locale: Locale
    ) -> PlayerContext? {
        guard let fileId = item.fileId else { return nil }
        let title = PlayTitle.episode(
            show: show.title, season: item.episode.seasonNumber, episode: item.episode.episodeNumber)
        return PlayerContext(
            title: title.text(fileName: item.fileName ?? "", locale: locale), startMs: startMs,
            qualityLabelKey: "detail.original", fileId: fileId)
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

/// The player page, as far as starting a library file needs it.
@MainActor
protocol LibraryPlayerPage: AnyObject {
    /// Shows the page with the title while the file is looked up.
    func prepare(title: String)
    func open(_ target: LibraryPlayTarget, fromStart: Bool)
    /// The lookup failed; `LibraryPlayback.problem` says why.
    func failed()
}

/// One play request at a time: the newest wins, a repeated tap does nothing,
/// and closing the page forgets a lookup that is still running.
@MainActor
@Observable
final class LibraryPlayback {
    /// Why the file could not be looked up.
    private(set) var problem: PlaybackProblem?

    @ObservationIgnored private let find: @Sendable (UInt64, String) async throws -> LibraryPlayTarget
    @ObservationIgnored private weak var page: (any LibraryPlayerPage)?
    @ObservationIgnored private var wanted: PlayerContext?
    /// What the request under way knows about the picture's shape.
    var knownUpright: Bool? { wanted?.videoIsUpright }
    @ObservationIgnored private var ticket = 0
    @ObservationIgnored private var lookup: Task<Void, Never>?

    init(
        page: any LibraryPlayerPage,
        find: @escaping @Sendable (UInt64, String) async throws -> LibraryPlayTarget
    ) {
        self.page = page
        self.find = find
    }

    func play(_ request: PlayerContext) {
        guard request != wanted || problem != nil else { return }
        start(request)
    }

    func retry() {
        guard let wanted, problem != nil else { return }
        start(wanted)
    }

    /// The player page was closed, or something else took it over.
    func cancel() {
        ticket += 1
        lookup?.cancel()
        lookup = nil
        wanted = nil
        problem = nil
    }

    /// Waits for the lookup under way.
    func finishLookup() async {
        await lookup?.value
    }

    private func start(_ request: PlayerContext) {
        guard let fileId = request.fileId else { return }
        cancel()
        wanted = request
        let asked = ticket
        page?.prepare(title: request.title)
        let find = find
        lookup = Task { [weak self] in
            do {
                let target = try await find(fileId, request.title)
                guard let self, asked == self.ticket else { return }
                self.page?.open(target, fromStart: request.fromStart)
            } catch {
                guard let self, asked == self.ticket else { return }
                if case LibraryError.notFound = error {
                    self.problem = .gone
                } else {
                    self.problem = .other
                }
                self.page?.failed()
            }
        }
    }
}
