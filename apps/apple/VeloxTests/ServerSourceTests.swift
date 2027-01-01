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

    @Test func aMovedServerGivesItsNewAddressInSettings() async {
        let model = detail("settings-server-moved")
        await model.load()
        #expect(model.serverFailure == .addressChanged(address: "https://192.168.1.31:8920"))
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
