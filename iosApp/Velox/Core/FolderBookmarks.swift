import Foundation
@preconcurrency import VeloxCoreBindings

/// How a folder the user picked is remembered between launches.
nonisolated protocol FolderBookmarks: Sendable {
    func makeBookmark(for url: URL) throws -> Data
    /// Throws `FfiLocalRootError`. `isStale` asks for a new bookmark.
    func resolve(_ bookmark: Data) throws -> (url: URL, isStale: Bool)
    /// True when access was started and has to be stopped again.
    func startAccess(to url: URL) -> Bool
    func stopAccess(to url: URL)
}

/// Remembers a folder by its path, where there are no system bookmarks.
nonisolated struct PathBookmarks: FolderBookmarks {
    func makeBookmark(for url: URL) throws -> Data {
        Data(url.path.utf8)
    }

    func resolve(_ bookmark: Data) throws -> (url: URL, isStale: Bool) {
        (URL(fileURLWithPath: String(decoding: bookmark, as: UTF8.self), isDirectory: true), false)
    }

    func startAccess(to url: URL) -> Bool { false }

    func stopAccess(to url: URL) {}
}
