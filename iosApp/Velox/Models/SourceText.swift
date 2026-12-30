// Pure rules behind the file source screens: names, sorting, filtering, the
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
    private static let keyPattern = try! NSRegularExpression(
        pattern: "^(.*?)( - [0-9]{2,3}(?= )|S[0-9]{2}E[0-9]{2}|\\.花絮\\.[0-9]+)(.*)$"
    )

    init(_ name: String) {
        var base = name
        ext = ""
        let whole = NSRange(name.startIndex..., in: name)
        if let match = Self.extensionPattern.firstMatch(in: name, range: whole),
           let range = Range(match.range, in: name) {
            ext = String(name[range])
            base = String(name[..<range.lowerBound])
        }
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

    /// The name with break opportunities after `.`, `_` and `]`, for places
    /// that show all of it.
    static func wrappable(_ name: String) -> String {
        var result = ""
        for character in name {
            result.append(character)
            if character == "." || character == "_" || character == "]" { result.append("\u{200B}") }
        }
        return result
    }
}

/// Picture-quality tags read from a file name.
nonisolated enum FileBadge: Sendable, Equatable {
    case uhd, dolbyVision, hdr

    static func badges(in name: String) -> [FileBadge] {
        var result: [FileBadge] = []
        let upper = name.uppercased()
        if upper.contains("2160P") || upper.contains("_4K") { result.append(.uhd) }
        if upper.contains(".DV.") {
            result.append(.dolbyVision)
        } else if upper.contains("HDR") {
            result.append(.hdr)
        }
        return result
    }
}

extension FolderEntry {
    nonisolated var isAudio: Bool {
        let lower = name.lowercased()
        return ["flac", "mp3", "m4a", "aac", "wav", "ogg", "opus"].contains { lower.hasSuffix("." + $0) }
    }

    nonisolated var isPlayable: Bool { !isFolder && category == .video }
    nonisolated var isSeen: Bool { watched || progress?.watched == true }

    /// Where playback would continue, when the file is partly watched.
    nonisolated var resumeMs: UInt64? {
        guard !isSeen, let progress, progress.positionMs > 0 else { return nil }
        return progress.positionMs
    }

    /// 0...1 for the bar under the thumbnail.
    nonisolated var progressFraction: Double? {
        guard let resumeMs, let progress else { return nil }
        let total = progress.durationMs > 0 ? progress.durationMs : (durationMs ?? 0)
        guard total > 0 else { return nil }
        return min(1, Double(resumeMs) / Double(total))
    }
}

nonisolated enum SourceRules {
    /// Lists longer than this create only the rows on screen.
    static let largeFolder = 200
    /// No more rows than this exist at once in a long list.
    static let rowLimit = 80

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

    /// "Find in this folder": file name or recognised title, ignoring case.
    static func filtered(_ entries: [FolderEntry], query: String) -> [FolderEntry] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return entries }
        return entries.filter { entry in
            entry.name.range(of: needle, options: [.caseInsensitive, .widthInsensitive]) != nil
                || entry.title?.range(of: needle, options: [.caseInsensitive, .widthInsensitive]) != nil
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

/// What the fast-scroll rail says about an entry.
nonisolated enum RailLabel {
    static func text(
        for entry: FolderEntry, field: FolderSortField, detailed: Bool, locale: Locale,
        timeZone: TimeZone = .current
    ) -> String {
        switch field {
        case .name:
            return entry.name.first.map { String($0).uppercased() } ?? ""
        case .size:
            return SourceFormat.size(entry.sizeBytes ?? 0)
        case .duration:
            return VeloxFormat.clock(milliseconds: entry.durationMs ?? 0)
        case .modified:
            let parts = SourceFormat.dateParts(entry.modifiedAtEpochSec ?? 0, timeZone: timeZone)
            guard detailed else { return String(parts.year) }
            if SourceFormat.isChinese(locale) { return "\(parts.year) 年 \(parts.month) 月" }
            return "\(SourceFormat.englishMonth(parts.month)) \(parts.year)"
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
