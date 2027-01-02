// Text of the add source screens, from `AddSource.xcstrings`.
import Foundation

struct SourceSetupStrings: Sendable {
    let locale: Locale

    nonisolated init(locale: Locale) { self.locale = locale }

    func callAsFunction(_ key: String) -> String {
        L10n.string("a." + key, locale: locale, table: "AddSource")
    }

    func callAsFunction(_ key: String, _ arguments: CVarArg...) -> String {
        String(format: self(key), locale: nil, arguments: arguments)
    }

    private func count(_ key: String, _ value: UInt64) -> String {
        self(value == 1 ? key + ".one" : key, Int(value))
    }

    static func kindName(_ kind: SourceKind) -> String {
        switch kind {
        case .webdav: "WebDAV"
        case .smb: "SMB"
        case .local: "Local"
        case .jellyfin: "Jellyfin"
        case .emby: "Emby"
        case .plex: ""
        }
    }

    func addressExample(_ kind: SourceKind) -> String {
        switch kind {
        case .webdav: "https://nas.example/dav"
        case .jellyfin, .emby, .plex: "192.168.1.31:8096"
        case .smb, .local: "192.168.1.20"
        }
    }

    func message(_ problem: SetupProblem) -> String {
        switch problem {
        case .unreachable(let address):
            let text = self("error.unreachable", address, DeviceName.inSentence(locale))
            #if os(iOS)
            return text + self("error.unreachable.localNetwork")
            #else
            return text
            #endif
        case .noLocalNetwork: return self("localNetwork.title") + "\n" + self("localNetwork.text")
        case .wrongPassword: return self("error.wrongPassword")
        case .notAServer(let kind):
            if kind.isMediaServer { return self("error.notAMediaServer") }
            return self("error.notAServer", Self.kindName(kind))
        case .invalidAddress(let kind): return self("error.invalidAddress", addressExample(kind))
        case .permissionDenied: return self("error.permissionDenied")
        case .folderNotFound: return self("error.notFound")
        case .shareListingDenied: return self("error.shareListing")
        case .alreadyAdded: return self("error.alreadyAdded")
        case .keychain: return self("error.keychain")
        case .storage: return self("error.storage")
        case .connectFailed: return self("error.connect")
        case .saveFailed: return self("error.save")
        case .tooOld(let version, let minimum): return self("error.tooOld", version, minimum)
        case .accountDisabled: return self("error.accountDisabled")
        case .addressChanged(let address): return self("error.addressChanged", address)
        case .timedOut: return self("error.timedOut")
        case .differentServer: return self("error.differentServer")
        }
    }

    func folderKind(_ kind: FolderKind) -> String {
        switch kind {
        case .auto: self("kind.auto")
        case .movie: self("kind.movie")
        case .show: self("kind.show")
        }
    }

    /// The line under a folder: the first of folders, videos and photos there are.
    func counts(_ counts: SetupFolderCounts) -> String {
        if counts.folders > 0 { return count("count.folders", counts.folders) }
        if counts.over2000 { return self("count.over") }
        if counts.videos > 0 { return count("count.videos", counts.videos) }
        if counts.photos > 0 { return count("count.photos", counts.photos) }
        return self("count.none")
    }

    /// "126 movies" or "38 shows" under a library of a media server.
    func libraryCounts(_ counts: SetupFolderCounts, kind: FolderKind) -> String {
        switch kind {
        case .movie: count("count.movies", counts.videos)
        case .show: count("count.shows", counts.folders)
        case .auto: ""
        }
    }

    func addLibraries(_ libraries: Int) -> String {
        libraries == 0 ? self("folders.none") : count("libraries.start", UInt64(libraries))
    }

    func startScan(_ folders: Int) -> String {
        folders == 0 ? self("folders.none") : count("folders.start", UInt64(folders))
    }
}
