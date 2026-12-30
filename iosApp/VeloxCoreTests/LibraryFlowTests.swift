import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import VeloxCore

extension CoreSuite {
    @Suite struct LibraryFlow {
        @Test(.timeLimit(.minutes(3))) func localFolderIsBrowsedScannedAndRemembered() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            let titles = ["Copper Kite", "Paper Harbor", "Quiet Meridian"]
            for title in titles {
                try sandbox.movie(title, in: films)
            }

            var (host, services) = try await openHost(sandbox)
            let scans = Recorder(host.events.scanChanges())
            let library = Recorder(host.events.libraryChanges())
            let source = try await addSource(films, to: host, services, scanning: true)

            let cursor = services.sources.openFolder(
                sourceId: source.id, path: "",
                order: FfiFolderOrder(field: .name, descending: false), showAll: false
            )
            var listing: FfiFolderSnapshot?
            while let snapshot = try await cursor.next() {
                listing = snapshot
            }
            #expect(listing?.complete == true)
            #expect(listing?.entries.map(\.name) == titles.map { $0 + ".mkv" })

            try await eventually("end of the scan") { scans.values.contains { $0.phase.isFinal } }
            guard case .completed = scans.values.last?.phase else {
                Issue.record("scan ended as \(String(describing: scans.values.last?.phase))")
                return
            }
            try await eventually("library change") { !library.values.isEmpty }
            let movies = try await moviePage(services.library)
            #expect(movies.map(\.title) == titles)
            _ = try await services.library.markMovieWatched(movieId: movies[0].id, watched: true)
            host.shutdown()

            (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let again = try await moviePage(services.library)
            #expect(again.map(\.title) == titles)
            #expect(again.map(\.watched) == [true, false, false])
            #expect(try await services.sources.list().map(\.name) == ["films"])
            #expect(host.folders.activeGrantCount <= 1)
        }

        @Test(.timeLimit(.minutes(3))) func aSubscriberThatNeverReadsLosesNoScanResult() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let films = try sandbox.folder("films")
            try sandbox.movie("Copper Kite", in: films)
            let (host, services) = try await openHost(sandbox)
            let idle = host.events.scanChanges()
            let statuses = [Recorder(host.events.sourceChanges()), Recorder(host.events.sourceChanges())]
            let source = try await addSource(films, to: host, services, scanning: false)
            let busy = Recorder(host.events.scanChanges())
            func finals(_ states: [FfiScanState]) -> Int { states.filter { $0.phase.isFinal }.count }

            for scan in 1...20 {
                try services.core.startScan(sourceId: source.id, path: nil)
                try await eventually("result of scan \(scan)") { finals(busy.values) == scan }
            }
            _ = try await services.sources.check(sourceId: source.id, cancel: FfiCancel())
            try await eventually("source state") { statuses.allSatisfy { !$0.values.isEmpty } }

            host.shutdown()
            var unread: [FfiScanState] = []
            for await state in idle {
                unread.append(state)
            }
            #expect(finals(unread) == 20)
            #expect(unread.count <= 21)
            try await eventually("stream end") { busy.ended && statuses.allSatisfy(\.ended) }
            #expect(host.events.subscriberCount == 0)
        }

        @Test(.timeLimit(.minutes(3))) func listingSurvivesTheBackground() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let many = try sandbox.folder("many")
            for index in 0..<3000 {
                _ = FileManager.default.createFile(
                    atPath: many.appendingPathComponent("Clip \(index).mkv").path, contents: nil
                )
            }
            let (host, services) = try await openHost(sandbox)
            defer { host.shutdown() }
            let source = try await addSource(many, to: host, services, scanning: false)
            let cursor = services.sources.openFolder(
                sourceId: source.id, path: "",
                order: FfiFolderOrder(field: .name, descending: false), showAll: false
            )
            var last = try await cursor.next()
            host.setForeground(false)
            host.setForeground(true)
            host.networkChanged()
            host.setForeground(false)
            while let snapshot = try await cursor.next() {
                last = snapshot
            }
            host.setForeground(true)
            #expect(last?.complete == true)
            #expect(last?.entries.count == 3000)
        }

        @Test(.timeLimit(.minutes(2))) func shutdownReturnsEveryPendingCall() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            let server = try SilentServer()
            let (host, services) = try await openHost(sandbox)
            let streams = [Recorder(host.events.scanChanges()), Recorder(host.events.scanChanges())]
            let attempts = (0..<3).map { _ in
                services.sources.startConnect(draft: FfiSourceDraft(
                    kind: .webdav, address: "http://127.0.0.1:\(server.port)/", username: nil,
                    password: nil, domain: nil, trustedCertificate: nil
                ))
            }
            var answers: [String] = []
            for attempt in attempts {
                Task {
                    do {
                        _ = try await attempt.result()
                        answers.append("connected")
                    } catch FfiSourceError.Cancelled {
                        answers.append("cancelled")
                    } catch FfiSourceError.Closed {
                        answers.append("closed")
                    } catch {
                        answers.append("\(error)")
                    }
                }
            }
            try await Task.sleep(for: .milliseconds(200))
            #expect(answers.isEmpty)

            host.shutdown()
            try await eventually("pending calls", within: 10) { answers.count == 3 }
            // A connection being made reports that it was stopped, one way or
            // the other.
            #expect(answers.allSatisfy { $0 == "cancelled" || $0 == "closed" }, "\(answers)")
            try await eventually("stream end") { streams.allSatisfy(\.ended) }
            await #expect(throws: FfiSourceError.self) { _ = try await services.sources.list() }
            #expect(throws: FfiSourceError.self) { try services.core.startScan(sourceId: 1, path: nil) }
            let late = Recorder(host.events.sourceChanges())
            try await eventually("late stream") { late.ended }
            withExtendedLifetime(server) {}
        }
    }
}
