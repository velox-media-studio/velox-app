#if canImport(Darwin)
import Foundation
@preconcurrency import VeloxCoreBindings

/// System bookmarks that keep the access the user granted.
nonisolated struct SecurityScopedBookmarks: FolderBookmarks {
    #if os(macOS)
    private static let creation: URL.BookmarkCreationOptions = .withSecurityScope
    private static let resolution: URL.BookmarkResolutionOptions = [.withSecurityScope, .withoutUI, .withoutMounting]
    #else
    private static let creation: URL.BookmarkCreationOptions = []
    private static let resolution: URL.BookmarkResolutionOptions = [.withoutUI]
    #endif

    func makeBookmark(for url: URL) throws -> Data {
        try url.bookmarkData(options: Self.creation, includingResourceValuesForKeys: nil, relativeTo: nil)
    }

    func resolve(_ bookmark: Data) throws -> (url: URL, isStale: Bool) {
        var isStale = false
        do {
            let url = try URL(
                resolvingBookmarkData: bookmark,
                options: Self.resolution,
                relativeTo: nil,
                bookmarkDataIsStale: &isStale
            )
            return (url, isStale)
        } catch let error as CocoaError {
            switch error.code {
            case .fileNoSuchFile, .fileReadNoSuchFile: throw FfiLocalRootError.NotFound
            case .fileReadNoPermission: throw FfiLocalRootError.PermissionDenied
            default: throw FfiLocalRootError.Failed
            }
        }
    }

    func startAccess(to url: URL) -> Bool {
        url.startAccessingSecurityScopedResource()
    }

    func stopAccess(to url: URL) {
        url.stopAccessingSecurityScopedResource()
    }
}
#endif
