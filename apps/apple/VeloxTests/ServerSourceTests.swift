import Foundation
import Testing
@testable import Velox

private func defaults() -> UserDefaults {
    let name = "server-source-tests-\(UUID().uuidString)"
    let store = UserDefaults(suiteName: name)!
    store.removePersistentDomain(forName: name)
    return store
}

@Suite struct ServerSourceTests {
    @Test func namesOfServerFoldersAreKeptAcrossLaunches() {
        let store = defaults()
        let book = SourceNameBook(defaults: store)
        book.learn([FolderEntry(name: "Shows", path: "7be204", isFolder: true)], source: 11)
        let reread = SourceNameBook(defaults: store)
        #expect(reread.name(of: FolderRef(sourceId: 11, path: "7be204")) == "Shows")
        #expect(reread.name(of: FolderRef(sourceId: 12, path: "7be204")) == nil)
    }

    @Test func filesAreNotKeptAndTheOldestNamesGoFirst() {
        let book = SourceNameBook(defaults: defaults())
        book.learn([FolderEntry(name: "a.mkv", path: "f", isFolder: false)], source: 11)
        #expect(book.name(of: FolderRef(sourceId: 11, path: "f")) == nil)
        let many = (0...SourceNameBook.limit).map { FolderEntry(name: "n\($0)", path: "p\($0)", isFolder: true) }
        book.learn(many, source: 11)
        #expect(book.name(of: FolderRef(sourceId: 11, path: "p0")) == nil)
        #expect(book.name(of: FolderRef(sourceId: 11, path: "p\(SourceNameBook.limit)")) != nil)
    }

    @Test func theLibrariesOfASavedServerAreKeptByName() async {
        let sources = SampleSourcesClient(caseName: "default")
        let model = SourceSetupModel(client: SampleSourceSetupClient(sources: sources))
        model.chooseMediaServer()
        model.address = "192.168.1.31:8096"
        model.username = "guest"
        model.password = "velox"
        model.connect()
        await model.connectTask?.value
        await model.suggestTask?.value
        model.save(includingFolders: true)
        await model.saveTask?.value
        #expect(model.outcome != nil)
        #expect(!model.savedLibraries.isEmpty)
        #expect(model.savedLibraries.allSatisfy { !$0.name.isEmpty })
    }

    @Test func aRemovedSourceLeavesNoNamesBehind() {
        let store = defaults()
        let book = SourceNameBook(defaults: store)
        let server = { (id: UInt64) in
            SourceItem(
                id: id, kind: .jellyfin, name: "s", displayAddress: "a", username: nil,
                state: .online, checkOnOpen: false)
        }
        book.note([server(1), server(11)])
        for source in [UInt64(1), 11] {
            book.learn([FolderEntry(name: "Shows", path: "7be204", isFolder: true)], source: source)
        }
        // A new launch, and source 1 is not in the list any more.
        let later = SourceNameBook(defaults: store)
        later.note([server(11)])
        #expect(later.name(of: FolderRef(sourceId: 1, path: "7be204")) == nil)
        #expect(later.name(of: FolderRef(sourceId: 11, path: "7be204")) == "Shows")
        #expect(store.stringArray(forKey: "sources.servers") == ["11"])
        #expect(store.stringArray(forKey: "sources.serverNameOrder") == ["11/7be204"])
        later.note([])
        #expect(store.stringArray(forKey: "sources.servers") == [])
        #expect(store.dictionary(forKey: "sources.serverNames")?.isEmpty == true)
    }

    @Test func librariesKeepTheirNamesUntilTheServerAnswers() async {
        let book = SourceNameBook(defaults: defaults())
        book.learn([FolderEntry(name: "Kept", path: "0a1b", isFolder: true)], source: SampleSourcesClient.jellyfinID)
        let sources = SampleSourcesClient(caseName: "default")
        let model = SourceDetailModel(
            id: SampleSourcesClient.jellyfinID, store: SourcesStore(client: sources),
            setup: SampleSourceSetupClient(sources: sources), locale: Locale(identifier: "en"), names: book)
        await model.store.reload()
        #expect(model.folderName("0a1b") == "Kept")
        #expect(model.folderName("9f9f") == SourceNameBook.unknown)
    }

    @Test func theDeviceNameIsOnlyEverTheKindOfDevice() {
        #expect(["iPhone", "iPad", "Mac"].contains(DeviceName.generic))
    }

    @Test func aFoundServerFileIsOpenedWhereItIsAndShownByName() {
        var file = SearchFile(
            sourceId: 4, sourceName: "Study", path: "Harbor (2001).mkv", fileId: 9,
            isDirectory: false, sizeBytes: 1, owner: nil, available: true)
        file.openPath = "0a1b/2c3d.4e5f.mkv"
        file.shownNames = [file.path]
        #expect(file.location == "0a1b/2c3d.4e5f.mkv")
        #expect(file.name == "Harbor (2001).mkv")
        var twin = file
        twin.openPath = "0a1b/6a7b.8c9d.mkv"
        #expect(twin.id != file.id)
    }

    @Test func aDiscEntryCannotBePlayed() {
        var entry = FolderEntry(name: "Disc", path: "9d0e11", isFolder: false, category: .video)
        #expect(entry.isPlayable)
        entry.isDisc = true
        #expect(!entry.isPlayable)
    }

    @Test func aServerOffersOnlyTheOriginal() {
        let all = [
            MediaQuality(id: "directPlay", bitrateMbps: 40, labelKey: nil, directPlay: true),
            MediaQuality(id: "1080p", bitrateMbps: 8, labelKey: nil, directPlay: false),
        ]
        for kind in [SourceKind.jellyfin, .emby] {
            #expect(ServerQualityRules.offered(all, kind: kind) == [all[0]])
        }
        #expect(ServerQualityRules.offered(all, kind: .smb) == all)
    }

    @Test(arguments: [
        ("32", SetupProblem.notAServer(.jellyfin)),
        ("34", .tooOld(version: "10.8.13", minimum: "10.9")),
        ("35", .accountDisabled),
        ("36", .addressChanged(address: "https://192.168.1.31:8920")),
        ("37", .timedOut),
    ])
    func eachServerFailureHasItsOwnMessage(host: String, expected: SetupProblem) async {
        let sources = SampleSourcesClient(caseName: "default")
        let model = SourceSetupModel(client: SampleSourceSetupClient(sources: sources))
        model.chooseMediaServer()
        model.address = "192.168.1.\(host):8096"
        model.username = "guest"
        model.connect()
        await model.connectTask?.value
        #expect(model.problem == expected)
        model.discard()
    }

    @Test func aMovedServerIsRetriedAtItsNewAddress() async {
        let sources = SampleSourcesClient(caseName: "default")
        let model = SourceSetupModel(client: SampleSourceSetupClient(sources: sources))
        model.chooseMediaServer()
        model.address = "192.168.1.36:8096"
        model.username = "guest"
        model.connect()
        await model.connectTask?.value
        model.useNewAddress()
        #expect(model.address == "https://192.168.1.31:8920")
        await model.connectTask?.value
        #expect(model.problem == nil)
        model.discard()
    }

    private func detail(_ caseName: String) -> SourceDetailModel {
        let sources = SampleSourcesClient(caseName: caseName)
        return SourceDetailModel(
            id: SampleSourcesClient.jellyfinID, store: SourcesStore(client: sources),
            setup: SampleSourceSetupClient(sources: sources), locale: Locale(identifier: "en"))
    }

    @Test func librariesAreNamedEvenBeforeTheSourcesAreListed() async {
        let model = detail("settings")
        await model.load()
        #expect(model.folderName(SampleServer.movies) == "电影")
    }

    @Test func theLibrariesOfASavedServerArePickedByName() async {
        let model = detail("settings")
        await model.load()
        model.changeFolders()
        guard let form = model.sheet else { return #expect(Bool(false), "no form") }
        await form.suggestTask?.value
        #expect(form.picksLibraries)
        #expect(!form.folders.isEmpty)
        #expect(form.folders.allSatisfy { $0.isLibrary && !$0.name.isEmpty })
        form.discard()
    }

    @Test func aMovedServerGivesItsNewAddressInSettings() async {
        let model = detail("settings-server-moved")
        await model.load()
        #expect(model.serverFailure == .addressChanged(address: "https://192.168.1.31:8920"))
    }

    @Test func aWrongPasswordAtTheNewAddressIsSaidAsSuch() async {
        let model = detail("settings-server-moved")
        await model.load()
        model.editConnection()
        guard let form = model.sheet else { return #expect(Bool(false), "no form") }
        form.address = "192.168.1.22:8096"
        form.password = "mistyped"
        form.connect()
        await form.connectTask?.value
        #expect(form.problem == .wrongPassword)
        form.discard()
    }

    @Test func aFailedEditSaysNothingAboutTheSavedSource() async {
        let model = detail("settings")
        await model.load()
        model.editConnection()
        guard let form = model.sheet else { return #expect(Bool(false), "no form") }
        form.address = "192.168.1.40:8096"
        form.password = "velox"
        form.connect()
        await form.connectTask?.value
        #expect(form.problem != nil)
        await model.load()
        #expect(model.serverFailure == nil)
        form.discard()
    }

    @Test func nothingIsOfferedToAddWithoutAUsableLibrary() async {
        let sources = SampleSourcesClient(caseName: "default")
        let model = SourceSetupModel(client: SampleSourceSetupClient(sources: sources))
        model.chooseMediaServer()
        model.address = "192.168.1.38:8096"
        model.username = "guest"
        model.connect()
        await model.connectTask?.value
        for _ in 0..<300 where model.showsAddButton { try? await Task.sleep(for: .milliseconds(10)) }
        #expect(model.hasNoUsableLibrary)
        #expect(!model.showsAddButton)
        model.discard()
    }
}
