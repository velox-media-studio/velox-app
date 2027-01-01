// What the screens do with a folder: playing, menus and their failures.
import Foundation
import Testing
@testable import Velox

@MainActor
private func makeSession(_ client: ScriptedClient) -> SourcesSession {
    let defaults = UserDefaults(suiteName: "velox.tests.sources")!
    defaults.removePersistentDomain(forName: "velox.tests.sources")
    return SourcesSession(
        client: client, preferences: SourcePreferences(defaults: defaults), locale: Locale(identifier: "zh-Hans")
    )
}

@MainActor
private func loaded(_ client: ScriptedClient, _ snapshot: FolderSnapshot) async -> FolderModel {
    let model = FolderModel(client: client, folder: testFolder)
    model.load(order: FolderOrder(), showAll: false)
    client.listings[client.listings.count - 1].feed.send(snapshot)
    await until { model.snapshot != nil }
    return model
}

@MainActor
@Suite("Playing from a folder")
struct SourcePlayingTests {
    @Test(arguments: [
        (RefreshProblem?.none, true), (.other, true), (.offline, false), (.temporarilyUnavailable, false),
    ])
    func onlyAFailedReadStopsPlaying(problem: RefreshProblem?, plays: Bool) async {
        let client = ScriptedClient()
        let session = makeSession(client)
        var requests: [SourcePlayRequest] = []
        session.onPlay = { requests.append($0) }
        let model = await loaded(client, listing(["a.mkv"], stale: true, problem: problem))
        session.play(model.entries[0], in: model, resume: true)
        #expect(requests.count == (plays ? 1 : 0))
        #expect((session.toast == nil) == plays)
    }

    @Test func theTappedFileIsAskedForAsAFile() async {
        let client = ScriptedClient()
        let session = makeSession(client)
        var requests: [SourcePlayRequest] = []
        session.onPlay = { requests.append($0) }
        let model = await loaded(client, listing(["e2.mkv", "e1.mkv"], folders: ["extras"]))
        session.play(model.entries[2], in: model, resume: false)
        let context = requests.first?.playerContext
        #expect(context?.target == .file(
            sourceId: testFolder.sourceId, path: "media/e1.mkv", fileId: model.entries[2].fileId))
        #expect(context?.title == "e1.mkv" && context?.fromStart == true)
    }

    @Test func playingAllStartsAtTheFirstByNameHoweverThePageIsSorted() async {
        let client = ScriptedClient()
        let session = makeSession(client)
        var requests: [SourcePlayRequest] = []
        session.onPlay = { requests.append($0) }
        session.preferences.sort(by: .name)
        #expect(session.order.descending)
        session.playAll(testFolder)
        await until { !client.listings.isEmpty }
        // It reads the folder by name itself, not in the page's order.
        #expect(client.orders.last == FolderOrder())
        client.listings[0].feed.send(listing(["e1.mkv", "e2.mkv"], folders: ["extras"]))
        client.listings[0].feed.finish()
        await until { !requests.isEmpty }
        #expect(requests.first?.file.name == "e1.mkv")
    }

    @Test func aVideoFoundBySearchIsAskedForAsAFileInItsFolder() async {
        let client = ScriptedClient()
        let session = makeSession(client)
        var requests: [SourcePlayRequest] = []
        session.onPlay = { requests.append($0) }
        let found = SearchFile(
            sourceId: testFolder.sourceId, sourceName: "s", path: "media/e2.mkv", fileId: nil,
            isDirectory: false, sizeBytes: 1, owner: nil, available: true)
        let playing = Task { await session.playFound(found) }
        await until { !client.listings.isEmpty }
        client.listings[0].feed.send(listing(["e1.mkv", "e2.mkv"]))
        #expect(await playing.value == nil)
        let context = requests.first?.playerContext
        #expect(context?.title == "e2.mkv" && context?.fromStart == false)
        #expect(context?.target == .file(
            sourceId: testFolder.sourceId, path: "media/e2.mkv", fileId: requests.first?.file.fileId))
    }
}

@MainActor
@Suite("Menus and pages")
struct SourceMenuTests {
    private let failed = SourcesStrings(locale: Locale(identifier: "zh-Hans"))("toast.failed")

    @Test func aFailedUndoSaysSo() async {
        let client = ScriptedClient()
        client.failsUndo = true
        let session = makeSession(client)
        session.togglePin(testFolder)
        await until { session.toast?.undo != nil }
        session.toast?.undo?()
        await until { session.toast?.message == failed }
    }

    @Test func aFailedFolderPickSaysSo() async {
        let client = ScriptedClient()
        client.failsAdding = true
        let session = makeSession(client)
        session.addFolder(URL(fileURLWithPath: "/tmp/nothing"))
        await until { session.toast?.message == failed }
    }

    @Test func theCaptionSaysAListIsCutShort() {
        let strings = SourcesStrings(locale: Locale(identifier: "zh-Hans"))
        let entries = [videoEntry("a.mkv"), videoEntry("b.mkv")]
        #expect(strings.contents(of: entries, showingAll: false, truncated: true).hasSuffix("只显示前 2 项"))
        #expect(!strings.contents(of: entries, showingAll: false).contains("只显示"))
    }

    @Test func goingBackFindsThePageAsItWas() {
        let session = makeSession(ScriptedClient())
        session.history.push(.folder(testFolder))
        let step = session.history.step
        let page = session.page(for: step, folder: testFolder)
        page.selection = "media/a"
        page.offset = 320
        session.history.push(.folder(testFolder.appending("a")))
        session.history.back()
        #expect(session.page(for: session.history.step, folder: testFolder) === page)
    }
}

@MainActor
@Suite("Changing the login of a denied folder")
struct SourceLoginChangeTests {
    private func setUp() async -> (SourcesSession, ScriptedClient, FolderModel) {
        let client = ScriptedClient()
        let session = makeSession(client)
        let model = await loaded(client, listing(["a.mkv"]))
        let source = SourceItem(
            id: model.folder.sourceId, kind: .smb, name: "NAS", displayAddress: "nas.local",
            username: "guest", state: .online)
        client.items = [source]
        await session.store.reload()
        session.setupClient = SampleSourceSetupClient(
            sources: SampleSourcesClient(caseName: "normal", locale: session.locale))
        return (session, client, model)
    }

    @Test func theFormOpensAtTheUserNameAndSavingReadsAgain() async {
        let (session, client, model) = await setUp()
        session.switchAccount(for: model)
        let form = session.addingSource
        #expect(form?.editing?.id == model.folder.sourceId)
        #expect(form?.page == .form && form?.focusesUsername == true)
        let reads = client.listings.count
        session.finishAdding(.saved(form!.editing!, scanning: false))
        #expect(session.addingSource == nil)
        await until { client.listings.count == reads + 1 }
        #expect(client.listings.count == reads + 1)
        // Stays on the folder.
        #expect(session.path.isEmpty && session.current == .home)
    }

    @Test func closingTheFormDoesNothing() async {
        let (session, client, model) = await setUp()
        session.switchAccount(for: model)
        let reads = client.listings.count
        session.finishAdding(.dismissed)
        #expect(session.loginChange == nil && client.listings.count == reads)
    }
}
