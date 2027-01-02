// Everything the app keeps on this device, measured by the Rust core for the
// storage page. Needs no open core.
import Foundation
@preconcurrency import VeloxCoreBindings

nonisolated struct CoreStorageClient: StorageClient {
    let settings: CoreSettings
    /// The player's own cache: seek bar pictures and subtitles.
    let playerCacheDirectory: String

    func usage() async -> StorageUsage {
        let places = places()
        return await Task.detached { StorageUsage(storageUsage(places: places)) }.value
    }

    private func places() -> FfiStoragePlaces {
        let fileManager = FileManager.default
        let bundle = Bundle.main
        var data = [settings.dataDirectory.path]
        #if os(macOS)
        // Not sandboxed: the home folder is the user's, so only the folders
        // that carry the app's name are its own.
        let library = fileManager.urls(for: .libraryDirectory, in: .userDomainMask).first
        if let library, let id = bundle.bundleIdentifier {
            data += [
                library.appendingPathComponent("Caches/\(id)").path,
                library.appendingPathComponent("HTTPStorages/\(id)").path,
                library.appendingPathComponent("Preferences/\(id).plist").path,
            ]
        }
        #else
        // The whole container but the user's own files, which are listed apart.
        data += [
            URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library").path,
            fileManager.temporaryDirectory.path,
        ]
        #endif
        return FfiStoragePlaces(
            databasePath: settings.databaseURL.path,
            coreCacheDir: settings.cacheDirectory.path,
            playerCacheDir: playerCacheDirectory,
            appPaths: [bundle.bundlePath],
            documentsDir: settings.documentsDirectory?.path,
            dataDirs: data
        )
    }
}

extension StorageUsage {
    nonisolated init(_ usage: FfiStorageUsage) {
        self.init(
            items: usage.items.map { StorageItem(kind: StorageKind($0.kind), bytes: $0.bytes, files: $0.files) },
            totalBytes: usage.totalBytes,
            database: DatabaseUsage(
                fileBytes: usage.database.fileBytes,
                walBytes: usage.database.walBytes,
                otherBytes: usage.database.otherBytes,
                freeBytes: usage.database.freeBytes,
                tables: usage.database.tables.map { DatabaseTableUsage(name: $0.name, bytes: $0.bytes) },
                unreadable: usage.database.unreadable
            )
        )
    }
}

extension StorageKind {
    nonisolated init(_ kind: FfiStorageKind) {
        switch kind {
        case .app: self = .app
        case .database: self = .database
        case .images: self = .images
        case .folderListings: self = .folderListings
        case .previews: self = .previews
        case .subtitles: self = .subtitles
        case .documents: self = .documents
        case .other: self = .other
        }
    }
}
