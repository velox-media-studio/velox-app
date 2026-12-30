import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import VeloxCore

extension CoreSuite {
    @Suite struct Changes {
        @Test(.timeLimit(.minutes(1))) func unreadChangesAreMerged() async {
            let events = CoreEvents()
            let library = events.libraryChanges()
            let sources = events.sourceChanges()
            let scans = events.scanChanges()
            func status(_ id: UInt64, _ state: FfiSourceState) -> FfiSourceStatus {
                FfiSourceStatus(sourceId: id, state: state, lastConnectedAtEpochSec: nil)
            }
            func scan(_ id: UInt64, _ phase: FfiScanPhase) -> FfiScanState {
                FfiScanState(sourceId: id, path: nil, phase: phase)
            }
            for revision in [1, 2, 3] as [UInt64] {
                events.onLibraryChanged(revision: revision)
            }
            events.onSourceChanged(status: status(1, .connecting))
            events.onSourceChanged(status: status(2, .online))
            events.onSourceChanged(status: status(1, .offline))
            events.onScanChanged(state: scan(1, .queued))
            events.onScanChanged(state: scan(1, .listing))
            events.onScanChanged(state: scan(1, .cancelled))
            events.onScanChanged(state: scan(2, .queued))
            events.onScanChanged(state: scan(1, .queued))
            events.onScanChanged(state: scan(1, .listing))
            events.finish()

            var revisions: [UInt64] = []
            for await revision in library { revisions.append(revision) }
            #expect(revisions == [3])
            var statuses: [FfiSourceStatus] = []
            for await value in sources { statuses.append(value) }
            #expect(statuses == [status(2, .online), status(1, .offline)])
            var states: [FfiScanState] = []
            for await value in scans { states.append(value) }
            #expect(states == [scan(1, .cancelled), scan(2, .queued), scan(1, .listing)])
        }

        @Test(.timeLimit(.minutes(1))) func cancellingOrReleasingEndsTheSubscription() async throws {
            let events = CoreEvents()
            do {
                let unused = events.libraryChanges()
                #expect(events.subscriberCount == 1)
                withExtendedLifetime(unused) {}
            }
            try await eventually("released subscription") { events.subscriberCount == 0 }
            let reading = Task {
                for await _ in events.scanChanges() {}
            }
            try await eventually("subscription") { events.subscriberCount == 1 }
            reading.cancel()
            await reading.value
            try await eventually("cancelled subscription") { events.subscriberCount == 0 }
        }

        @Test(.timeLimit(.minutes(1))) func onlyRealNetworkChangesAreReportedOnce() async throws {
            let count = CountingBookmarks()
            let queue = DispatchQueue(label: "test-network")
            let filter = NetworkChangeFilter(delay: 0.3, queue: queue) {
                _ = count.startAccess(to: URL(fileURLWithPath: "/"))
            }
            let wifi = NetworkSignature(reachable: true, interfaces: ["wifi"], cellular: false)
            let none = NetworkSignature(reachable: false, interfaces: [], cellular: false)
            let cellular = NetworkSignature(reachable: true, interfaces: ["cellular"], cellular: true)
            func settle() async throws { try await Task.sleep(for: .milliseconds(900)) }

            filter.observe(wifi)
            filter.observe(wifi)
            try await settle()
            #expect(count.started == 0)
            filter.observe(none)
            filter.observe(cellular)
            try await settle()
            #expect(count.started == 1)
            filter.observe(none)
            filter.observe(cellular)
            try await settle()
            #expect(count.started == 1)
        }

        @Test(.timeLimit(.minutes(1))) func waitingForAnOpeningCoreIsBounded() async throws {
            let gate = CoreGate()
            gate.begin()
            let answers = CountingBookmarks()
            let started = Date()
            Thread.detachNewThread {
                _ = gate.wait(upTo: 0.3)
                _ = answers.startAccess(to: URL(fileURLWithPath: "/"))
            }
            try await eventually("the wait to give up") { answers.started == 1 }
            #expect(Date().timeIntervalSince(started) >= 0.3)

            // The end of the attempt releases a waiter long before its limit.
            gate.begin()
            Thread.detachNewThread {
                _ = gate.wait(upTo: 600)
                _ = answers.startAccess(to: URL(fileURLWithPath: "/"))
            }
            try await Task.sleep(for: .milliseconds(100))
            #expect(answers.started == 1)
            #expect(gate.settle(nil))
            try await eventually("the waiter") { answers.started == 2 }
        }
    }
}
