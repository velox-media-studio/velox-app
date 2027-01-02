// Pure rules behind the file source screens: names, sorting, the
// fast-scroll labels and which rows of a long list exist. Foundation only.
import Foundation

/// A file name cut into the part that may be shortened and the parts that are
/// always shown (episode number and extension).
nonisolated struct FileNameParts: Sendable, Equatable {
    var head: String
    /// Episode number or extra number; empty when the name has none.
    var key: String
    var tail: String
    /// Extension with its dot; empty when there is none.
    var ext: String

    private static let extensionPattern = try! NSRegularExpression(pattern: "\\.[A-Za-z0-9]{2,4}$")
    /// Episode or extra numbers: " - 05", S01E02, 第05集, 第5话, EP05, E05, [05]
    /// and 花絮. Years and picture heights are not episode numbers.
    private static let keyPattern = try! NSRegularExpression(
        pattern: "^(.*?)("
            + " - (?!(?:480|576|720)(?![0-9]))[0-9]{2,3}(?:[vV][0-9])?(?=[ \\[(]|$)"
            + "|[Ss][0-9]{1,2}[Ee][0-9]{1,3}(?![0-9])"
            + "|第 ?[0-9]{1,4} ?[集话話]"
            + "|(?<![A-Za-z])(?:EP|Ep|ep|E)[0-9]{1,3}(?![0-9A-Za-z])"
            + "|\\[(?!(?:480|576|720)\\])[0-9]{2,3}(?:[vV][0-9])?\\]"
            + "|\\.花絮\\.[0-9]+"
            + ")(.*)$"
    )

    /// The extension with its dot, or nothing.
    static func fileExtension(of name: String) -> String {
        let whole = NSRange(name.startIndex..., in: name)
        guard let match = extensionPattern.firstMatch(in: name, range: whole),
              let range = Range(match.range, in: name)
        else { return "" }
        return String(name[range])
    }

    init(_ name: String) {
        var base = name
        ext = Self.fileExtension(of: name)
        if !ext.isEmpty { base = String(name.dropLast(ext.count)) }
        let baseRange = NSRange(base.startIndex..., in: base)
        if let match = Self.keyPattern.firstMatch(in: base, range: baseRange),
           let first = Range(match.range(at: 1), in: base),
           let second = Range(match.range(at: 2), in: base),
           let third = Range(match.range(at: 3), in: base) {
            head = String(base[first])
            key = String(base[second])
            tail = String(base[third])
        } else {
            head = base
            key = ""
            tail = ""
        }
    }

    /// How much of the end of a name without an episode number is kept.
    static let keptEnd = 12

    /// The name as whole as `fits` allows. With an episode number, the release
    /// text after it gives way first and then the middle of what is before it.
    /// Without one the middle goes, so that "Part 2" or "CD1" stay apart.
    /// The episode number and the extension are always there.
    func shortened(fits: (String) -> Bool) -> String {
        let full = head + key + tail + ext
        if fits(full) { return full }
        let front = Array(head)
        /// The longest of `make(0...limit)` that fits, or `make(0)`.
        func longest(_ limit: Int, _ make: (Int) -> String) -> String {
            var low = 0
            var high = max(0, limit)
            while low < high {
                let middle = (low + high + 1) / 2
                if fits(make(middle)) { low = middle } else { high = middle - 1 }
            }
            return make(low)
        }
        if !key.isEmpty {
            let back = Array(tail)
            let cut = longest(back.count - 1) { head + key + String(back.prefix($0)) + "…" + ext }
            if !back.isEmpty, fits(cut) { return cut }
            return longest(front.count - 1) {
                String(front.prefix(($0 + 1) / 2)) + "…" + String(front.suffix($0 / 2))
                    + key + (tail.isEmpty ? "" : "…") + ext
            }
        }
        let end = String(front.suffix(Self.keptEnd))
        let middle = longest(front.count - Self.keptEnd - 1) { String(front.prefix($0)) + "…" + end + ext }
        if front.count > Self.keptEnd, fits(middle) { return middle }
        return longest(front.count - 1) { "…" + String(front.suffix($0)) + ext }
    }

    /// The name with break opportunities after `.`, `_` and `]`, for places
    /// that show all of it. The extension never starts a line of its own.
    static func wrappable(_ name: String) -> String {
        let ext = fileExtension(of: name)
        var result = ""
        let base = Array(name.dropLast(ext.count))
        func isLoneDigit(_ index: Int, step: Int) -> Bool {
            guard base.indices.contains(index), base[index].isNumber else { return false }
            return !base.indices.contains(index + step) || !base[index + step].isNumber
        }
        for (index, character) in base.enumerated() {
            result.append(character)
            // "7.1" and "2.0" stay whole.
            let inNumber = character == "." && isLoneDigit(index - 1, step: -1) && isLoneDigit(index + 1, step: 1)
            if !inNumber, character == "." || character == "_" || character == "]" { result.append("\u{200B}") }
        }
        return result + ext
    }
}

extension FolderEntry {
    nonisolated var isAudio: Bool {
        let lower = name.lowercased()
        return ["flac", "mp3", "m4a", "aac", "wav", "ogg", "opus"].contains { lower.hasSuffix("." + $0) }
    }

    nonisolated var isPlayable: Bool { !isFolder && category == .video && !isDisc }
    nonisolated var isSeen: Bool { watched || progress?.watched == true }

    /// Where playback would continue, when the file is partly watched.
    nonisolated var resumeMs: UInt64? {
        guard !isSeen, let progress else { return nil }
        let total = progress.durationMs > 0 ? progress.durationMs : (durationMs ?? 0)
        guard PlaybackRule.isInProgress(positionMs: progress.positionMs, durationMs: total) else { return nil }
        return progress.positionMs
    }

    /// "Play from start" is only another choice when "play" would not.
    nonisolated var offersPlayFromStart: Bool { resumeMs != nil }

    /// 0...1 for the bar under the thumbnail.
    nonisolated var progressFraction: Double? {
        guard let resumeMs, let progress else { return nil }
        let total = progress.durationMs > 0 ? progress.durationMs : (durationMs ?? 0)
        guard total > 0 else { return nil }
        return min(1, Double(resumeMs) / Double(total))
    }
}

extension FolderEntry {
    /// A file with nothing in it. A size the source did not give is not zero.
    nonisolated var isEmptyFile: Bool { !isFolder && sizeBytes == 0 }
}

nonisolated enum SourceRules {
    /// Lists longer than this create only the rows on screen.
    static let largeFolder = 200
    /// No more rows than this exist at once in a long list.
    static let rowLimit = 80

    /// About how wide a name is in the system font, without measuring it.
    static func estimatedWidth(_ name: String, fontSize: Double) -> Double {
        var ems = 0.0
        for scalar in name.unicodeScalars {
            switch scalar {
            case "0"..."9": ems += 0.63
            case "a"..."z": ems += 0.55
            case "A"..."Z": ems += 0.68
            case " ", ".", ",", "'", ":": ems += 0.28
            case "[", "]", "(", ")", "-": ems += 0.42
            default: ems += scalar.value >= 0x2E80 ? 1 : 0.6
            }
        }
        return ems * fontSize
    }

    /// Whether any name of a long folder needs a second line: its rows all
    /// have one height.
    static func needsTwoLines(_ entries: [FolderEntry], width: Double, fontSize: Double) -> Bool {
        width > 0 && entries.contains { estimatedWidth($0.name, fontSize: fontSize) > width }
    }

    /// How many files to mention at the end of a folder's list, or nothing. An
    /// empty list says so in its own message.
    static func hiddenHint(complete: Bool, hidden: UInt64, showAll: Bool, entries: Int) -> UInt64? {
        complete && !showAll && hidden > 0 && entries > 0 ? hidden : nil
    }

    /// Folders first, then by the chosen field; ties go by name.
    static func sorted(_ entries: [FolderEntry], order: FolderOrder, locale: Locale) -> [FolderEntry] {
        func byName(_ a: FolderEntry, _ b: FolderEntry) -> ComparisonResult {
            a.name.compare(b.name, options: [.numeric, .caseInsensitive], range: nil, locale: locale)
        }
        func compare<T: Comparable>(_ a: T, _ b: T) -> ComparisonResult {
            a == b ? .orderedSame : (a < b ? .orderedAscending : .orderedDescending)
        }
        return entries.sorted { a, b in
            if a.isFolder != b.isFolder { return a.isFolder }
            var result: ComparisonResult = .orderedSame
            switch order.field {
            case .name: break
            case .modified: result = compare(a.modifiedAtEpochSec ?? 0, b.modifiedAtEpochSec ?? 0)
            case .size: result = compare(a.sizeBytes ?? 0, b.sizeBytes ?? 0)
            case .duration: result = compare(a.durationMs ?? 0, b.durationMs ?? 0)
            }
            if result == .orderedSame { result = byName(a, b) }
            return result == (order.descending ? .orderedDescending : .orderedAscending)
        }
    }

    /// The first entry whose name starts with what was typed. A leading
    /// `[...]` tag is skipped as well.
    static func typeAheadIndex(_ entries: [FolderEntry], typed: String) -> Int? {
        let needle = typed.lowercased()
        guard !needle.isEmpty else { return nil }
        return entries.firstIndex { entry in
            let name = entry.name.lowercased()
            if name.hasPrefix(needle) { return true }
            guard name.hasPrefix("["), let end = name.firstIndex(of: "]") else { return false }
            return name[name.index(after: end)...].drop(while: { $0 == " " }).hasPrefix(needle)
        }
    }

    /// The selection after pressing an arrow key.
    static func movedSelection(_ current: Int?, by delta: Int, count: Int) -> Int? {
        guard count > 0 else { return nil }
        guard let current else { return 0 }
        return min(count - 1, max(0, current + delta))
    }

    /// The entries that exist for a scroll position in a list of equal rows.
    static func visibleRange(
        offset: Double, viewport: Double, rowHeight: Double, count: Int, columns: Int = 1, overscan: Int = 4
    ) -> Range<Int> {
        guard count > 0, rowHeight > 0, columns > 0 else { return 0..<0 }
        let rows = (count + columns - 1) / columns
        let first = min(rows - 1, max(0, Int((max(0, offset) / rowHeight).rounded(.down)) - overscan))
        let onScreen = Int((max(0, viewport) / rowHeight).rounded(.up)) + 1
        let wanted = min(onScreen + overscan * 2, max(1, rowLimit / columns))
        let last = min(rows, first + wanted)
        return (first * columns)..<min(count, last * columns)
    }
}

/// What the fast-scroll rail writes when a list is sorted by name.
nonisolated enum RailScale: Sendable, Equatable {
    case initials, years
    /// Only the knob; the bubble shows the start of the name.
    case plain

    /// Initials when there are at least three and none comes back after another.
    /// Otherwise years when the dates run the same way as the names and cover
    /// at least two. Folders sit apart at the top and are not looked at.
    static func ofNames(_ entries: [FolderEntry], timeZone: TimeZone = .current) -> RailScale {
        // Short lists have no rail.
        guard entries.count > SourceRules.largeFolder else { return .plain }
        var seen: Set<String> = []
        var previous = ""
        var split = false
        var rising = true
        var falling = true
        var earliest = Int64.max
        var latest = Int64.min
        var dated = true
        var last: Int64?
        for entry in entries where !entry.isFolder {
            let initial = RailLabel.initial(of: entry.name)
            if initial != previous {
                if !seen.insert(initial).inserted { split = true }
                previous = initial
            }
            guard let date = entry.modifiedAtEpochSec else {
                dated = false
                continue
            }
            if let last {
                if date < last { rising = false }
                if date > last { falling = false }
            }
            last = date
            earliest = min(earliest, date)
            latest = max(latest, date)
        }
        if seen.count >= 3, !split { return .initials }
        guard dated, rising || falling, earliest <= latest,
              SourceFormat.dateParts(earliest, timeZone: timeZone).year
                != SourceFormat.dateParts(latest, timeZone: timeZone).year
        else { return .plain }
        return .years
    }
}

/// What the fast-scroll rail says about an entry: `detailed` for the bubble,
/// otherwise for a tick of the scale.
nonisolated enum RailLabel {
    static func initial(of name: String) -> String { name.first.map { String($0).uppercased() } ?? "" }

    static func text(
        for entry: FolderEntry, field: FolderSortField, scale: RailScale = .initials, detailed: Bool,
        locale: Locale, timeZone: TimeZone = .current
    ) -> String {
        func date() -> String {
            let parts = SourceFormat.dateParts(entry.modifiedAtEpochSec ?? 0, timeZone: timeZone)
            guard detailed else { return String(parts.year) }
            if SourceFormat.isChinese(locale) { return "\(parts.year) 年 \(parts.month) 月" }
            return "\(SourceFormat.englishMonth(parts.month)) \(parts.year)"
        }
        switch field {
        case .name:
            switch scale {
            case .initials: return initial(of: entry.name)
            case .years: return date()
            case .plain: return detailed ? String(entry.name.prefix(12)) : ""
            }
        case .size:
            return SourceFormat.size(entry.sizeBytes ?? 0)
        case .duration:
            return VeloxFormat.clock(milliseconds: entry.durationMs ?? 0)
        case .modified:
            return date()
        }
    }
}

nonisolated enum SourceFormat {
    static func isChinese(_ locale: Locale) -> Bool { locale.identifier.lowercased().hasPrefix("zh") }

    static func size(_ bytes: UInt64) -> String {
        let value = Double(bytes)
        if value >= 1e9 { return String(format: "%.1f GB", value / 1e9) }
        if value >= 1e6 { return String(format: "%.0f MB", value / 1e6) }
        if value >= 1e3 { return String(format: "%.0f KB", value / 1e3) }
        return "\(bytes) B"
    }

    static func dateParts(_ epochSec: Int64, timeZone: TimeZone = .current) -> (year: Int, month: Int, day: Int) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let parts = calendar.dateComponents([.year, .month, .day], from: Date(timeIntervalSince1970: Double(epochSec)))
        return (parts.year ?? 1970, parts.month ?? 1, parts.day ?? 1)
    }

    static func isoDate(_ epochSec: Int64, timeZone: TimeZone = .current) -> String {
        let p = dateParts(epochSec, timeZone: timeZone)
        return String(format: "%04d-%02d-%02d", p.year, p.month, p.day)
    }

    static func monthDay(_ epochSec: Int64, locale: Locale, timeZone: TimeZone = .current) -> String {
        let p = dateParts(epochSec, timeZone: timeZone)
        return isChinese(locale) ? "\(p.month) 月 \(p.day) 日" : "\(englishMonth(p.month)) \(p.day)"
    }

    static func englishMonth(_ month: Int) -> String {
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][max(1, min(12, month)) - 1]
    }
}
