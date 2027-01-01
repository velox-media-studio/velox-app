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
    /// Key of the metadata service; without one nothing is looked up online.
    /// Secret: never log it or put it in an error.
    var metadataKey: String? = nil

    var databaseURL: URL { dataDirectory.appendingPathComponent("velox.db") }
    var foldersURL: URL { dataDirectory.appendingPathComponent("folders.json") }

    static func standard(interfaceLanguage: String) -> CoreSettings {
        #if DEBUG
        // A walkthrough must not put its sources into the user's own library.
        if let root = ProcessInfo.processInfo.environment["VELOX_DATA_DIR"] {
            let base = URL(fileURLWithPath: root, isDirectory: true)
            return CoreSettings(
                dataDirectory: base.appendingPathComponent("data", isDirectory: true),
                cacheDirectory: base.appendingPathComponent("cache", isDirectory: true),
                documentsDirectory: nil,
                language: metadataLanguage(for: interfaceLanguage)
            )
        }
        #endif
        // Only iPhone and iPad give the app a folder of its own. On a Mac
        // `.documentDirectory` is the user's Documents.
        #if os(macOS)
        let documents: URL? = nil
        #else
        let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
        #endif
        return CoreSettings(
            dataDirectory: directory(.applicationSupportDirectory),
            cacheDirectory: directory(.cachesDirectory),
            documentsDirectory: documents,
            language: metadataLanguage(for: interfaceLanguage),
            metadataKey: cleanedKey(Bundle.main.object(forInfoDictionaryKey: "VeloxTMDBKey") as? String)
        )
    }

    private static func directory(_ base: FileManager.SearchPathDirectory) -> URL {
        let root = FileManager.default.urls(for: base, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return root.appendingPathComponent("Velox", isDirectory: true)
    }

    /// A key as configured, or nil when there is none. An undefined build
    /// setting arrives as an empty string.
    static func cleanedKey(_ raw: String?) -> String? {
        let key = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return key.isEmpty ? nil : key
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
        let sample: Set<String> = ["-snapshot", "-snapshotSize", "-playFile"]
        // These hold the player's controls on screen or pick a preferences store,
        // for tests on real sources.
        let onRealSources: Set<String> = ["-veloxKeepControls", "-uiPrefs", "-uiKeepPrefs"]
        return !arguments.contains { argument in
            !onRealSources.contains(argument)
                && (argument.hasPrefix("-ui") || argument.hasPrefix("-velox") || sample.contains(argument))
        }
    }
}
