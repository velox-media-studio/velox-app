import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

#if canImport(Glibc)
import Glibc
#else
import Darwin
#endif

/// Everything here runs one test at a time: threads and file handles are
/// counted for the whole process.
@Suite(.serialized)
enum CoreSuite {}

nonisolated struct Sandbox {
    let root: URL

    init() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-core-" + UUID().uuidString, isDirectory: true)
            .resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    }

    var settings: CoreSettings {
        CoreSettings(
            dataDirectory: root.appendingPathComponent("data", isDirectory: true),
            cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
            documentsDirectory: root.appendingPathComponent("documents", isDirectory: true),
            language: "en-US"
        )
    }

    func remove() {
        try? FileManager.default.removeItem(at: root)
    }

    @discardableResult
    func folder(_ path: String) throws -> URL {
        let url = root.appendingPathComponent(path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// A sparse file large enough to count as a video, described by an NFO:
    /// without a metadata key only those reach the library.
    func movie(_ title: String, in folder: URL) throws {
        let video = folder.appendingPathComponent(title + ".mkv")
        _ = FileManager.default.createFile(atPath: video.path, contents: nil)
        let handle = try FileHandle(forWritingTo: video)
        try handle.truncate(atOffset: 4 * 1024 * 1024)
        try handle.close()
        try Data("<movie><title>\(title)</title></movie>".utf8)
            .write(to: folder.appendingPathComponent(title + ".nfo"))
    }
}

@MainActor
func makeHost(_ sandbox: Sandbox, settings: CoreSettings? = nil) -> CoreHost {
    CoreHost(settings: settings ?? sandbox.settings, secrets: MemorySecretStore(), bookmarks: PathBookmarks())
}

@MainActor
func openHost(_ sandbox: Sandbox) async throws -> (CoreHost, CoreServices) {
    let host = makeHost(sandbox)
    host.start()
    let services = try #require(await host.services())
    return (host, services)
}

struct TimedOut: Error {
    let what: String
}

/// Waits for work that must finish, so that a hang fails instead of stalling.
@MainActor
func eventually(_ what: String, within seconds: Double = 30, _ condition: () -> Bool) async throws {
    let deadline = Date().addingTimeInterval(seconds)
    while !condition() {
        guard Date() < deadline else { throw TimedOut(what: what) }
        try await Task.sleep(for: .milliseconds(10))
    }
}

/// The same for a condition that has to ask the core.
@MainActor
func eventually(_ what: String, within seconds: Double = 30, _ condition: () async throws -> Bool) async throws {
    let deadline = Date().addingTimeInterval(seconds)
    while !(try await condition()) {
        guard Date() < deadline else { throw TimedOut(what: what) }
        try await Task.sleep(for: .milliseconds(100))
    }
}

/// Reads a stream as it arrives.
@MainActor
final class Recorder<Value> {
    private(set) var values: [Value] = []
    private(set) var ended = false

    init(_ stream: AsyncStream<Value>) {
        Task {
            for await value in stream {
                values.append(value)
            }
            ended = true
        }
    }
}

nonisolated func localDraft(_ address: String) -> FfiSourceDraft {
    FfiSourceDraft(
        kind: .local, address: address, username: nil, password: nil,
        domain: nil, trustedCertificate: nil
    )
}

/// Grants a folder and saves it as a source of movies. Scans start by
/// themselves when `scanning`.
@MainActor
func addSource(_ folder: URL, to host: CoreHost, _ services: CoreServices, scanning: Bool) async throws -> FfiSourceInfo {
    let address = try host.folders.add(folder)
    let draft = try await services.sources.startConnect(draft: localDraft(address)).result()
    return try await draft.save(
        name: folder.lastPathComponent,
        checkOnOpen: false,
        selections: scanning ? [FfiFolderSelection(path: "", kind: .movie)] : []
    )
}

nonisolated func moviePage(_ library: FfiLibrary) async throws -> [FfiLibraryItem] {
    try await library.getLibraryPage(query: FfiLibraryQuery(
        filter: FfiLibraryFilter(
            mediaType: nil, sourceId: nil, watched: nil, genre: nil, yearMin: nil,
            yearMax: nil, resolution: nil, hdrFormat: nil, keyword: nil
        ),
        sort: .title, direction: .asc, limit: 100, offset: 0
    )).items
}

/// A server that takes connections and never answers.
nonisolated final class SilentServer {
    let port: UInt16
    private let descriptor: Int32

    init() throws {
        #if canImport(Glibc)
        let listener = socket(AF_INET, Int32(SOCK_STREAM.rawValue), 0)
        #else
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        #endif
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, length) == 0 && listen(listener, 8) == 0
                    && getsockname(listener, $0, &length) == 0
            }
        }
        descriptor = listener
        guard bound else { throw TimedOut(what: "could not listen") }
        port = UInt16(bigEndian: address.sin_port)
    }

    deinit {
        close(descriptor)
    }
}
