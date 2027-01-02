// Text of the settings pages, from `Settings.xcstrings`, and the rules that
// turn source data into lines of text.
import Foundation

struct SettingsStrings: Sendable {
    let locale: Locale

    nonisolated init(locale: Locale) { self.locale = locale }

    func callAsFunction(_ key: String) -> String {
        L10n.string("t." + key, locale: locale, table: "Settings")
    }

    func callAsFunction(_ key: String, _ arguments: CVarArg...) -> String {
        String(format: self(key), locale: nil, arguments: arguments)
    }

    private func count(_ key: String, _ value: UInt64) -> String {
        self(value == 1 ? key + ".one" : key, Int(value))
    }

    func joined(_ parts: [String]) -> String {
        parts.filter { !$0.isEmpty }.joined(separator: self("separator"))
    }

    // MARK: Source list

    /// Beside "Sources" on the first settings page.
    func summary(_ sources: [SourceItem]) -> String {
        guard !sources.isEmpty else { return self("sources.none") }
        let total = count("sources.count", UInt64(sources.count))
        let offline = sources.filter { $0.state == .offline }.count
        return offline == 0 ? total : joined([total, self("sources.offline", offline)])
    }

    func kind(_ kind: SourceKind) -> String {
        switch kind {
        case .local: self("kind.local")
        case .smb: "SMB"
        case .webdav: "WebDAV"
        case .jellyfin, .emby, .plex: self("kind.server")
        }
    }

    func state(_ state: SourceState, scanning: Bool) -> String {
        switch state {
        case .offline: self("state.offline")
        case .wrongPassword: self("state.wrongPassword")
        case .certificateChanged: self("state.certificateChanged")
        case .certificateUntrusted: self("state.certificateUntrusted")
        case .keychainUnavailable: self("state.keychain")
        case .notFound: self("state.notFound")
        case .connecting: self("state.connecting")
        case .unknown, .online: self(scanning ? "state.scanning" : "state.online")
        }
    }

    func sourceLine(_ source: SourceItem, scanning: Bool) -> String {
        joined([
            kind(source.kind), state(source.state, scanning: scanning),
            count("inLibrary", source.libraryItemCount),
        ])
    }

    // MARK: One source

    func problem(_ problem: SourceProblem, server: Bool = false, failure: ServerFailure? = nil) -> String {
        if server {
            switch failure {
            case .addressChanged(let address): return self("problem.server.moved", address)
            case .accountDisabled: return self("problem.server.disabled")
            case .tooOld(let version, let minimum): return self("problem.server.tooOld", version, minimum)
            case .differentServer: return self("problem.server.different")
            case .timedOut, nil: break
            }
            if problem == .wrongPassword { return self("problem.server.signIn") }
            if problem == .offline { return self("problem.server.offline") }
        }
        return switch problem {
        case .offline: self("problem.offline", DeviceName.inSentence(locale))
        case .wrongPassword: self("problem.wrongPassword")
        case .certificateUntrusted: self("problem.certificateUntrusted")
        case .certificateChanged: self("problem.certificateChanged")
        case .keychain: self("problem.keychain")
        case .folderGone: self("problem.folderGone")
        }
    }

    /// `nil` when nothing in the app can fix it.
    func fix(_ problem: SourceProblem, server: Bool = false, failure: ServerFailure? = nil) -> String? {
        if server {
            if case .addressChanged = failure { return self("fix.signIn") }
            if problem == .wrongPassword { return self("fix.signIn") }
        }
        return switch problem {
        case .offline: self("fix.reconnect")
        case .wrongPassword: self("fix.password")
        case .certificateUntrusted, .certificateChanged: self("fix.certificate")
        case .keychain: nil
        case .folderGone: self("fix.folder")
        }
    }

    func folderRule(_ rule: LibraryFolderRule) -> String {
        switch rule.kind {
        case .auto: self("folder.auto")
        case .movie: self("folder.movie")
        case .show: self("folder.show")
        }
    }

    func folderName(_ path: String) -> String {
        path.isEmpty ? self("folder.root") : path.split(separator: "/").joined(separator: " / ")
    }

    /// "Today 20:14", "Yesterday 20:14", "Dec 26", or with the year.
    func date(_ epochSec: Int64, now: Date, timeZone: TimeZone = .current) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let date = Date(timeIntervalSince1970: Double(epochSec))
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        let days = calendar.dateComponents(
            [.day], from: calendar.startOfDay(for: date), to: calendar.startOfDay(for: now)
        ).day ?? 0
        let time = String(format: "%02d:%02d", parts.hour ?? 0, parts.minute ?? 0)
        if days == 0 { return self("date.today", time) }
        if days == 1 { return self("date.yesterday", time) }
        let day = SourceFormat.monthDay(epochSec, locale: locale, timeZone: timeZone)
        let year = parts.year ?? 1970
        guard year != calendar.component(.year, from: now) else { return day }
        return SourceFormat.isChinese(locale) ? "\(year) 年 \(day)" : "\(day), \(year)"
    }

    /// The value of "Last scan". `added` is set for a scan that finished since
    /// the app was opened.
    func lastScan(
        _ source: SourceItem, scan: ScanState?, added: UInt64?, now: Date, timeZone: TimeZone = .current
    ) -> String {
        if let scan, !scan.phase.isFinal {
            guard case .identifying(_, let done, let total, let listed) = scan.phase else {
                return self("state.scanning")
            }
            return listed ? self("scan.progress", Int(done), Int(total)) : self("scan.seen", Int(total))
        }
        guard let at = source.lastScanAtEpochSec else { return self("scan.never") }
        let when = date(at, now: now, timeZone: timeZone)
        if let result = source.lastScanResult, result != .completed {
            return joined([self("scan.unfinished"), when])
        }
        guard let added else { return when }
        return joined([when, added == 0 ? self("scan.noneAdded") : count("scan.added", added)])
    }

    /// Removing a media server also signs out there.
    func removalText(items: UInt64, server: Bool) -> String {
        server ? removalText(items: items) + self("remove.server") : removalText(items: items)
    }

    func removalText(items: UInt64) -> String {
        items == 0 ? self("remove.empty") : count("remove.text", items)
    }

    func cacheSize(_ bytes: UInt64) -> String { SourceFormat.size(bytes) }
}
