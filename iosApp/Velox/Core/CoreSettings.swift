import Foundation

/// Where the core keeps its files, and the language it asks metadata in.
nonisolated struct CoreSettings: Sendable {
    /// Holds the database and the list of granted folders.
    var dataDirectory: URL
    /// Offline folder listings; the system may empty it.
    var cacheDirectory: URL
    /// The app's own folder, offered as a local source where there is one.
    var documentsDirectory: URL?
    var language: String

    var databaseURL: URL { dataDirectory.appendingPathComponent("velox.db") }
    var foldersURL: URL { dataDirectory.appendingPathComponent("folders.json") }

    static func standard(interfaceLanguage: String) -> CoreSettings {
        CoreSettings(
            dataDirectory: directory(.applicationSupportDirectory),
            cacheDirectory: directory(.cachesDirectory),
            documentsDirectory: FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first,
            language: metadataLanguage(for: interfaceLanguage)
        )
    }

    private static func directory(_ base: FileManager.SearchPathDirectory) -> URL {
        let root = FileManager.default.urls(for: base, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return root.appendingPathComponent("Velox", isDirectory: true)
    }

    /// Turns an interface localization such as `zh-Hans` into the tag the
    /// metadata service expects.
    static func metadataLanguage(for interfaceLanguage: String) -> String {
        let parts = interfaceLanguage.split(whereSeparator: { $0 == "-" || $0 == "_" }).map(String.init)
        switch parts.first {
        case "zh":
            let traditional = parts.contains { ["Hant", "TW", "HK", "MO"].contains($0) }
            return traditional ? "zh-TW" : "zh-CN"
        case "en", nil:
            return "en-US"
        default:
            return interfaceLanguage
        }
    }
}

/// Which launches use the real core.
nonisolated enum CoreLaunch {
    /// Debug builds: keeps passwords in memory instead of the keychain.
    static let memorySecretsArgument = "-memorySecrets"

    /// False for sample screens, self-tests and unit test hosts, which must not
    /// touch the user's database or keychain.
    static func opensCore(arguments: [String], environment: [String: String]) -> Bool {
        if environment.keys.contains(where: { $0.hasPrefix("XCTest") }) { return false }
        let sample: Set<String> = ["-snapshot", "-snapshotSize", "-playFile", "-muteForTesting"]
        return !arguments.contains { argument in
            argument.hasPrefix("-ui") || argument.hasPrefix("-velox") || sample.contains(argument)
        }
    }
}
