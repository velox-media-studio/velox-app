// The state of the search page. It stays free of SwiftUI and the generated
// bindings so its rules can be tested on any platform.
import Foundation
import Observation

/// The groups of the results, in the order they are shown.
nonisolated enum SearchSection: String, CaseIterable, Hashable, Sendable {
    case here, best, media, episodes, files, people
}

/// Something in the results that can be opened.
nonisolated enum SearchTarget: Hashable, Sendable {
    case media(SearchMedia)
    case episode(SearchEpisode)
    case file(SearchFile)
    case person(SearchPerson)

    var key: String {
        switch self {
        case .media(let item): "media-\(item.id)"
        case .episode(let item): "episode-\(item.id)"
        case .file(let item): "file-\(item.id)"
        case .person(let item): "person-\(item.id)"
        }
    }
}

nonisolated struct SearchRow: Hashable, Identifiable, Sendable {
    var section: SearchSection
    var target: SearchTarget
    var id: String { "\(section.rawValue)/\(target.key)" }
}

extension SearchResults {
    /// The groups that have something in them.
    nonisolated var sections: [SearchSection] {
        SearchSection.allCases.filter { !targets(in: $0).isEmpty }
    }

    nonisolated func targets(in section: SearchSection) -> [SearchTarget] {
        switch section {
        case .here: here.items.map(SearchTarget.file)
        case .best: best.map { [.media($0)] } ?? []
        case .media: media.items.map(SearchTarget.media)
        case .episodes: episodes.items.map(SearchTarget.episode)
        case .files: files.items.map(SearchTarget.file)
        case .people: people.items.map(SearchTarget.person)
        }
    }

    nonisolated func hasMore(_ section: SearchSection) -> Bool {
        switch section {
        case .here: here.hasMore
        case .best: false
        case .media: media.hasMore
        case .episodes: episodes.hasMore
        case .files: files.hasMore
        case .people: people.hasMore
        }
    }

    /// Every row from top to bottom.
    nonisolated var rows: [SearchRow] {
        SearchSection.allCases.flatMap { section in
            targets(in: section).map { SearchRow(section: section, target: $0) }
        }
    }
}

/// The whole of one group, as its own page lists it.
nonisolated struct SearchGroupPage: Hashable, Sendable {
    var rows: [SearchRow]
    /// Even the longest list did not hold everything.
    var truncated: Bool
}

/// The pages pushed above the search page.
nonisolated enum SearchRoute: Hashable, Sendable {
    case movie(UInt64)
    case show(UInt64, episode: UInt64?)
    case person(SearchPerson)
    case group(SearchSection)
    /// Sample screens only: there is no player to hand over to.
    case player(PlayerContext)
}

@MainActor
@Observable
final class SearchModel {
    /// Waits, so that tests can move time themselves.
    typealias Pause = @MainActor (Duration) async throws -> Void

    static let debounce = Duration.milliseconds(120)
    static let spinnerDelay = Duration.milliseconds(300)
    static let groupLimit = 20
    static let moreLimit = 200
    static let recentLimit = 10
    static let recentKey = "search.recent"

    /// What the field holds.
    var text = "" {
        didSet { if text != oldValue { textChanged() } }
    }
    /// The folder matches are wanted from first, and what it is called.
    private(set) var scope: SearchScope?
    private(set) var scopeName: String?
    /// The answer on screen. It stays until the next one arrives.
    private(set) var results: SearchResults?
    /// What was typed to get `results`.
    private(set) var answeredText = ""
    /// The folder name that goes with `results`.
    private(set) var answeredScopeName: String?
    private(set) var failed = false
    /// The answer is taking long enough to say so.
    private(set) var isSlow = false
    /// Newest first.
    private(set) var recent: [String]
    /// The row the arrow keys are on.
    private(set) var selection: String?
    /// Goes up when the cursor is wanted in the field.
    private(set) var focusRequests = 0
    var path: [SearchRoute] = []

    @ObservationIgnored let client: any SearchClient
    @ObservationIgnored private let pause: Pause
    @ObservationIgnored private let defaults: UserDefaults?
    /// The text `results` were found with, which may differ from what was typed.
    @ObservationIgnored private var effectiveText = ""
    @ObservationIgnored private var asked = ""
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var pending = false
    /// The library changed while a query was on its way.
    @ObservationIgnored private var stale = false
    @ObservationIgnored private var querying: Task<Void, Never>?
    @ObservationIgnored private var spinning: Task<Void, Never>?

    init(
        client: any SearchClient,
        pause: @escaping Pause = { try await Task.sleep(for: $0) },
        defaults: UserDefaults? = .standard
    ) {
        self.client = client
        self.pause = pause
        self.defaults = defaults
        recent = Array((defaults?.stringArray(forKey: Self.recentKey) ?? []).prefix(Self.recentLimit))
    }

    var trimmed: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// Nothing is typed, so the recent searches are shown.
    var isIdle: Bool { trimmed.isEmpty }

    // MARK: Asking

    private func textChanged() {
        let next = trimmed
        // Spaces around the words change nothing.
        guard next != asked else { return }
        asked = next
        selection = nil
        if next.isEmpty {
            stop()
            results = nil
            failed = false
        } else {
            ask(after: Self.debounce)
        }
    }

    private func stop() {
        generation += 1
        querying?.cancel()
        spinning?.cancel()
        pending = false
        stale = false
        isSlow = false
    }

    private func ask(after delay: Duration?) {
        querying?.cancel()
        spinning?.cancel()
        generation += 1
        pending = true
        stale = false
        let number = generation
        let typed = trimmed
        let scope = scope
        let scopeName = scopeName
        let pause = pause
        spinning = Task { [weak self] in
            do { try await pause(Self.spinnerDelay) } catch { return }
            guard let self, number == self.generation, self.pending else { return }
            self.isSlow = true
        }
        querying = Task { [weak self] in
            if let delay {
                do { try await pause(delay) } catch { return }
            }
            await self?.run(typed, scope: scope, scopeName: scopeName, number: number)
        }
    }

    private func run(_ typed: String, scope: SearchScope?, scopeName: String?, number: Int) async {
        guard number == generation else { return }
        do {
            var used = typed
            var found = try await client.search(SearchQuery(text: used, scope: scope, limit: Self.groupLimit))
            guard number == generation else { return }
            // A Chinese input method shows the letters being composed with
            // spaces between the syllables.
            if found.isEmpty, let joined = Self.joinedLetters(typed) {
                used = joined
                found = try await client.search(SearchQuery(text: used, scope: scope, limit: Self.groupLimit))
                guard number == generation else { return }
            }
            results = found
            effectiveText = used
            answeredText = typed
            answeredScopeName = scopeName
            failed = false
            if !found.rows.contains(where: { $0.id == selection }) { selection = nil }
        } catch is CancellationError {
            // Replaced by a later query; what is on screen stays.
            guard number == generation else { return }
        } catch {
            guard number == generation else { return }
            results = nil
            failed = true
        }
        pending = false
        spinning?.cancel()
        isSlow = false
        if stale {
            stale = false
            refresh()
        }
    }

    /// The letters without their spaces, when the text is nothing but Latin
    /// letters and spaces.
    nonisolated static func joinedLetters(_ text: String) -> String? {
        guard text.contains(where: \.isWhitespace),
              text.allSatisfy({ ($0.isASCII && $0.isLetter) || $0.isWhitespace })
        else { return nil }
        return text.filter { !$0.isWhitespace }
    }

    func retry() {
        guard !isIdle else { return }
        failed = false
        ask(after: nil)
    }

    /// Asks again after the library changed. A query already on its way may
    /// have read it too early, so it is asked once more when that one is back.
    /// With a page on top nothing is asked.
    func refresh() {
        guard !isIdle, path.isEmpty else { return }
        if pending {
            stale = true
        } else {
            ask(after: Self.debounce)
        }
    }

    /// The user came to search, from a folder or from somewhere else.
    func enter(scope: SearchScope?, name: String?) {
        scopeName = name
        guard scope != self.scope else { return }
        self.scope = scope
        if !isIdle { ask(after: nil) }
    }

    /// The whole of one group of the answer on screen.
    func more(_ section: SearchSection) async throws -> SearchGroupPage {
        let query = SearchQuery(text: effectiveText, scope: scope, limit: Self.moreLimit)
        let found: SearchResults
        do {
            found = try await client.search(query)
        } catch is CancellationError where !Task.isCancelled {
            // Something else asked in between.
            found = try await client.search(query)
        }
        return SearchGroupPage(
            rows: found.targets(in: section).map { SearchRow(section: section, target: $0) },
            truncated: found.hasMore(section))
    }

    // MARK: Keys

    func focusField() { focusRequests += 1 }

    /// Moves the highlight up or down the rows.
    func move(by step: Int) {
        guard let rows = results?.rows, !rows.isEmpty else { return }
        let next: Int
        if let index = rows.firstIndex(where: { $0.id == selection }) {
            next = index + step
        } else {
            next = 0
        }
        selection = next < 0 ? nil : rows[min(next, rows.count - 1)].id
    }

    /// What Return opens: the row the arrow keys are on. With `opensTop`, the
    /// first row when they are on none.
    nonisolated static func returnTarget(
        rows: [SearchRow], selection: String?, opensTop: Bool
    ) -> SearchTarget? {
        (rows.first { $0.id == selection } ?? (opensTop ? rows.first : nil))?.target
    }

    /// Return, or the search key: remembers the word and says what to open,
    /// once the answer for what is typed is there.
    func submit(opensTop: Bool) async -> SearchTarget? {
        guard !isIdle else { return nil }
        record()
        guard opensTop || selection != nil else { return nil }
        if pending {
            ask(after: nil)
            await querying?.value
        }
        guard !pending, answeredText == trimmed, let rows = results?.rows else { return nil }
        return Self.returnTarget(rows: rows, selection: selection, opensTop: opensTop)
    }

    /// Escape clears the field first. True when there was nothing to clear.
    func escape() -> Bool {
        guard !text.isEmpty else { return true }
        text = ""
        return false
    }

    // MARK: Recent searches

    /// A recent search was picked.
    func use(_ word: String) {
        text = word
        if !isIdle { ask(after: nil) }
    }

    /// Remembers what is typed; called when a result is opened or Return pressed.
    func record() {
        let word = trimmed
        guard !word.isEmpty else { return }
        save([word] + recent.filter { $0 != word })
    }

    func remove(_ word: String) { save(recent.filter { $0 != word }) }

    func clearRecent() { save([]) }

    private func save(_ words: [String]) {
        recent = Array(words.prefix(Self.recentLimit))
        defaults?.set(recent, forKey: Self.recentKey)
    }
}
