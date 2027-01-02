// What switching away and back brings up again. Only for as long as the app
// runs, except for the pages of the player's panel.
import Foundation

/// The folder each source of the sidebar was left in.
nonisolated struct SourcePlaces: Equatable {
    struct Place: Equatable {
        var route: SourceRoute
        var offset: Double = 0
    }

    private var places: [UInt64: Place] = [:]

    mutating func leave(_ route: SourceRoute, sidebar id: UInt64, offset: Double) {
        places[id] = Place(route: route, offset: offset)
    }

    /// Where picking a source from elsewhere goes: where it was left, or its
    /// top when it was never left or is gone.
    func destination(sidebar id: UInt64, root: SourceRoute, exists: (UInt64) -> Bool) -> Place {
        guard let place = places[id] else { return Place(route: root) }
        if case .folder(let folder) = place.route, !exists(folder.sourceId) { return Place(route: root) }
        return place
    }
}

/// The pages of the player's panel that were looked at last. "More" and
/// "subtitles and audio" each open their own.
nonisolated struct PanelMemory: Equatable {
    enum Page: String {
        case picture, audio, subtitles, list
    }

    static let moreKey = "velox.player.panel.more"
    static let tracksKey = "velox.player.panel.tracks"
    static let sectionKey = "velox.player.panel.section"

    var more = Page.picture
    var tracks = Page.subtitles

    static func isTracks(_ page: Page) -> Bool { page == .audio || page == .subtitles }

    init(defaults: UserDefaults) {
        if let page = defaults.string(forKey: Self.moreKey).flatMap(Page.init), !Self.isTracks(page) { more = page }
        if let page = defaults.string(forKey: Self.tracksKey).flatMap(Page.init), Self.isTracks(page) { tracks = page }
    }

    mutating func saw(_ page: Page, defaults: UserDefaults) {
        if Self.isTracks(page) {
            tracks = page
            defaults.set(page.rawValue, forKey: Self.tracksKey)
        } else {
            more = page
            defaults.set(page.rawValue, forKey: Self.moreKey)
        }
    }

    /// The page "more" opens. A video with nothing to list has no list page.
    func morePage(hasList: Bool) -> Page {
        more == .list && !hasList ? .picture : more
    }
}
