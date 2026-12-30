import Foundation

/// The words of the library page, read from Library.xcstrings.
struct LibraryText {
    let locale: Locale
    var calendar: Calendar = .current

    var isEnglish: Bool { locale.identifier.lowercased().hasPrefix("en") }

    func callAsFunction(_ key: String) -> String {
        L10n.string("lib.\(key)", locale: locale, table: "Library")
    }

    func format(_ key: String, _ arguments: CVarArg...) -> String {
        String(format: self(key), arguments: arguments)
    }

    func title(_ title: String, original: String?) -> String {
        if isEnglish, let original, !original.isEmpty { return original }
        return title
    }

    func category(_ category: WallCategory) -> String {
        self("cat.\(category.rawValue)")
    }

    // MARK: Hero

    /// "Stopped last night at 1:12:40".
    func stoppedLine(_ item: ContinueItem, now: Date) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(item.lastActivityAtEpochSec))
        let time = VeloxFormat.clock(milliseconds: item.positionMs)
        switch StoppedWhen.of(date, now: now, calendar: calendar) {
        case .today: return format("stopped.today", time)
        case .lastNight: return format("stopped.lastNight", time)
        case .yesterday: return format("stopped.yesterday", time)
        case .weekday(let day):
            let formatter = DateFormatter()
            formatter.locale = locale
            // "周三" in Chinese, "Wednesday" in English.
            let names: [String] = isEnglish ? formatter.weekdaySymbols : formatter.shortWeekdaySymbols
            return format("stopped.day", names[(day - 1) % 7], time)
        case .date(let month, let day):
            return format("stopped.day", format("monthDay", month, day), time)
        }
    }

    func remaining(_ item: ContinueItem) -> String {
        VeloxFormat.remainingText(milliseconds: item.remainingMs, locale: locale)
    }

    /// The line under a title in "also watching".
    func continueDetail(_ item: ContinueItem) -> String {
        guard let episode = item.episode else { return remaining(item) }
        return format("episodeLeft", Int(episode.episodeNumber), remaining(item))
    }

    // MARK: Posters

    /// One whole sentence for a screen reader.
    func posterSentence(_ item: WallItem) -> String {
        var parts = [title(item.title, original: item.originalTitle)]
        if let year = item.year { parts.append(format("a11y.year", Int(year))) }
        if item.mediaType == .show { parts.append(self("a11y.show")) }
        if let percent = item.progressPercent, percent > 0 {
            parts.append(format("a11y.watchedTo", Int(percent)))
        } else if item.watched {
            parts.append(self("a11y.watched"))
        }
        if let left = item.unwatchedEpisodes, left > 0 { parts.append(format("a11y.episodesLeft", Int(left))) }
        if !item.available { parts.append(self("a11y.offline")) }
        return parts.joined(separator: self("a11y.separator")) + self("a11y.end")
    }

    func sectionLabel(_ label: WallSectionLabel) -> String {
        switch label {
        case .letter(let letter): return letter
        case .year(let year): return year.map { format("flt.yearValue", $0) } ?? "—"
        case .month(let year, let month): return format("month", year, month)
        case .rating(let rating):
            return rating.map { format("ratingValue", String(format: "%.1f", $0)) } ?? "—"
        }
    }

    /// The line under a title on iPad and Mac; it follows the sorting.
    func caption(_ item: WallItem, sort: WallSort) -> String {
        let section = WallSectioning.label(for: item, sort: sort, calendar: calendar)
        let year = item.year.map(String.init) ?? "—"
        var text = year
        if sort == .rating { text += " · " + sectionLabel(section) }
        return text
    }

    // MARK: Sorting

    func sortName(_ sort: WallSort) -> String { self("sort.\(sort.rawValue)") }

    func sortRow(_ sort: WallSort, query: WallQuery) -> String {
        guard query.sort == sort else { return sortName(sort) }
        let way = query.direction == sort.defaultDirection ? "natural" : "reversed"
        return format("sort.selected", sortName(sort), self("sort.\(sort.rawValue).\(way)"))
    }

    // MARK: No results

    func activeFilters(_ query: WallQuery) -> String {
        var names: [String] = []
        if query.category != .all { names.append(category(query.category)) }
        if query.unwatched { names.append(self("flt.unwatched")) }
        if query.longUnwatched { names.append(self("flt.long")) }
        if query.uhd4K { names.append(self("flt.4k")) }
        if query.hdr { names.append(self("flt.hdr")) }
        if let year = query.year { names.append(format("flt.yearValue", year)) }
        if let genre = query.genre { names.append(genre) }
        return names.map { format("nores.quoted", $0) }.joined(separator: self("nores.joiner"))
    }
}
