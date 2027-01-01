// What the list of the player says and allows. Foundation only, so that it is
// tested on Linux as well.
import Foundation

/// An item of the list, as far as the page words it.
public struct PlaylistItem: Sendable, Equatable {
    public enum Kind: Sendable, Equatable {
        /// `part` is set for a film split into parts.
        case movie(title: String, part: UInt32?)
        /// `end` is set when one file holds several episodes.
        case episode(season: UInt32, number: UInt32, end: UInt32?, title: String)
        case file(name: String)
    }

    public var kind: Kind
    public var durationMs: UInt64?
    public var watched: Bool
    /// The list never moves on to it by itself.
    public var picksOnly: Bool

    public init(kind: Kind, durationMs: UInt64? = nil, watched: Bool = false, picksOnly: Bool = false) {
        self.kind = kind
        self.durationMs = durationMs
        self.watched = watched
        self.picksOnly = picksOnly
    }
}

/// The halves of the panel's list tab.
public enum PlaylistSection: Sendable, Equatable {
    case playlist, chapters
}

public enum PlaylistRules {
    /// A longer list cannot be rearranged.
    public static let dragLimit = 100

    /// `text` looks a string of the player up by its key.
    public static func title(_ kind: PlaylistItem.Kind, text: (String) -> String) -> String {
        switch kind {
        case .movie(let title, let part):
            return part.map { String(format: text("list.part"), Int64($0)) } ?? title
        case .episode(_, let number, let end, let title):
            var numbers = "\(number)"
            if let end, end > number { numbers += "–\(end)" }
            return title.isEmpty
                ? String(format: text("list.episode.number"), numbers)
                : String(format: text("list.episode.titled"), numbers, title)
        case .file(let name):
            return name
        }
    }

    /// The small line under a title; empty when there is nothing to say.
    public static func detail(
        _ item: PlaylistItem, severalSeasons: Bool, text: (String) -> String, duration: (UInt64) -> String
    ) -> String {
        var parts: [String] = []
        if severalSeasons, case .episode(let season, _, _, _) = item.kind {
            parts.append(season == 0 ? text("list.specials") : String(format: text("list.season"), Int64(season)))
        }
        if item.watched {
            parts.append(text("list.watched"))
        } else if let length = item.durationMs, length > 0 {
            parts.append(duration(length))
        }
        if item.picksOnly { parts.append(text("list.pickOnly")) }
        return parts.joined(separator: text("comma"))
    }

    public static func spansSeasons(_ kinds: some Sequence<PlaylistItem.Kind>) -> Bool {
        var first: UInt32?
        for case .episode(let season, _, _, _) in kinds {
            if let first, first != season { return true }
            first = season
        }
        return false
    }

    /// Whether there is a list to speak of, and a button to move along it.
    public static func hasList(total: Int) -> Bool { total > 1 }

    public static func sections(total: Int, hasChapters: Bool) -> [PlaylistSection] {
        (hasList(total: total) ? [.playlist] : []) + (hasChapters ? [.chapters] : [])
    }

    /// The name of the panel's third tab: the only half it has, or "list".
    public static func tabKey(_ sections: [PlaylistSection]) -> String {
        switch sections {
        case [.playlist]: "tab.playlist"
        case [.chapters]: "tab.chapters"
        default: "tab.list"
        }
    }

    public static func sectionKey(_ section: PlaylistSection) -> String {
        section == .playlist ? "tab.playlist" : "tab.chapters"
    }

    public static func nextKey(isEpisode: Bool) -> String { isEpisode ? "next.episode" : "next.item" }

    public static func canDrag(count: Int) -> Bool { count > 1 && count <= dragLimit }

    public enum Source: Sendable, Equatable {
        case folder, show, film
    }

    /// The line above the rows.
    public static func note(_ source: Source, count: Int, text: (String) -> String) -> String {
        guard count <= dragLimit else {
            return String(format: text(source == .show ? "list.count.episodes" : "list.count.items"), Int64(count))
        }
        return text(source == .folder ? "list.note.folder" : "list.note.drag")
    }

    /// The system gives a destination counted before the row is taken out; the
    /// core wants one counted after. Nil when the row would not move.
    public static func moveIndex(from: Int, to: Int) -> Int? {
        let index = to > from ? to - 1 : to
        return index == from ? nil : index
    }
}

/// Shows a rearranged list at once, until the core's own list says otherwise.
public struct PlaylistOrder: Sendable, Equatable {
    public struct Move: Sendable, Equatable {
        public var key: String
        public var index: Int
    }

    private var asked: [String]?
    /// What the core listed when the move was asked for.
    private var base: [String] = []

    public init() {}

    public func shown(_ core: [String]) -> [String] {
        if let asked, core == base { return asked }
        return core
    }

    /// Takes in a list of the core: a different one ends the wait.
    public mutating func follow(_ core: [String]) {
        if core != base { asked = nil }
    }

    public mutating func failed() {
        asked = nil
    }

    /// A row dropped at `to`. `pressed` is the item that played when the finger
    /// went down: a drag across a change of item is dropped. Nil when there is
    /// nothing to ask the core.
    public mutating func move(
        _ core: [String], from: Int, to: Int, pressed: String?, playing: String?
    ) -> Move? {
        if let pressed, pressed != playing { return nil }
        var keys = shown(core)
        guard keys.indices.contains(from), to >= 0, to <= keys.count,
              let index = PlaylistRules.moveIndex(from: from, to: to) else { return nil }
        let key = keys.remove(at: from)
        keys.insert(key, at: index)
        base = core
        asked = keys
        return Move(key: key, index: index)
    }
}
