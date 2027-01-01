import Foundation
import Testing
@testable import Velox

// MARK: - Fakes

/// An answer the test hands out when it wants to.
private nonisolated final class Gate<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var answer: Result<Value, any Error>?
    private var waiting: [CheckedContinuation<Value, any Error>] = []

    func open(_ answer: Result<Value, any Error>) {
        lock.lock()
        self.answer = answer
        let waiting = waiting
        self.waiting = []
        lock.unlock()
        waiting.forEach { $0.resume(with: answer) }
    }

    func value() async throws -> Value {
        try await withCheckedThrowingContinuation { continuation in
            lock.lock()
            if let answer {
                lock.unlock()
                continuation.resume(with: answer)
            } else {
                waiting.append(continuation)
                lock.unlock()
            }
        }
    }
}

private nonisolated final class FakeAttempt: ConnectAttempt, @unchecked Sendable {
    let gate = Gate<any DraftConnection>()
    private(set) var cancels = 0

    func result() async throws -> any DraftConnection { try await gate.value() }
    /// Does not answer, so a test can deliver a late result.
    func cancel() { cancels += 1 }
}

private nonisolated final class FakeOperation<Value: Sendable>: SetupOperation, @unchecked Sendable {
    let gate = Gate<Value>()
    private(set) var cancels = 0

    func result() async throws -> Value { try await gate.value() }
    func cancel() { cancels += 1 }
}

private nonisolated final class FakeListing: FolderListing, @unchecked Sendable {
    private var snapshot: FolderSnapshot?
    private let error: SourceError?

    init(_ snapshot: FolderSnapshot?, error: SourceError? = nil) {
        self.snapshot = snapshot
        self.error = error
    }

    func next() async throws -> FolderSnapshot? {
        if let error { throw error }
        defer { snapshot = nil }
        return snapshot
    }

    func cancel() {}
}

private nonisolated final class FakeSummaries: FolderSummaries, @unchecked Sendable {
    private var list: [FolderSummary]

    init(_ list: [FolderSummary]) { self.list = list }

    func next() async throws -> FolderSummary? { list.isEmpty ? nil : list.removeFirst() }
    func cancel() { list = [] }
}

private nonisolated struct Saved: Equatable {
    var name: String
    var checkOnOpen: Bool
    var selections: [FolderSelection]
}

private nonisolated final class FakeConnection: DraftConnection, @unchecked Sendable {
    var info = DraftInfo(canonicalAddress: "smb://192.168.1.20", suggestedName: "Home")
    let suggestions = FakeOperation<FolderSuggestions>()
    let saveGate = Gate<SourceItem>()
    private(set) var saves: [Saved] = []
    var tree: [String: [String]] = ["": ["video", "photos"], "video": ["movies", "shows"]]

    init(_ items: [SuggestedFolder] = [], complete: Bool = true) {
        suggestions.gate.open(.success(FolderSuggestions(items: items, complete: complete)))
    }

    func openFolder(_ path: String, order: FolderOrder, showAll: Bool) -> any FolderListing {
        if path == "locked" { return FakeListing(nil, error: .permissionDenied(account: nil)) }
        var entries = (tree[path] ?? []).map {
            FolderEntry(name: $0, path: path.isEmpty ? $0 : path + "/" + $0, isFolder: true)
        }
        entries.append(FolderEntry(name: "clip.mp4", path: "clip.mp4", isFolder: false, category: .video))
        return FakeListing(FolderSnapshot(path: path, entries: entries, complete: true))
    }

    func summarize(_ paths: [String]) -> any FolderSummaries {
        FakeSummaries(paths.map { FolderSummary(path: $0, videoCount: 7) })
    }

    func suggestFolders() -> any SetupOperation<FolderSuggestions> { suggestions }

    func save(name: String, checkOnOpen: Bool, selections: [FolderSelection]) async throws -> SourceItem {
        saves.append(Saved(name: name, checkOnOpen: checkOnOpen, selections: selections))
        return try await saveGate.value()
    }

    static let item = SourceItem(id: 20, kind: .smb, name: "Home", displayAddress: "192.168.1.20", state: .online)
}

private nonisolated final class FakeClient: SourceSetupClient, @unchecked Sendable {
    private(set) var drafts: [SourceDraft] = []
    private(set) var attempts: [FakeAttempt] = []
    var servers: [NearbyServer] = []
    var denied = false
    private(set) var searches = 0

    func startConnect(_ draft: SourceDraft) -> any ConnectAttempt {
        drafts.append(draft)
        attempts.append(FakeAttempt())
        return attempts[attempts.count - 1]
    }

    func localNetworkDenied() async -> Bool { denied }

    func nearbyServers() -> AsyncStream<NearbyUpdate> {
        let update = NearbyUpdate(servers: servers, denied: denied)
        searches += 1
        return AsyncStream { continuation in
            if update != NearbyUpdate() { continuation.yield(update) }
        }
    }

    func rename(source: UInt64, name: String) async throws {}
    func updateConnection(source: UInt64, update: ConnectionUpdate) -> any SetupOperation<Void> {
        FakeOperation<Void>()
    }
    func trustCertificate(source: UInt64, sha256: String) async throws {}
    func setCheckOnOpen(source: UInt64, checkOnOpen: Bool) async throws {}
    func remove(source: UInt64) async throws {}
    func libraryFolders(source: UInt64) async throws -> [LibraryFolderRule] { [] }
    func setLibraryFolders(source: UInt64, rules: [LibraryFolderRule]) async throws {}
    func suggestFolders(source: UInt64) -> any SetupOperation<FolderSuggestions> {
        FakeOperation<FolderSuggestions>()
    }
}

// MARK: - Helpers

@MainActor
private func form(_ client: FakeClient, address: String = "192.168.1.20") -> SourceSetupModel {
    let model = SourceSetupModel(client: client)
    model.chooseNetworkShare()
    model.address = address
    return model
}

/// A model that has connected and received its suggestions.
@MainActor
private func connected(_ connection: FakeConnection) async -> (SourceSetupModel, FakeClient) {
    let client = FakeClient()
    let model = form(client)
    model.connect()
    client.attempts[0].gate.open(.success(connection))
    await model.connectTask?.value
    await model.suggestTask?.value
    for task in model.summaryTasks { await task.value }
    return (model, client)
}

private nonisolated let certificate = Certificate(
    sha256: "ab12cd34ef56", subject: "nas", notBefore: "2026-01-01", notAfter: "2027-01-01")

private nonisolated let library = [
    SuggestedFolder(path: "video/movies", name: "movies", kind: .movie, selected: true, subfolderCount: 96),
    SuggestedFolder(path: "video/shows", name: "shows", kind: .show, selected: true, subfolderCount: 31),
    SuggestedFolder(path: "photos", name: "photos", photoCount: 24),
    SuggestedFolder(path: "backup", name: "backup", selected: true, locked: true),
    SuggestedFolder(path: "home", name: "home", countsKnown: false),
]

private nonisolated struct ErrorCase: Sendable, CustomTestStringConvertible {
    var error: SourceError
    var field: SetupField
    var text: String
    var kind: SourceKind = .smb
    var testDescription: String { "\(error)" }
}

private nonisolated let errorCases: [ErrorCase] = {
    let unreachable = "连不上 192.168.1.20。检查地址，和\(DeviceName.name(Locale(identifier: "zh-Hans"))) 是不是在同一个网络。"
    var cases = [
        ErrorCase(error: .offline, field: .address, text: unreachable),
        ErrorCase(error: .temporarilyUnavailable, field: .address, text: unreachable),
        ErrorCase(error: .wrongPassword, field: .password, text: "用户名或密码不对。"),
        ErrorCase(error: .notAServer, field: .address, text: "这个地址上没有 SMB 服务。"),
        ErrorCase(error: .notAServer, field: .address, text: "这个地址上没有 WebDAV 服务。", kind: .webdav),
        ErrorCase(
            error: .invalidAddress(problem: .invalidSyntax), field: .address, text: "地址写得不对，例如 192.168.1.20。"),
        ErrorCase(
            error: .invalidAddress(problem: .invalidScheme), field: .address,
            text: "地址写得不对，例如 https://nas.example/dav。", kind: .webdav),
        ErrorCase(error: .permissionDenied(account: "guest"), field: .general, text: "这个账号没有权限打开这个地址。"),
        ErrorCase(error: .notFound, field: .address, text: "服务器上没有这个文件夹。"),
        ErrorCase(
            error: .shareListingDenied, field: .address,
            text: "这台服务器不让列出共享文件夹。在地址后面写上共享名，例如 192.168.1.20/影音。"),
        ErrorCase(error: .alreadyExists(sourceId: 10), field: .address, text: "这个来源已经加过了。"),
        ErrorCase(error: .unsupported, field: .general, text: "没连上，稍后再试。"),
        ErrorCase(error: .other, field: .general, text: "没连上，稍后再试。"),
    ]
    #if os(iOS)
    for index in cases.indices where cases[index].text == unreachable {
        cases[index].text += "第一次连接时要允许 Velox 使用本地网络。"
    }
    #endif
    return cases
}()

// MARK: - Tests

@MainActor
struct SourceSetupTests {
    @Test(arguments: [("en", "Everything on this source"), ("zh-Hans", "全部文件夹")])
    func theRootFolderIsNamed(language: String, name: String) {
        let strings = SourceSetupStrings(locale: Locale(identifier: language))
        #expect(SetupFolder(path: "", name: "").title(strings) == name)
        #expect(SetupFolder(path: "video/movies", name: "movies").title(strings) == "video / movies")
    }

    @Test(arguments: errorCases)
    fileprivate func errorTextAndPlace(_ expected: ErrorCase) async {
        let client = FakeClient()
        let model = form(client)
        model.kind = expected.kind
        model.password = "secret"
        model.connect()
        client.attempts[0].gate.open(.failure(expected.error))
        await model.connectTask?.value

        #expect(model.problem?.field == expected.field)
        #if canImport(Darwin)
        let strings = SourceSetupStrings(locale: Locale(identifier: "zh-Hans"))
        #expect(model.problem.map { strings.message($0) } == expected.text)
        #endif
        #expect(model.page == .form)
        #expect(!model.isConnecting)
        #expect(model.address == "192.168.1.20")
        #expect(model.password == "secret")
    }

    @Test func lateResultAfterCancelIsDropped() async {
        let client = FakeClient()
        let model = form(client)
        model.connect()
        model.cancelConnect()
        #expect(client.attempts[0].cancels == 1)
        #expect(!model.isConnecting)
        client.attempts[0].gate.open(.success(FakeConnection()))
        await model.connectTask?.value
        #expect(model.page == .form)
        #expect(model.info == nil)

        model.connect()
        model.back()
        #expect(client.attempts[1].cancels == 1)
        client.attempts[1].gate.open(.failure(SourceError.wrongPassword))
        await model.connectTask?.value
        #expect(model.page == .choose)
        #expect(model.problem == nil)
    }

    @Test func closingAsksAndThenCancels() async {
        let client = FakeClient()
        let model = form(client)
        model.connect()
        model.requestClose()
        #expect(model.confirmingClose)
        #expect(model.outcome == nil)
        #expect(client.attempts[0].cancels == 0)
        model.confirmClose()
        #expect(client.attempts[0].cancels == 1)
        #expect(model.outcome == .dismissed)
    }

    @Test func closingAnUntouchedFormDoesNotAsk() {
        let client = FakeClient()
        let model = SourceSetupModel(client: client)
        model.choose(NearbyServer(id: "a", name: "NAS", address: "192.168.1.20", kind: .smb))
        #expect(model.focusesUsername)
        model.requestClose()
        #expect(!model.confirmingClose)
        #expect(model.outcome == .dismissed)
    }

    @Test func connectingTwiceStartsOnce() {
        let client = FakeClient()
        let model = form(client)
        model.connect()
        model.connect()
        #expect(client.drafts.count == 1)
    }

    @Test func savingTwiceSavesOnce() async {
        let connection = FakeConnection(library)
        let (model, _) = await connected(connection)
        model.save(includingFolders: true)
        model.save(includingFolders: true)
        model.save(includingFolders: false)
        #expect(model.isSaving)
        model.requestClose()
        #expect(model.outcome == nil)
        connection.saveGate.open(.success(FakeConnection.item))
        await model.saveTask?.value
        model.save(includingFolders: true)
        #expect(connection.saves.count == 1)
        #expect(model.outcome == .saved(FakeConnection.item, scanning: true))
        #expect(
            connection.saves.first
                == Saved(
                    name: "Home", checkOnOpen: true,
                    selections: [
                        FolderSelection(path: "video/movies", kind: .movie),
                        FolderSelection(path: "video/shows", kind: .show),
                    ]))
    }

    @Test(arguments: [
        // Picked from the list and left alone: the name it announces.
        (true, nil, "老家 WebDAV"),
        // The address was changed afterwards: no longer that server.
        (true, "http://other.local:8080", "Home"),
        // Typed by hand.
        (false, "http://old-home.local:18492", "Home"),
    ] as [(Bool, String?, String)])
    func aSourceFromTheListKeepsTheServersName(picks: Bool, typed: String?, name: String) async {
        let client = FakeClient()
        let model = SourceSetupModel(client: client)
        if picks {
            model.choose(NearbyServer(id: "a", name: "老家 WebDAV", address: "http://old-home.local:18492", kind: .webdav))
        } else {
            model.chooseNetworkShare()
        }
        if let typed { model.address = typed }
        model.connect()
        let connection = FakeConnection()
        client.attempts[0].gate.open(.success(connection))
        await model.connectTask?.value
        #expect(model.sourceName == name)
    }

    @Test func savingWithoutFoldersUsesTheHostAsName() async {
        let connection = FakeConnection()
        connection.info = DraftInfo(canonicalAddress: "https://me@nas.example:8443/dav")
        let (model, _) = await connected(connection)
        model.save(includingFolders: true)
        #expect(connection.saves.isEmpty)
        model.save(includingFolders: false)
        connection.saveGate.open(.success(FakeConnection.item))
        await model.saveTask?.value
        #expect(connection.saves == [Saved(name: "nas.example", checkOnOpen: true, selections: [])])
        #expect(model.outcome == .saved(FakeConnection.item, scanning: false))
    }

    @Test(arguments: [
        (SourceError.keychainLocked, "存不了密码：系统钥匙串现在打不开。解锁设备后再试。"),
        (SourceError.keychainUnavailable, "存不了密码：系统钥匙串现在打不开。解锁设备后再试。"),
        (SourceError.storage, "没存下来。看看设备还有没有空间。"),
    ])
    func saveFailureKeepsTheSelection(error: SourceError, text: String) async {
        let connection = FakeConnection(library)
        let (model, _) = await connected(connection)
        model.save(includingFolders: true)
        connection.saveGate.open(.failure(error))
        await model.saveTask?.value
        #if canImport(Darwin)
        let strings = SourceSetupStrings(locale: Locale(identifier: "zh-Hans"))
        #expect(model.problem.map { strings.message($0) } == text)
        #endif
        #expect(!model.isSaving)
        #expect(model.page == .folders)
        #expect(model.pickedCount == 2)
    }

    @Test func trustedCertificateReconnectsWithTheFingerprint() async {
        let client = FakeClient()
        let model = form(client, address: "https://nas.example/dav")
        model.kind = .webdav
        model.connect()
        client.attempts[0].gate.open(.failure(SourceError.certificateUntrusted(certificate: certificate)))
        await model.connectTask?.value
        #expect(model.certificatePrompt?.address == "https://nas.example/dav")
        #expect(model.problem == nil)

        model.trustCertificate()
        #expect(model.certificatePrompt == nil)
        #expect(client.drafts.count == 2)
        #expect(client.drafts[0].trustedCertificate == nil)
        #expect(client.drafts[1].trustedCertificate == "ab12cd34ef56")

        // Another address is another server.
        model.cancelConnect()
        model.address = "https://other.example/dav"
        model.connect()
        #expect(client.drafts[2].trustedCertificate == nil)
    }

    @Test func alreadyAddedOffersTheSavedSource() async {
        let connection = FakeConnection()
        connection.info.existingSourceId = 10
        let (model, _) = await connected(connection)
        #expect(model.page == .form)
        #expect(model.problem == .alreadyAdded(sourceId: 10))
        model.showExisting()
        #expect(model.outcome == .showExisting(10))
    }

    @Test func suggestionsPreselectAndFillInCounts() async {
        let connection = FakeConnection(library, complete: false)
        let (model, _) = await connected(connection)
        #expect(model.suggestions == .loaded(complete: false))
        #expect(model.pickedCount == 2)
        #expect(!model.isPicked("backup"))
        model.toggle("backup")
        #expect(!model.isPicked("backup"))
        #expect(model.folders.first { $0.path == "home" }?.counts?.videos == 7)
        #expect(model.folderKind("video/movies") == .movie)
        #expect(model.folderKind("photos") == .auto)
    }

    @Test func leavingTheFoldersStopsTheWork() async {
        let connection = FakeConnection(library)
        let (model, _) = await connected(connection)
        model.back()
        #expect(model.page == .form)
        #expect(connection.suggestions.cancels == 1)
        #expect(model.folders.isEmpty)
        #expect(model.pickedCount == 0)
    }

    @Test func pickedParentCoversItsSubfolders() {
        var picks = FolderPicks()
        picks.set("video/movies", picked: true)
        picks.set("video/shows", picked: true)
        picks.set("video-old", picked: true)
        picks.set("video", picked: true)
        #expect(picks.paths == ["video", "video-old"])
        #expect(picks.includes("video/movies"))
        #expect(picks.covering("video/movies/a") == "video")
        // A covered folder cannot be picked or dropped by itself.
        picks.set("video/movies", picked: true)
        picks.set("video/movies", picked: false)
        #expect(picks.paths == ["video", "video-old"])
        picks.set("video", picked: false)
        #expect(!picks.includes("video/movies"))
        picks.set("", picked: true)
        #expect(picks.paths == [""])
        #expect(picks.includes("anything/at/all"))
    }

    @Test func folderPickerAddsAnyLevel() async {
        let (model, _) = await connected(FakeConnection())
        model.openBrowser()
        await model.browseTask?.value
        #expect(model.browser?.folders.map(\.path) == ["video", "photos"])
        model.browse("video")
        await model.browseTask?.value
        model.toggleBrowsed(path: "video/movies", name: "movies")
        model.back()
        await model.browseTask?.value
        #expect(model.browser?.path == "")
        model.back()
        #expect(model.page == .folders)
        #expect(model.folders.map { $0.title(SourceSetupStrings(locale: Locale(identifier: "en"))) } == ["video / movies"])
        #expect(model.isPicked("video/movies"))

        model.openBrowser()
        model.toggleBrowsed(path: "video", name: "video")
        model.closeBrowser()
        #expect(model.pickedCount == 1)
        #expect(model.isCovered("video/movies"))

        model.openBrowser()
        model.browse("locked")
        await model.browseTask?.value
        #expect(model.browser?.problem == .denied)
    }

    @Test(arguments: [
        ("HOME\\anna", "HOME", "anna"), ("anna", nil, "anna"), ("\\anna", nil, "anna"),
        ("HOME\\", nil, "HOME\\"), ("  ", nil, nil),
    ] as [(String, String?, String?)])
    func splitsDomainAndUsername(typed: String, domain: String?, username: String?) {
        let draft = SourceSetupRules.draft(kind: .smb, address: " nas ", username: typed, password: "")
        #expect(draft.domain == domain)
        #expect(draft.username == username)
        #expect(draft.password == nil)
        #expect(draft.address == "nas")
    }

    @Test func webdavKeepsTheBackslash() {
        let draft = SourceSetupRules.draft(kind: .webdav, address: "a", username: "HOME\\anna", password: "p")
        #expect(draft.domain == nil)
        #expect(draft.username == "HOME\\anna")
    }

    @Test func checksTheAddress() {
        let model = form(FakeClient(), address: "   ")
        #expect(!model.canConnect)
        model.address = "HTTP://nas.example/dav"
        #expect(model.canConnect)
        #expect(!model.warnsUnencrypted)
        model.kind = .webdav
        #expect(model.warnsUnencrypted)
        model.address = "https://nas.example/dav"
        #expect(!model.warnsUnencrypted)

        #expect(SourceSetupRules.host(of: "192.168.1.20/media") == "192.168.1.20")
        #expect(SourceSetupRules.host(of: "smb://u@nas.local:445/share") == "nas.local")
        #expect(SourceSetupRules.host(of: "https://[fe80::1]:8443/dav") == "fe80::1")
        #expect(SourceSetupRules.host(of: "\\\\nas\\share") == "nas")
        #expect(SourceSetupRules.grouped(fingerprint: "ab:12:cd:34:ef") == "AB12 CD34 EF")
    }

    @Test func aRefusedSearchSaysSoAndRunsAgainAfterwards() async {
        let client = FakeClient()
        client.denied = true
        let model = SourceSetupModel(client: client)
        model.start()
        for _ in 0..<200 where !model.nearbyDenied { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(model.nearbyDenied && !model.searching)
        client.denied = false
        model.searchAgain()
        #expect(client.searches == 2)
        #expect(!model.nearbyDenied && model.searching)
        model.searchAgain()
        #expect(client.searches == 2)
        model.discard()
    }

    @Test(arguments: [
        ("nas.local", true, SetupProblem.noLocalNetwork),
        ("192.168.1.20", true, .noLocalNetwork),
        ("192.168.1.20", false, .unreachable(address: "192.168.1.20")),
        ("nas.example.com", true, .unreachable(address: "nas.example.com")),
    ])
    func aRefusalExplainsAFailedLocalConnection(address: String, denied: Bool, expected: SetupProblem) async {
        let client = FakeClient()
        client.denied = denied
        let model = SourceSetupModel(client: client)
        model.chooseNetworkShare()
        model.address = address
        model.connect()
        client.attempts[0].gate.open(.failure(SourceError.offline))
        await model.connectTask?.value
        #expect(model.problem == expected)
        model.discard()
    }

    @Test func nearbyServersLeaveOutWhatCannotBeAdded() async {
        let client = FakeClient()
        client.servers = [
            NearbyServer(id: "a", name: "NAS", address: "192.168.1.20", kind: .smb),
            NearbyServer(id: "b", name: "server", address: "192.168.1.31", kind: .jellyfin),
        ]
        let model = SourceSetupModel(client: client)
        model.start()
        for _ in 0..<200 where model.nearby.isEmpty { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(model.nearby.map(\.id) == ["a"])
        #expect(!model.searching)
        model.discard()
    }

    @Test func searchGivesUpWhenNothingIsFound() async {
        let model = SourceSetupModel(client: FakeClient(), searchTimeout: .milliseconds(20))
        model.start()
        #expect(model.searching)
        for _ in 0..<200 where model.searching { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(!model.searching)
        model.discard()
    }
}
