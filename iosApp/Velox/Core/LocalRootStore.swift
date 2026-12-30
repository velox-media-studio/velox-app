import Foundation
@preconcurrency import VeloxCoreBindings

/// Why an address could not be moved to another folder.
nonisolated enum LocalRootReplaceError: Error {
    /// The folder belongs to another address.
    case inUse
    /// The app's own folder, or an address that is not remembered.
    case fixed
}

/// The folders local sources point at. A source's address is `app-documents`
/// or `bookmark:<number>`, never a path: paths change between app updates.
/// Safe to call from any thread.
nonisolated final class LocalRootStore: FfiLocalRoots, @unchecked Sendable {
    static let documentsAddress = "app-documents"
    private static let prefix = "bookmark:"

    private struct Folder: Codable {
        var id: UInt64
        var name: String
        var path: String
        var bookmark: Data
    }

    /// A folder that was removed: no access is kept, only which address it had,
    /// so that picking it again brings back what was known about its source.
    private struct Former: Codable {
        var id: UInt64
        var path: String
    }

    private struct Saved: Codable {
        var version = 1
        var folders: [Folder]
        var removed: [Former]?
    }

    private static let formerLimit = 100

    private let file: URL
    private let documents: URL?
    private let bookmarks: any FolderBookmarks
    private let lock = NSLock()
    private var loaded: [Folder]?
    private var former: [Former] = []
    /// Token to the folder whose access it holds, when there is one to stop.
    private var grants: [String: URL?] = [:]

    init(file: URL, documents: URL?, bookmarks: any FolderBookmarks) {
        self.file = file
        self.documents = documents
        self.bookmarks = bookmarks
    }

    var activeGrantCount: Int { lock.withLock { grants.count } }

    /// The addresses of the remembered folders.
    var addresses: Set<String> {
        lock.withLock { Set(((try? load()) ?? []).map { Self.prefix + String($0.id) }) }
    }

    /// Remembers a folder the user picked and returns the address for it.
    /// Picking a remembered folder again returns its address.
    func add(_ url: URL) throws -> String {
        let started = bookmarks.startAccess(to: url)
        defer { if started { bookmarks.stopAccess(to: url) } }
        try Self.probe(url)
        // The app's own folder has its fixed address and needs no bookmark.
        if isDocuments(url) { return Self.documentsAddress }
        let bookmark = try bookmarks.makeBookmark(for: url)
        let path = url.standardizedFileURL.path
        return try lock.withLock {
            var folders = try load()
            let index = folders.firstIndex { folder in
                folder.path == path
                    && (try? bookmarks.resolve(folder.bookmark).url.standardizedFileURL.path) == path
            }
            let id: UInt64
            if let index {
                folders[index].name = url.lastPathComponent
                folders[index].bookmark = bookmark
                id = folders[index].id
            } else {
                // Random, so that a lost list can never hand an old source's
                // address to a different folder.
                var candidate = former.last { $0.path == path }?.id ?? 0
                while candidate == 0 || folders.contains(where: { $0.id == candidate }) {
                    candidate = UInt64.random(in: 1...(1 << 52))
                }
                id = candidate
                former.removeAll { $0.path == path }
                folders.append(Folder(id: id, name: url.lastPathComponent, path: path, bookmark: bookmark))
            }
            try save(folders)
            return Self.prefix + String(id)
        }
    }

    /// Points an address at another folder. The address stays, so everything
    /// known about its source stays. When this fails nothing has changed.
    func replace(_ address: String, with url: URL) throws {
        guard let id = Self.id(of: address) else { throw LocalRootReplaceError.fixed }
        let started = bookmarks.startAccess(to: url)
        defer { if started { bookmarks.stopAccess(to: url) } }
        try Self.probe(url)
        let bookmark = try bookmarks.makeBookmark(for: url)
        let path = url.standardizedFileURL.path
        if isDocuments(url) { throw LocalRootReplaceError.inUse }
        try lock.withLock {
            var folders = try load()
            guard let index = folders.firstIndex(where: { $0.id == id }) else { throw LocalRootReplaceError.fixed }
            let taken = folders.contains { folder in
                folder.id != id && folder.path == path
                    && (try? bookmarks.resolve(folder.bookmark).url.standardizedFileURL.path) == path
            }
            if taken { throw LocalRootReplaceError.inUse }
            folders[index] = Folder(id: id, name: url.lastPathComponent, path: path, bookmark: bookmark)
            former.removeAll { $0.path == path }
            try save(folders)
        }
    }

    func remove(_ address: String) throws {
        try lock.withLock {
            var folders = try load()
            guard let id = Self.id(of: address), let gone = folders.first(where: { $0.id == id })
            else { return }
            folders.removeAll { $0.id == id }
            former.removeAll { $0.path == gone.path }
            former = Array((former + [Former(id: id, path: gone.path)]).suffix(Self.formerLimit))
            try save(folders)
        }
    }

    /// The folder's name; nil for the app's own folder and unknown addresses.
    func name(for address: String) -> String? {
        lock.withLock { folder(at: address)?.name }
    }

    func resolve(address: String) throws -> FfiLocalRoot {
        let url: URL
        var scoped = false
        if address == Self.documentsAddress {
            guard let documents else { throw FfiLocalRootError.NotFound }
            url = documents
            try Self.probe(url)
        } else {
            guard Self.id(of: address) != nil else { throw FfiLocalRootError.NotFound }
            // A list that could not be read leaves `loaded` unset.
            let (saved, readable) = lock.withLock { (folder(at: address), loaded != nil) }
            guard let saved else {
                throw readable ? FfiLocalRootError.NotFound : FfiLocalRootError.Failed
            }
            let resolved = try bookmarks.resolve(saved.bookmark)
            url = resolved.url
            scoped = bookmarks.startAccess(to: url)
            do {
                try Self.probe(url)
            } catch {
                if scoped { bookmarks.stopAccess(to: url) }
                throw error
            }
            if resolved.isStale {
                refresh(id: saved.id, url: url)
            }
        }
        let token = UUID().uuidString
        let held: URL? = scoped ? url : nil
        lock.withLock { _ = grants.updateValue(held, forKey: token) }
        return FfiLocalRoot(token: token, path: url.path)
    }

    func release(token: String) {
        let grant = lock.withLock { grants.removeValue(forKey: token) }
        if case .some(.some(let url)) = grant {
            bookmarks.stopAccess(to: url)
        }
    }

    /// Replaces a bookmark the system reports as out of date. A failure leaves
    /// the old one, which still resolved this time.
    private func refresh(id: UInt64, url: URL) {
        guard let bookmark = try? bookmarks.makeBookmark(for: url) else { return }
        lock.withLock {
            guard var folders = try? load(), let index = folders.firstIndex(where: { $0.id == id }) else { return }
            folders[index].bookmark = bookmark
            folders[index].path = url.standardizedFileURL.path
            folders[index].name = url.lastPathComponent
            try? save(folders)
        }
    }

    /// The panel may give another spelling of the same folder.
    private func isDocuments(_ url: URL) -> Bool {
        documents.map { $0.resolvingSymlinksInPath().path == url.resolvingSymlinksInPath().path } ?? false
    }

    private func folder(at address: String) -> Folder? {
        guard let id = Self.id(of: address) else { return nil }
        return (try? load())?.first { $0.id == id }
    }

    private static func id(of address: String) -> UInt64? {
        address.hasPrefix(prefix) ? UInt64(address.dropFirst(prefix.count)) : nil
    }

    /// Call with the lock held. A damaged file is set aside and the list starts
    /// empty; a file that cannot be read at all is left alone and tried again.
    private func load() throws -> [Folder] {
        if let loaded { return loaded }
        var folders: [Folder] = []
        if FileManager.default.fileExists(atPath: file.path) {
            let data = try Data(contentsOf: file)
            if let saved = try? JSONDecoder().decode(Saved.self, from: data) {
                folders = saved.folders
                former = saved.removed ?? []
            } else {
                let aside = file.appendingPathExtension("damaged")
                try? FileManager.default.removeItem(at: aside)
                try? FileManager.default.moveItem(at: file, to: aside)
            }
        }
        loaded = folders
        return folders
    }

    /// Call with the lock held.
    private func save(_ folders: [Folder]) throws {
        try FileManager.default.createDirectory(
            at: file.deletingLastPathComponent(), withIntermediateDirectories: true
        )
        let data = try JSONEncoder().encode(Saved(folders: folders, removed: former))
        #if os(iOS)
        try data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        #else
        try data.write(to: file, options: .atomic)
        #endif
        loaded = folders
    }

    /// Opens the folder to tell a missing one from a forbidden one.
    private static func probe(_ url: URL) throws {
        guard let directory = opendir(url.path) else {
            switch errno {
            case ENOENT, ENOTDIR: throw FfiLocalRootError.NotFound
            case EACCES, EPERM: throw FfiLocalRootError.PermissionDenied
            default: throw FfiLocalRootError.Failed
            }
        }
        closedir(directory)
    }
}
