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

    /// "2023 年"; the number goes in as text so it is never grouped.
    func yearName(_ year: Int) -> String {
        format("flt.yearValue", String(year))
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
            return format("stopped.day", weekday(day), time)
        case .date(let month, let day):
            return format("stopped.day", format("monthDay", month, day), time)
        }
    }

    /// The line above the hero's title: when and where playback stopped, or
    /// which episode was finished when the next one has not been started.
    func eyebrow(_ item: ContinueItem, now: Date) -> String {
        guard item.isNextEpisode else { return stoppedLine(item, now: now) }
        guard let previous = item.previousEpisodeNumber else { return self("next.unknown") }
        let date = Date(timeIntervalSince1970: TimeInterval(item.lastActivityAtEpochSec))
        let number = Int(previous)
        switch StoppedWhen.of(date, now: now, calendar: calendar) {
        case .today: return format("finished.today", number)
        case .lastNight: return format("finished.lastNight", number)
        case .yesterday: return format("finished.yesterday", number)
        case .weekday(let day): return format("finished.day", weekday(day), number)
        case .date(let month, let day): return format("finished.day", format("monthDay", month, day), number)
        }
    }

    /// "周三" in Chinese, "Wednesday" in English; 1 is Sunday.
    private func weekday(_ day: Int) -> String {
        let formatter = DateFormatter()
        formatter.locale = locale
        let names: [String] = isEnglish ? formatter.weekdaySymbols : formatter.shortWeekdaySymbols
        return names[(day - 1) % 7]
    }

    /// The line under the hero's title.
    func heroDetail(_ item: ContinueItem) -> String {
        guard item.isNextEpisode, let episode = item.episode else { return remaining(item) }
        let length = VeloxFormat.durationText(milliseconds: item.durationMs, locale: locale)
        guard episode.seasonNumber > 0 else {
            return format("next.card", Int(episode.episodeNumber), length)
        }
        return format("next.detail", Int(episode.seasonNumber), Int(episode.episodeNumber), length)
    }

    func playTitle(_ item: ContinueItem) -> String {
        guard item.isNextEpisode, let episode = item.episode else { return self("resume") }
        return format("next.play", Int(episode.episodeNumber))
    }

    /// What a screen reader says for the main button.
    func playSentence(_ item: ContinueItem) -> String {
        let name = title(item.title, original: item.originalTitle)
        guard item.isNextEpisode, let episode = item.episode else {
            return format("a11y.resume", name, remaining(item))
        }
        return format("a11y.next", name, Int(episode.episodeNumber))
    }

    func remaining(_ item: ContinueItem) -> String {
        VeloxFormat.remainingText(milliseconds: item.remainingMs, locale: locale)
    }

    /// The line under a title in "also watching".
    func continueDetail(_ item: ContinueItem) -> String {
        guard let episode = item.episode else { return remaining(item) }
        if item.isNextEpisode {
            return format("next.card", Int(episode.episodeNumber),
                          VeloxFormat.durationText(milliseconds: item.durationMs, locale: locale))
        }
        return format("episodeLeft", Int(episode.episodeNumber), remaining(item))
    }

    // MARK: Posters

    /// One whole sentence for a screen reader.
    func posterSentence(_ item: WallItem) -> String {
        var parts = [title(item.title, original: item.originalTitle)]
        if let year = item.year { parts.append(format("a11y.year", String(year))) }
        if item.mediaType == .show { parts.append(self("a11y.show")) }
        if let percent = item.progressPercent, percent > 0 {
            parts.append(format("a11y.watchedTo", Int(percent)))
        } else if item.watched {
            parts.append(self("a11y.watched"))
        }
        if let left = item.unwatchedEpisodes, left > 0 { parts.append(format("a11y.episodesLeft", Int(left))) }
        if !item.available { parts.append(self("a11y.offline")) }
        let marks = QualityBadgeRules.poster(item.badges)
        if !marks.isEmpty { parts.append(QualityBadgeRules.spoken(marks, locale: locale)) }
        return parts.joined(separator: self("a11y.separator")) + self("a11y.end")
    }

    func sectionLabel(_ label: WallSectionLabel) -> String {
        switch label {
        case .letter(let letter): return letter
        case .year(let year): return year.map(yearName) ?? "—"
        case .month(let year, let month): return format("month", String(year), month)
        case .rating(let rating):
            return rating.map { format("ratingValue", String(format: "%.1f", $0)) } ?? "—"
        }
    }

    /// The line under a title on iPad and Mac; it follows the sorting.
    func caption(_ item: WallItem, sort: WallSort) -> String {
        let section = WallSectioning.label(for: item, sort: sort, calendar: calendar)
        let year = item.year.map(String.init) ?? "—"
        var text = year
        if item.mediaType == .show, let seasons = item.seasonCount, seasons >= 2 {
            text += " · " + format("seasons", Int(seasons))
        }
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
        if let year = query.year { names.append(yearName(year)) }
        if let genre = query.genre { names.append(genre) }
        return names.map { format("nores.quoted", $0) }.joined(separator: self("nores.joiner"))
    }
}
