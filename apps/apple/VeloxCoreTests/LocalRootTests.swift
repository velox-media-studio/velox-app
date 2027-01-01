import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

/// Path bookmarks that count access and can report themselves out of date.
nonisolated final class CountingBookmarks: FolderBookmarks, @unchecked Sendable {
    private let lock = NSLock()
    private var counts = (made: 0, started: 0, stopped: 0)
    var stale: Bool {
        get { lock.withLock { isStale } }
        set { lock.withLock { isStale = newValue } }
    }
    private var isStale = false

    var made: Int { lock.withLock { counts.made } }
    var started: Int { lock.withLock { counts.started } }
    var stopped: Int { lock.withLock { counts.stopped } }

    func makeBookmark(for url: URL) throws -> Data {
        lock.withLock { counts.made += 1 }
        return try PathBookmarks().makeBookmark(for: url)
    }

    func resolve(_ bookmark: Data) throws -> (url: URL, isStale: Bool) {
        (try PathBookmarks().resolve(bookmark).url, stale)
    }

    func startAccess(to url: URL) -> Bool {
        lock.withLock { counts.started += 1 }
        return true
    }

    func stopAccess(to url: URL) {
        lock.withLock { counts.stopped += 1 }
    }
}

extension CoreSuite {
    @Suite struct LocalRoots {
        private func makeStore(_ sandbox: Sandbox, _ bookmarks: any FolderBookmarks = PathBookmarks()) -> LocalRootStore {
            LocalRootStore(
                file: sandbox.settings.foldersURL,
                documents: sandbox.settings.documentsDirectory,
                bookmarks: bookmarks
            )
        }

        @Test(.timeLimit(.minutes(2))) func concurrentGrantsAreReturnedInPairs() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let bookmarks = CountingBookmarks()
            let store = makeStore(sandbox, bookmarks)
            let address = try store.add(sandbox.folder("films"))
            let group = DispatchGroup()
            let failures = CountingBookmarks()
            for _ in 0..<100 {
                group.enter()
                Thread.detachNewThread {
                    for _ in 0..<20 {
                        do {
                            let root = try store.resolve(address: address)
                            store.release(token: root.token)
                            // A second return of the same grant does nothing.
                            store.release(token: root.token)
                        } catch {
                            _ = failures.startAccess(to: sandbox.root)
                        }
                    }
                    group.leave()
                }
            }
            #expect(group.wait(timeout: .now() + 60) == .success)
            #expect(failures.started == 0)
            #expect(store.activeGrantCount == 0)
            // One for adding, one for each resolve.
            #expect(bookmarks.started == 2001)
            #expect(bookmarks.stopped == 2001)
        }

        @Test func remembersFoldersAcrossLaunches() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let store = makeStore(sandbox)
            let address = try store.add(films)
            #expect(address.hasPrefix("bookmark:"))
            #expect(try store.add(films) == address)
            let other = try store.add(sandbox.folder("shows"))
            #expect(other != address)

            let reopened = makeStore(sandbox)
            #expect(reopened.name(for: address) == "films")
            let root = try reopened.resolve(address: address)
            #expect(root.path == films.path)
            reopened.release(token: root.token)
            try reopened.remove(address)
            #expect(reopened.name(for: address) == nil)
            expect(.NotFound) { _ = try reopened.resolve(address: address) }
            #expect(makeStore(sandbox).name(for: other) == "shows")
        }

        @Test func ownFolderHasAFixedAddress() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let documents = try sandbox.folder("documents")
            let root = try makeStore(sandbox).resolve(address: "app-documents")
            #expect(root.path == documents.path)
            expect(.NotFound) { _ = try makeStore(sandbox).resolve(address: "elsewhere") }
        }

        @Test func renamedOrDeletedFolderIsNotFound() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let bookmarks = CountingBookmarks()
            let store = makeStore(sandbox, bookmarks)
            let films = try sandbox.folder("films")
            let address = try store.add(films)
            let moved = sandbox.root.appendingPathComponent("moved")
            try FileManager.default.moveItem(at: films, to: moved)
            expect(.NotFound) { _ = try store.resolve(address: address) }
            try FileManager.default.removeItem(at: moved)
            expect(.NotFound) { _ = try store.resolve(address: address) }
            #expect(bookmarks.started == bookmarks.stopped)
            #expect(store.activeGrantCount == 0)
        }

        @Test(.enabled(if: getuid() != 0, "root may read anything"))
        func forbiddenFolderIsPermissionDenied() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let store = makeStore(sandbox)
            let address = try store.add(films)
            try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: films.path)
            defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: films.path) }
            expect(.PermissionDenied) { _ = try store.resolve(address: address) }
            expect(.PermissionDenied) { _ = try store.add(films) }
        }

        @Test func halfWrittenListStartsEmptyAndKeepsWorking() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let address = try makeStore(sandbox).add(films)
            let file = sandbox.settings.foldersURL
            let whole = try Data(contentsOf: file)
            try whole.prefix(whole.count / 2).write(to: file)

            let store = makeStore(sandbox)
            #expect(store.name(for: address) == nil)
            expect(.NotFound) { _ = try store.resolve(address: address) }
            let again = try store.add(films)
            #expect(again != address)
            #expect(makeStore(sandbox).name(for: again) == "films")
            #expect(FileManager.default.fileExists(atPath: file.path + ".damaged"))
        }

        @Test func outOfDateBookmarkIsRenewed() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let bookmarks = CountingBookmarks()
            let store = makeStore(sandbox, bookmarks)
            let address = try store.add(sandbox.folder("films"))
            bookmarks.stale = true
            let root = try store.resolve(address: address)
            store.release(token: root.token)
            #expect(bookmarks.made == 2)
        }

        private func expect(_ expected: FfiLocalRootError, _ work: () throws -> Void) {
            do {
                try work()
                Issue.record("expected \(expected)")
            } catch {
                #expect("\(error)" == "\(expected)")
            }
        }

        @Test func pickingTheAppsOwnFolderGivesItsFixedAddress() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let documents = try sandbox.folder("documents")
            let store = makeStore(sandbox)
            #expect(try store.add(documents) == LocalRootStore.documentsAddress)
            #expect(store.addresses.isEmpty)
            // Another folder gets an address of its own.
            #expect(try store.add(sandbox.folder("documents/inner")) != LocalRootStore.documentsAddress)
        }
    }
}

extension CoreSuite {
    @Suite struct LocalRootReplacing {
        private func makeStore(_ sandbox: Sandbox) -> LocalRootStore {
            LocalRootStore(
                file: sandbox.settings.foldersURL, documents: sandbox.settings.documentsDirectory,
                bookmarks: PathBookmarks())
        }

        private func path(_ store: LocalRootStore, _ address: String) throws -> String {
            let root = try store.resolve(address: address)
            store.release(token: root.token)
            return URL(fileURLWithPath: root.path).standardizedFileURL.path
        }

        @Test func addressStaysAndPointsAtTheNewFolder() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let store = makeStore(sandbox)
            let address = try store.add(sandbox.folder("old"))
            let new = try sandbox.folder("new")
            try store.replace(address, with: new)
            #expect(try path(store, address) == new.standardizedFileURL.path)
            #expect(store.name(for: address) == "new")
            #expect(store.addresses == [address])
            // Also what a later launch reads.
            #expect(makeStore(sandbox).name(for: address) == "new")
        }

        @Test func failedReplacementKeepsTheOldFolder() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let store = makeStore(sandbox)
            let old = try sandbox.folder("old")
            let address = try store.add(old)
            #expect(throws: FfiLocalRootError.self) {
                try store.replace(address, with: sandbox.root.appendingPathComponent("missing"))
            }
            #expect(try path(store, address) == old.standardizedFileURL.path)

            // The list cannot be written: a folder stands where the file was.
            let new = try sandbox.folder("new")
            let list = sandbox.settings.foldersURL
            try FileManager.default.removeItem(at: list)
            try FileManager.default.createDirectory(
                at: list.appendingPathComponent("in-the-way"), withIntermediateDirectories: true)
            #expect(throws: (any Error).self) { try store.replace(address, with: new) }
            #expect(try path(store, address) == old.standardizedFileURL.path)
        }

        @Test func aFolderOfAnotherSourceIsRefused() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let store = makeStore(sandbox)
            let first = try sandbox.folder("first")
            let second = try sandbox.folder("second")
            let address = try store.add(first)
            let other = try store.add(second)
            #expect(throws: LocalRootReplaceError.inUse) { try store.replace(address, with: second) }
            #expect(throws: LocalRootReplaceError.inUse) {
                try store.replace(address, with: sandbox.folder("documents"))
            }
            #expect(try path(store, address) == first.standardizedFileURL.path)
            #expect(try path(store, other) == second.standardizedFileURL.path)
        }

        @Test func theAppFolderCannotBeMoved() throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let store = makeStore(sandbox)
            #expect(throws: LocalRootReplaceError.fixed) {
                try store.replace(LocalRootStore.documentsAddress, with: sandbox.folder("new"))
            }
        }
    }
}
