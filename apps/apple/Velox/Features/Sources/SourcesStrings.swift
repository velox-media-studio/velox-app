// Text of the file source screens, from `Sources.xcstrings`.
import SwiftUI

struct SourcesStrings {
    let locale: Locale

    func callAsFunction(_ key: String) -> String {
        L10n.string("s." + key, locale: locale, table: "Sources")
    }

    func callAsFunction(_ key: String, _ arguments: CVarArg...) -> String {
        String(format: L10n.string("s." + key, locale: locale, table: "Sources"), locale: nil, arguments: arguments)
    }

    private func count(_ key: String, _ value: UInt64) -> String {
        self(value == 1 ? key + ".one" : key, Int(value))
    }

    func joined(_ parts: [String]) -> String {
        parts.filter { !$0.isEmpty }.reduce("") { $0.isEmpty ? $1 : self("list.separator", $0, $1) }
    }

    var deviceName: String { DeviceName.name(locale) }

    func sourceName(_ source: SourceItem) -> String {
        source.displayAddress == appFolderAddress ? self("appFolder") : source.name
    }

    func kind(_ kind: SourceKind) -> String {
        switch kind {
        case .local: self("kind.local")
        case .smb: self("kind.smb")
        case .webdav: self("kind.webdav")
        case .jellyfin, .emby, .plex: self("kind.server")
        }
    }

    /// Second line of a source row, without the kind.
    func state(_ source: SourceItem, scan: ScanState?) -> String {
        if let scan, !scan.phase.isFinal {
            if case .identifying(_, let done, let total, true) = scan.phase {
                return self("scan.progress", Int(done), Int(total))
            }
            return self("scan.listing")
        }
        switch source.state {
        case .unknown: return ""
        case .connecting: return self("state.connecting")
        case .online: return self("state.online")
        case .offline:
            guard let seen = source.lastConnectedAtEpochSec else { return self("state.offline") }
            return self("state.offlineSince", SourceFormat.monthDay(seen, locale: locale))
        case .wrongPassword: return self("state.wrongPassword")
        case .certificateUntrusted, .certificateChanged: return self("state.certificate")
        case .keychainUnavailable: return self("state.keychain")
        case .notFound: return self("state.notFound")
        }
    }

    /// The same in as few words as possible, for a row too narrow for all of it.
    func shortState(_ source: SourceItem, scan: ScanState?) -> String {
        if let scan, !scan.phase.isFinal {
            if case .identifying(_, let done, let total, true) = scan.phase { return "\(done) / \(total)" }
            return self("scan.listing")
        }
        return source.state == .offline ? self("state.offline") : state(source, scan: scan)
    }

    /// "96 folders, 12 files" under a folder.
    func summary(_ summary: FolderSummary?) -> String {
        guard let summary else { return "" }
        if summary.locked { return self("count.noAccess") }
        if summary.unreadable { return self("count.unreadable") }
        var parts: [String] = []
        if summary.folderCount > 0 { parts.append(count("count.folders", summary.folderCount)) }
        if summary.videoCount > 0 {
            parts.append(summary.over2000 ? self("count.files.over") : count("count.files", summary.videoCount))
        }
        if parts.isEmpty, summary.photoCount > 0 { parts.append(count("count.photos", summary.photoCount)) }
        if parts.isEmpty { parts.append(self(summary.otherCount > 0 ? "count.noPlayable" : "count.emptyFolder")) }
        return joined(parts)
    }

    /// Caption under the folder's header.
    func contents(of entries: [FolderEntry], showingAll: Bool, truncated: Bool = false) -> String {
        let folders = UInt64(entries.filter(\.isFolder).count)
        let files = UInt64(entries.count) - folders
        var parts: [String] = []
        if folders > 0 { parts.append(count("count.folders", folders)) }
        if files > 0 { parts.append(count("count.files", files)) }
        if showingAll { parts.append(self("showingAll")) }
        if truncated { parts.append(self("truncated", entries.count)) }
        return joined(parts)
    }

    func hiddenFiles(_ value: UInt64) -> String { count("msg.empty.text", value) }
    /// The line at the end of a list that leaves some files out.
    func moreHidden(_ value: UInt64) -> String { count("moreHidden", value) }

    /// The words after a video's size; the quality badges are drawn apart.
    func badges(_ entry: FolderEntry, details: FileDetails?) -> [String] {
        guard !entry.isFolder, entry.category == .video, details?.subtitle != nil else { return [] }
        return [self("badge.subtitle")]
    }

    /// The line under a file's name.
    func note(_ entry: FolderEntry) -> String? { entry.isDisc ? self("disc.note") : entry.title }

    func size(_ entry: FolderEntry) -> String { entry.isEmptyFile ? "" : entry.sizeBytes.map(SourceFormat.size) ?? "" }

    func duration(_ entry: FolderEntry) -> String {
        entry.durationMs.map { VeloxFormat.clock(milliseconds: $0) } ?? ""
    }

    func resume(_ entry: FolderEntry) -> String {
        entry.resumeMs.map { self("resumeAt", VeloxFormat.clock(milliseconds: $0)) } ?? ""
    }

    /// One sentence for screen readers.
    func spoken(_ entry: FolderEntry, summary: FolderSummary?, details: FileDetails?) -> String {
        if entry.isFolder {
            return joined([
                entry.name, self("folder"), self.summary(summary), entry.inLibrary == true ? self("inLibrary") : "",
            ])
        }
        if entry.isEmptyFile { return joined([entry.name, self("emptyFile")]) }
        return joined([
            entry.name, note(entry) ?? "", size(entry), duration(entry), resume(entry),
            entry.isSeen ? self("watched") : "",
            QualityBadgeRules.spoken(QualityBadgeRules.compact(entry.badges), locale: locale),
        ] + badges(entry, details: details))
    }
}
