// The words of the search page.
import Foundation

struct SearchText {
    let locale: Locale

    func callAsFunction(_ key: String) -> String {
        L10n.string("search.\(key)", locale: locale, table: "Search")
    }

    /// How few folders the library holds, under a search without results.
    func folders(_ count: Int) -> String {
        let key = count == 1 ? "search.none.folders.one" : "search.none.folders"
        return String(format: L10n.string(key, locale: locale, table: "Search"), locale: locale, count)
    }

    func format(_ key: String, _ arguments: String...) -> String {
        String(format: self(key), arguments: arguments)
    }

    func title(_ title: String, original: String?) -> String {
        if locale.identifier.lowercased().hasPrefix("en"), let original, !original.isEmpty { return original }
        return title
    }

    func title(_ item: SearchMedia) -> String { title(item.title, original: item.originalTitle) }

    /// "2025 · Mystery".
    func facts(_ item: SearchMedia) -> String {
        ([item.year.map(String.init)] + [item.genres.first]).compactMap { $0 }.joined(separator: " · ")
    }

    /// Where the viewer is with it; nil when it was never started.
    func state(_ item: SearchMedia) -> String? {
        if item.mediaType == .show, let next = item.nextUp, !item.watched {
            return format("nextUp", String(next.seasonNumber), String(next.episodeNumber))
        }
        if item.watched { return self("watched") }
        if let progress = item.progress, progress.positionMs > 0 {
            return format("seenAt", VeloxFormat.clock(milliseconds: progress.positionMs))
        }
        return nil
    }

    func episodeLine(_ item: SearchEpisode) -> String {
        format("episodeLine", item.showTitle, String(item.seasonNumber), String(item.episodeNumber))
    }

    /// "Living room NAS / Movies".
    func location(_ file: SearchFile) -> String {
        ([file.sourceName] + (file.shownNames ?? file.path.split(separator: "/").map(String.init)).dropLast())
            .joined(separator: " / ")
    }
}
