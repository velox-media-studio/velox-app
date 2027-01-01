import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox

private func changes(_ updates: [LibraryUpdate]) -> [UInt64] {
    updates.compactMap { if case .changed(let revision) = $0 { revision } else { nil } }
}

private func scans(_ updates: [LibraryUpdate]) -> [ScanProgress?] {
    updates.compactMap { if case .scan(let progress) = $0 { .some(progress) } else { nil } }
}

/// A source whose server takes the connection and never answers, marked offline.
@MainActor
private func silentSource(_ server: SilentServer, _ name: String, _ services: CoreServices) async throws {
    let source = try await services.library.createSource(input: FfiSourceInput(
        kind: .webdav, name: name, address: "http://127.0.0.1:\(server.port)/\(name)/",
        options: "{}", credentialRef: nil))
    _ = try await services.library.setSourceAvailable(sourceId: source.id, available: false)
}

extension CoreSuite {
    @Suite struct LibraryUpdates {
        @Test(.timeLimit(.minutes(3))) func changesArriveAtMostOnceASecondAndTheLastOneAlways() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let (host, _) = try await openHost(sandbox)
            defer { host.shutdown() }
            let updates = Recorder(CoreLibraryBrowseClient(host: host).updates())
            try await Task.sleep(for: .milliseconds(300))

            for revision in 1...20 {
                host.events.onLibraryChanged(revision: UInt64(revision))
                try await Task.sleep(for: .milliseconds(10))
            }
            try await eventually("the newest revision") { changes(updates.values).last == 20 }
            try await Task.sleep(for: .milliseconds(1500))
            #expect(changes(updates.values).count <= 2)
            #expect(changes(updates.values).last == 20)
        }

        @Test(.timeLimit(.minutes(3))) func connectingAgainIsNotAChangeOfSources() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let updates = Recorder(CoreLibraryBrowseClient(host: host).updates())
            try await Task.sleep(for: .milliseconds(300))
            func sourceNotices() -> Int { updates.values.filter { $0 == .sources }.count }

            let source = try await addSource(films, to: host, services, scanning: false)
            try await eventually("the new source") { sourceNotices() == 1 }
            for _ in 0..<10 {
                for state in [FfiSourceState.connecting, .online] {
                    host.events.onSourceChanged(status: FfiSourceStatus(
                        sourceId: source.id, state: state, lastConnectedAtEpochSec: nil))
                    try await Task.sleep(for: .milliseconds(20))
                }
                _ = try await services.sources.check(sourceId: source.id, cancel: FfiCancel())
            }
            try await Task.sleep(for: .milliseconds(500))
            #expect(sourceNotices() == 1)

            try await services.sources.remove(sourceId: source.id)
            try await eventually("the removed source") { sourceNotices() == 2 }
        }

        @Test(.timeLimit(.minutes(3))) func droppedAndClosedStreamsLeaveNothing() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let (host, _) = try await openHost(sandbox)
            defer { host.shutdown() }
            let client = CoreLibraryBrowseClient(host: host)
            for _ in 0..<100 {
                let updates = client.updates()
                let reading = Task { for await _ in updates {} }
                await Task.yield()
                reading.cancel()
                await reading.value
            }
            try await eventually("no subscription left") { host.events.subscriberCount == 0 }

            let both = [Recorder(client.updates()), Recorder(client.updates())]
            host.events.onLibraryChanged(revision: 7)
            try await eventually("both subscribers") { both.allSatisfy { changes($0.values) == [7] } }
            // One is sent while the last is still being held back.
            host.events.onLibraryChanged(revision: 8)
            host.shutdown()
            try await eventually("the end") { both.allSatisfy(\.ended) }
            #expect(both.allSatisfy { changes($0.values) == [7, 8] })
            #expect(host.events.subscriberCount == 0)
            let late = Recorder(client.updates())
            try await eventually("a late subscriber ends") { late.ended }
        }

        @Test(.timeLimit(.minutes(2))) func aRetryGivesUpInTimeAndStopsWhenCancelled() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let server = try SilentServer()
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            for name in ["one", "two", "three", "four", "five", "six"] {
                try await silentSource(server, name, services)
            }
            let clock = ContinuousClock()
            let limited = CoreLibraryBrowseClient(host: host, retryTimeout: .seconds(1))
            let took = await clock.measure { await limited.retryOffline() }
            #expect(took >= .seconds(1) && took < .seconds(4), "\(took)")

            let patient = CoreLibraryBrowseClient(host: host, retryTimeout: .seconds(60))
            let cancelled = await clock.measure {
                let retry = Task { await patient.retryOffline() }
                try? await Task.sleep(for: .milliseconds(300))
                retry.cancel()
                await retry.value
            }
            #expect(cancelled < .seconds(3), "\(cancelled)")
        }

        @Test(.timeLimit(.minutes(2))) func nothingIsCalledUnrecognizedWhileAScanRuns() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let camera = films.appendingPathComponent("Camera", isDirectory: true)
            try FileManager.default.createDirectory(at: camera, withIntermediateDirectories: true)
            try writeVideo(Data(), to: camera.appendingPathComponent("loose.mkv"))
            let server = try SilentServer()
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let client = CoreLibraryBrowseClient(host: host)
            let states = Recorder(host.events.scanChanges())
            _ = try await addSource(films, to: host, services, scanning: true)
            try await eventually("the scan") { states.values.contains { $0.phase.isFinal } }
            let idle = try await client.overview()
            #expect(idle.unrecognized != nil)

            try await silentSource(server, "silent", services)
            let silent = try #require(try await services.library.listSources().first { $0.name == "silent" })
            try await services.library.setFolderInLibrary(
                sourceId: silent.id, path: "", included: true, kind: .movie)
            try services.core.startScan(sourceId: silent.id, path: nil)
            #expect(services.core.scanStates().contains { !$0.phase.isFinal })
            let scanning = try await client.overview()
            #expect(scanning.unrecognized == nil)
            // The library was scanned before, so this is not a first scan.
            #expect(scanning.scan == nil)
        }

        @Test(.timeLimit(.minutes(10))) func aThousandMoviesAreScannedReportedAndReadQuickly() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            for index in 0..<1000 {
                let title = String(format: "Film %c%04d", 65 + index % 26, index)
                let folder = films.appendingPathComponent(title, isDirectory: true)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
                try writeVideo(Data(), to: folder.appendingPathComponent(title + ".mkv"))
                let nfo = "<movie><title>\(title)</title><year>\(1980 + index % 40)</year>"
                    + "<rating>\(Double(index % 90) / 10)</rating><genre>Drama</genre></movie>"
                try Data(nfo.utf8).write(to: folder.appendingPathComponent(title + ".nfo"))
            }
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let client = CoreLibraryBrowseClient(host: host)
            let updates = Recorder(client.updates())
            let states = Recorder(host.events.scanChanges())
            let source = try await addSource(films, to: host, services, scanning: true)

            var seen: [ScanProgress] = []
            try await eventually("end of the first scan", within: 400) {
                let overview = try await client.overview()
                if let scan = overview.scan {
                    seen.append(scan)
                    #expect(overview.unrecognized == nil)
                }
                return states.values.contains { $0.phase.isFinal }
            }
            try await eventually("the last progress") { scans(updates.values).last == .some(nil) }
            #expect(!seen.isEmpty)
            #expect(seen.allSatisfy { $0.sourceName == "films" })
            #expect(scans(updates.values).contains { $0 != nil })
            #expect(try await client.overview().scan == nil)

            // Scanning again is not a first scan.
            let before = scans(updates.values).count
            let again = Recorder(host.events.scanChanges())
            try services.core.startScan(sourceId: source.id, path: nil)
            try await eventually("end of the second scan", within: 400) {
                let scan = try await client.overview().scan
                #expect(scan == nil)
                return again.values.contains { $0.phase.isFinal }
            }
            try await Task.sleep(for: .milliseconds(300))
            #expect(scans(updates.values).dropFirst(before).allSatisfy { $0 == nil })

            let clock = ContinuousClock()
            var timings: [String] = []
            func timed(_ name: String, _ work: () async throws -> Void) async rethrows {
                let took = try await clock.measure { try await work() }
                timings.append("\(name) \(took.formatted(.units(allowed: [.milliseconds])))")
            }
            try await timed("overview") {
                let count = try await client.overview().allCount
                #expect(count == 1000)
            }
            for sort in WallSort.allCases {
                let query = WallQuery(sort: sort, direction: sort.defaultDirection)
                try await timed("page by \(sort)") {
                    let total = try await client.page(query, offset: 0, limit: 60).total
                    #expect(total == 1000)
                }
                try await timed("sections by \(sort)") {
                    let sections = try await client.sections(query)
                    #expect(!sections.isEmpty)
                }
            }
            print("1000 movies: " + timings.joined(separator: ", "))
        }

        @Test(.timeLimit(.minutes(10))) func aShowOfAThousandEpisodesOpensQuickly() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let series = try sandbox.folder("series")
            let show = series.appendingPathComponent("Long Harbor", isDirectory: true)
            for season in 1...40 {
                let folder = show.appendingPathComponent("Season \(season)", isDirectory: true)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                for episode in 1...25 {
                    let name = String(format: "Long Harbor S%02dE%02d.mkv", season, episode)
                    try writeVideo(Data(), to: folder.appendingPathComponent(name))
                }
            }
            try Data("<tvshow><title>Long Harbor</title></tvshow>".utf8)
                .write(to: show.appendingPathComponent("tvshow.nfo"))
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let states = Recorder(host.events.scanChanges())
            let address = try host.folders.add(series)
            let draft = try await services.sources.startConnect(draft: localDraft(address)).result()
            _ = try await draft.save(
                name: "series", checkOnOpen: false, selections: [FfiFolderSelection(path: "", kind: .show)])
            try await eventually("the scan", within: 400) { states.values.contains { $0.phase.isFinal } }

            let item = try #require(try await CoreLibraryBrowseClient(host: host)
                .page(WallQuery(), offset: 0, limit: 1).items.first)
            var detail: ShowDetail?
            let client = CoreLibraryClient(host: host)
            let took = try await ContinuousClock().measure {
                detail = try await client.fetchShowDetail(id: item.id)
            }
            print("1000 episodes: fetchShowDetail \(took.formatted(.units(allowed: [.milliseconds])))")
            #expect(detail?.seasons.map(\.episodes.count) == Array(repeating: 25, count: 40))
            #expect(detail?.seasons.last?.episodes.last?.file?.locator
                == "Long Harbor/Season 40/Long Harbor S40E25.mkv")
        }

        @Test func scansRunningTogetherAddUp() {
            func source(_ id: UInt64, _ name: String) -> FfiSource {
                FfiSource(
                    id: id, kind: .local, name: name, address: "", options: "{}", credentialRef: nil,
                    sortOrder: 0, available: true, lastScanAtEpochSec: nil, lastScanStatus: nil,
                    lastScanMessage: nil, createdAtEpochSec: 0, firstScanDone: false)
            }
            func state(_ id: UInt64, _ phase: FfiScanPhase) -> FfiScanState {
                FfiScanState(sourceId: id, path: nil, phase: phase)
            }
            let sources = [source(1, "one"), source(2, "two")]
            let listed = state(2, .identifying(recognized: 3, filesDone: 4, filesTotal: 9, listingDone: true))
            #expect(FirstScans.sum([state(1, .listing), listed], sources: sources)
                == ScanProgress(sourceName: "two", recognized: 3, scannedFiles: 4, totalFiles: nil))
            let listing = state(1, .identifying(recognized: 1, filesDone: 2, filesTotal: 5, listingDone: false))
            #expect(FirstScans.sum([listing, listed], sources: sources)
                == ScanProgress(sourceName: "one", recognized: 4, scannedFiles: 6, totalFiles: nil))
            let done = state(1, .identifying(recognized: 1, filesDone: 2, filesTotal: 5, listingDone: true))
            #expect(FirstScans.sum([done, listed], sources: sources)
                == ScanProgress(sourceName: "one", recognized: 4, scannedFiles: 6, totalFiles: 14))
            #expect(FirstScans.sum([state(1, .queued)], sources: sources)
                == ScanProgress(sourceName: "one", recognized: 0, scannedFiles: 0, totalFiles: nil))
        }
    }
}
