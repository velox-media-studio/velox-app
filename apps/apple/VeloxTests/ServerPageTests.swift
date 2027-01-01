import Foundation
import Testing
@testable import Velox

@Suite("Pages of a media server")
struct ServerPageTests {
    private func session() -> SourcesSession {
        let store = UserDefaults(suiteName: "server-page-tests-\(UUID().uuidString)")!
        return SourcesSession(
            client: SampleSourcesClient(caseName: "default"), preferences: SourcePreferences(defaults: store),
            locale: Locale(identifier: "en"))
    }

    @Test func aDeepFolderNamesItsParentsAndNeverShowsAnId() async {
        let session = session()
        await session.store.reload()
        let season = FolderRef(sourceId: SampleSourcesClient.jellyfinID, path: SampleServer.season)
        for id in season.path.split(separator: "/") {
            #expect(!session.location(of: season).contains(id))
            #expect(!session.displayName(of: season).contains(id))
        }
        await session.resolveNames(season)
        #expect(session.location(of: season) == "书房 Jellyfin / 剧集 / 第七个信号 / 第 1 季")
    }

    @Test func aMovedServerIsKnownToAPageOpenedAtLaunch() async {
        let defaults = UserDefaults(suiteName: "server-page-tests-\(UUID().uuidString)")!
        let client = SampleSourcesClient(caseName: "server-moved")
        let session = SourcesSession(
            client: client, preferences: SourcePreferences(defaults: defaults), locale: Locale(identifier: "en"))
        session.setupClient = SampleSourceSetupClient(sources: client)
        await session.checkServer(SampleSourcesClient.jellyfinID)
        #expect(session.serverFailures[SampleSourcesClient.jellyfinID]
            == .addressChanged(address: "https://192.168.1.31:8920"))
    }
}
