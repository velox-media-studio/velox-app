import Foundation
import Testing
@testable import Velox
@preconcurrency import VeloxCoreBindings

private nonisolated func source(listed: Bool, done: Bool) -> FfiSource {
    FfiSource(
        id: 1, kind: .webdav, name: "one", address: "", options: "{}", credentialRef: nil,
        sortOrder: 0, available: true, lastScanAtEpochSec: nil,
        lastScanStatus: listed ? .completed : nil, lastScanMessage: nil, createdAtEpochSec: 0,
        firstScanDone: done)
}

/// The library as the core describes it to a page that was not there when the
/// scan began: one title recognized, two files still to go.
private nonisolated struct MidScanClient: LibraryBrowseClient {
    var done = false

    func overview() async throws -> LibraryOverview {
        var overview = LibraryOverview(hasSources: true, allCount: 1, movieCount: 1)
        overview.scan = FirstScans.progress(
            [FfiScanState(sourceId: 1, path: nil, phase: .identifying(
                recognized: 1, filesDone: 1, filesTotal: 3, listingDone: true))],
            sources: [source(listed: true, done: done)], appFolderHasTitles: false)
        return overview
    }

    func page(_ query: WallQuery, offset: Int, limit: Int) async throws -> WallPage {
        WallPage(items: [], total: 0, revision: 1)
    }

    func sections(_ query: WallQuery) async throws -> [WallSection] { [] }
    func continueWatching(limit: Int) async throws -> [ContinueItem] { [] }
    func updates() -> AsyncStream<LibraryUpdate> { AsyncStream { $0.finish() } }
    func retryOffline() async {}
}

extension CoreSuite {
    @Suite struct FirstScanning {
        /// The app adds its own folder at first launch and scans it, empty.
        @Test func theAppsOwnFolderCountsOnlyWithSomethingInIt() {
            var own = source(listed: true, done: true)
            own.id = 2
            own.address = appFolderAddress
            let sources = [own, source(listed: true, done: false)]
            let states = [FfiScanState(sourceId: 1, path: nil, phase: .listing)]
            #expect(FirstScans.progress(states, sources: sources, appFolderHasTitles: false) != nil)
            #expect(FirstScans.progress(states, sources: sources, appFolderHasTitles: true) == nil)
        }

        @MainActor @Test func aPageOpenedMidwayShowsTheScanInTheOrderTitlesArrive() async {
            let store = LibraryBrowseStore(client: MidScanClient(), defaults: nil)
            await store.start()
            #expect(store.overview?.scan == ScanProgress(
                sourceName: "one", recognized: 1, scannedFiles: 1, totalFiles: 3))
            #expect(store.query.sort == .addedAt)
            #expect(store.query.direction == .ascending)
        }

        @MainActor @Test func aLaterScanLooksLikeNothingSpecial() async {
            let store = LibraryBrowseStore(client: MidScanClient(done: true), defaults: nil)
            await store.start()
            #expect(store.overview?.scan == nil)
            #expect(store.query.direction == .descending)
        }
    }
}
