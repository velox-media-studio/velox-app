import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

/// Where a source's files are served from. The same tests run against each.
nonisolated enum Backend: String, Sendable, CaseIterable, CustomTestStringConvertible {
    case local, smb, webdav, webdavTLS

    var testDescription: String { rawValue }
    var isRemote: Bool { self != .local }

    static let environment = ProcessInfo.processInfo.environment
    /// Set where the servers run: a missing one then fails instead of skipping.
    static let required = environment["VELOX_LIVE_REQUIRED"] == "1"

    /// Folder on this machine that the server shares.
    fileprivate var directoryKey: String {
        self == .smb ? "VELOX_LIVE_SMB_DIR" : "VELOX_LIVE_DAV_DIR"
    }

    fileprivate var portKey: String {
        switch self {
        case .local, .smb: "VELOX_LIVE_SMB_PORT"
        case .webdav: "VELOX_LIVE_DAV_PORT"
        case .webdavTLS: "VELOX_LIVE_DAVS_PORT"
        }
    }

    static let all = allCases.filter {
        !$0.isRemote || required || environment[$0.portKey] != nil
    }
    static let remote = all.filter(\.isRemote)
    static let servedTLS = all.filter { $0 == .webdavTLS }

    static func port(_ key: String) throws -> UInt16 {
        guard let port = environment[key].flatMap(UInt16.init) else {
            throw TimedOut(what: "\(key) is not set")
        }
        return port
    }
}

nonisolated let livePassword = Backend.environment["VELOX_SMB_TEST_PASSWORD"] ?? "velox-test-alice-pass"

/// One test's files, the way to them and the app's side of things.
@MainActor
final class Fixture {
    let backend: Backend
    let sandbox: Sandbox
    /// Unique, and the name of `content` on the server.
    let name: String
    /// The folder on this machine that the source shows.
    let content: URL
    let relay: Relay?
    let secrets = MemorySecretStore()
    private(set) var host: CoreHost
    private(set) var client: CoreSourcesClient
    private(set) var setup: CoreSourceSetupClient

    init(_ backend: Backend) throws {
        self.backend = backend
        sandbox = try Sandbox()
        name = "live-" + String(UUID().uuidString.prefix(8)).lowercased()
        if backend.isRemote {
            guard let root = Backend.environment[backend.directoryKey] else {
                throw TimedOut(what: "\(backend.directoryKey) is not set")
            }
            content = URL(fileURLWithPath: root, isDirectory: true).appendingPathComponent(name)
            relay = try Relay(to: Backend.port(backend.portKey))
        } else {
            content = sandbox.root.appendingPathComponent(name, isDirectory: true)
            relay = nil
        }
        try FileManager.default.createDirectory(at: content, withIntermediateDirectories: true)
        host = CoreHost(settings: sandbox.settings, secrets: secrets, bookmarks: PathBookmarks())
        client = CoreSourcesClient(host: host)
        setup = CoreSourceSetupClient(host: host)
        host.start()
    }

    /// Quits the app and starts it again over the same files.
    func relaunch() {
        host.shutdown()
        host = CoreHost(settings: sandbox.settings, secrets: secrets, bookmarks: PathBookmarks())
        client = CoreSourcesClient(host: host)
        setup = CoreSourceSetupClient(host: host)
        host.start()
    }

    func close() {
        host.shutdown()
        relay?.stop()
        try? FileManager.default.removeItem(at: content)
        sandbox.remove()
    }

    var services: CoreServices {
        get async throws { try await host.openServices() }
    }

    // MARK: Files

    @discardableResult
    func folder(_ path: String) throws -> URL {
        let url = content.appendingPathComponent(path, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    func movies(_ titles: [String], in path: String) throws {
        let directory = try folder(path)
        for title in titles {
            try sandbox.movie(title, in: directory)
        }
    }

    func files(_ count: Int, in path: String) throws {
        let directory = try folder(path)
        for index in 0..<count {
            _ = FileManager.default.createFile(
                atPath: directory.appendingPathComponent("Clip \(index).mkv").path, contents: nil)
        }
    }

    // MARK: Adding

    /// The address of the server itself, or of the test's folder on it.
    func address(serverRoot: Bool = false) -> String {
        let port = relay?.port ?? 0
        switch backend {
        case .local: return ""
        case .smb: return "smb://127.0.0.1:\(port)" + (serverRoot ? "" : "/media/\(name)")
        case .webdav: return "http://127.0.0.1:\(port)/" + (serverRoot ? "" : "\(name)/")
        case .webdavTLS: return "https://127.0.0.1:\(port)/" + (serverRoot ? "" : "\(name)/")
        }
    }

    /// Types an address and a login into the add source flow.
    func form(address: String, password: String = livePassword) -> SourceSetupModel {
        let model = SourceSetupModel(client: setup)
        model.chooseNetworkShare()
        model.kind = backend == .smb ? .smb : .webdav
        model.address = address
        model.username = "alice"
        model.password = password
        return model
    }

    /// Presses "connect" and, for a certificate not yet trusted, "trust".
    func connect(_ model: SourceSetupModel) async throws {
        model.connect()
        await model.connectTask?.value
        if model.certificatePrompt != nil {
            model.trustCertificate()
            await model.connectTask?.value
        }
    }

    /// Adds the test's folder as a source, the way a user would, with all of
    /// it in the library or none.
    @discardableResult
    func add(inLibrary: Bool = false) async throws -> SourceItem {
        if backend == .local {
            try await client.addLocalFolder(content)
            return try #require(try await client.sources().first)
        }
        let model = form(address: address())
        try await connect(model)
        try #require(model.page == .folders, "\(String(describing: model.problem))")
        await model.suggestTask?.value
        let source = try await save(model, includingFolders: false)
        if inLibrary {
            try await client.setInLibrary(true, folder: FolderRef(sourceId: source.id))
        }
        return source
    }

    func save(_ model: SourceSetupModel, includingFolders: Bool) async throws -> SourceItem {
        model.save(includingFolders: includingFolders)
        await model.saveTask?.value
        guard case .saved(let source, _) = model.outcome else {
            throw TimedOut(what: "not saved: \(String(describing: model.problem))")
        }
        return source
    }

    // MARK: Reading

    /// Every snapshot of one reading of a folder.
    func snapshots(_ folder: FolderRef) async throws -> [FolderSnapshot] {
        let listing = client.openFolder(folder, order: FolderOrder(), showAll: false)
        defer { listing.cancel() }
        var all: [FolderSnapshot] = []
        while let next = try await listing.next() {
            all.append(next)
        }
        return all
    }

    /// A folder page that has finished reading.
    func page(_ folder: FolderRef) async throws -> FolderModel {
        let model = FolderModel(client: client, folder: folder)
        model.appear(order: FolderOrder(), showAll: false, revision: 0)
        try await eventually("reading \(folder.path)", within: 60) { !model.isReading }
        return model
    }

    func libraryTitles() async throws -> [String] {
        try await moviePage(services.library).map(\.title)
    }
}
