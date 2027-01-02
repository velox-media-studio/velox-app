import Foundation
import Testing
@testable import Velox

@Suite("What switching back brings up")
struct KeptPlacesTests {
    private let folder = SourceRoute.folder(FolderRef(sourceId: 3, path: "a/b"))
    private let root = SourceRoute.folder(FolderRef(sourceId: 3))

    @Test func aSourceOpensWhereItWasLeft() {
        var places = SourcePlaces()
        #expect(places.destination(sidebar: 3, root: root) { _ in true }.route == root)
        places.leave(folder, sidebar: 3, offset: 420)
        let back = places.destination(sidebar: 3, root: root) { _ in true }
        #expect(back == SourcePlaces.Place(route: folder, offset: 420))
        #expect(places.destination(sidebar: 4, root: .local) { _ in true }.route == .local)
    }

    @Test func aRemovedSourceIsNotGoneBackTo() {
        var places = SourcePlaces()
        places.leave(folder, sidebar: 3, offset: 420)
        #expect(places.destination(sidebar: 3, root: root) { _ in false }.route == root)
    }

    @Test func eachPanelButtonRemembersItsOwnPage() throws {
        let defaults = try #require(UserDefaults(suiteName: "velox.tests.panel"))
        defaults.removePersistentDomain(forName: "velox.tests.panel")
        var memory = PanelMemory(defaults: defaults)
        #expect(memory.more == .picture && memory.tracks == .subtitles)
        memory.saw(.list, defaults: defaults)
        memory.saw(.audio, defaults: defaults)
        let next = PanelMemory(defaults: defaults)
        #expect(next.more == .list && next.tracks == .audio)
        #expect(next.morePage(hasList: true) == .list)
        #expect(next.morePage(hasList: false) == .picture)
    }
}
