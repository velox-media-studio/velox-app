// A scripted sources client, a clock the tests move by hand, and a way to wait
// for a condition. Foundation only.
import Foundation
import Testing
@testable import Velox

/// Waits until `condition` holds. Fails the test after a generous deadline.
@MainActor
func until(
    _ what: String = "condition", timeout: Duration = .seconds(10),
    sourceLocation: SourceLocation = #_sourceLocation, _ condition: () -> Bool
) async {
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    while !condition() {
        if clock.now > deadline {
            Issue.record("timed out waiting for \(what)", sourceLocation: sourceLocation)
            return
        }
        try? await Task.sleep(for: .milliseconds(1))
    }
}

/// Lets everything that is already queued run.
@MainActor
func settle() async {
    for _ in 0..<50 { await Task.yield() }
    try? await Task.sleep(for: .milliseconds(20))
}

/// A stream the test feeds and the code under test reads with `next()`.
nonisolated final class Feed<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [Result<Value?, Error>] = []
    private var waiter: CheckedContinuation<Value?, Error>?
    private var cancelled = false

    var isCancelled: Bool { lock.withLock { cancelled } }

    func send(_ value: Value) { put(.success(value)) }
    func finish() { put(.success(nil)) }
    func fail(_ error: Error) { put(.failure(error)) }

    private func put(_ result: Result<Value?, Error>) {
        let waiting: CheckedContinuation<Value?, Error>? = lock.withLock {
            if let waiter {
                self.waiter = nil
                return waiter
            }
            values.append(result)
            return nil
        }
        waiting?.resume(with: result)
    }

    func take() async throws -> Value? {
        try await withCheckedThrowingContinuation { continuation in
            let ready: Result<Value?, Error>? = lock.withLock {
                if cancelled { return .success(nil) }
                if !values.isEmpty { return values.removeFirst() }
                waiter = continuation
                return nil
            }
            if let ready { continuation.resume(with: ready) }
        }
    }

    func stop() {
        let waiting: CheckedContinuation<Value?, Error>? = lock.withLock {
            cancelled = true
            defer { waiter = nil }
            return waiter
        }
        waiting?.resume(returning: nil)
    }
}

nonisolated final class ScriptedListing: FolderListing {
    let feed = Feed<FolderSnapshot>()
    let folder: FolderRef
    init(folder: FolderRef) { self.folder = folder }
    func next() async throws -> FolderSnapshot? { try await feed.take() }
    func cancel() { feed.stop() }
}

nonisolated final class ScriptedSummaries: FolderSummaries {
    let feed = Feed<FolderSummary>()
    let paths: [String]
    init(paths: [String]) { self.paths = paths }
    func next() async throws -> FolderSummary? { try await feed.take() }
    func cancel() { feed.stop() }
}

nonisolated struct Refused: Error {}

/// Hands out listings and counts that the test drives.
nonisolated final class ScriptedClient: SourcesClient, LocalFolderAdding, @unchecked Sendable {
    private let lock = NSLock()
    private var _listings: [ScriptedListing] = []
    private var _orders: [FolderOrder] = []
    private var _counts: [ScriptedSummaries] = []
    private var _sourceRequests = 0
    private var _items: [SourceItem] = []
    private var _held: [CheckedContinuation<Void, Never>] = []
    private var _holdsSources = false
    private var listener: AsyncStream<SourcesUpdate>.Continuation?
    private var _failsAdding = false
    private var _failsUndo = false

    var listings: [ScriptedListing] { lock.withLock { _listings } }
    var orders: [FolderOrder] { lock.withLock { _orders } }
    var counts: [ScriptedSummaries] { lock.withLock { _counts } }
    var sourceRequests: Int { lock.withLock { _sourceRequests } }
    var items: [SourceItem] {
        get { lock.withLock { _items } }
        set { lock.withLock { _items = newValue } }
    }
    /// `sources()` waits for `release()`.
    var holdsSources: Bool {
        get { lock.withLock { _holdsSources } }
        set { lock.withLock { _holdsSources = newValue } }
    }
    var held: Int { lock.withLock { _held.count } }
    var failsAdding: Bool {
        get { lock.withLock { _failsAdding } }
        set { lock.withLock { _failsAdding = newValue } }
    }
    /// Unpinning throws, so that undoing a pin fails.
    var failsUndo: Bool {
        get { lock.withLock { _failsUndo } }
        set { lock.withLock { _failsUndo = newValue } }
    }

    func release() {
        let waiting = lock.withLock {
            defer { _held = [] }
            return _held
        }
        waiting.forEach { $0.resume() }
    }

    func send(_ update: SourcesUpdate) { _ = lock.withLock { listener }?.yield(update) }

    var capabilities: SourcesCapabilities { SourcesCapabilities(pin: true, chooseFolder: true) }

    func sources() async throws -> [SourceItem] {
        // The answer is what was true when the request arrived.
        let answer = lock.withLock {
            _sourceRequests += 1
            return _items
        }
        if holdsSources {
            await withCheckedContinuation { continuation in lock.withLock { _held.append(continuation) } }
        }
        return answer
    }

    func updates() -> AsyncStream<SourcesUpdate> {
        AsyncStream { continuation in lock.withLock { listener = continuation } }
    }

    func openFolder(_ folder: FolderRef, order: FolderOrder, showAll: Bool) -> any FolderListing {
        let listing = ScriptedListing(folder: folder)
        lock.withLock {
            _orders.append(order)
            _listings.append(listing)
        }
        return listing
    }

    func summarize(source: UInt64, paths: [String]) -> any FolderSummaries {
        let summaries = ScriptedSummaries(paths: paths)
        lock.withLock { _counts.append(summaries) }
        return summaries
    }

    func reconnect(source: UInt64) async throws {}
    func pinnedFolders() async throws -> [FolderRef] { [] }
    func setPinned(_ pinned: Bool, folder: FolderRef) async throws {
        if !pinned, failsUndo { throw Refused() }
    }
    func setInLibrary(_ included: Bool, folder: FolderRef) async throws {}
    func startScan(_ folder: FolderRef) async throws {}
    func cancelScan(source: UInt64) async throws {}
    func setWatched(_ watched: Bool, entries: [FolderEntry], in folder: FolderRef) async throws {}
    func addLocalFolder(_ url: URL) async throws {
        if failsAdding { throw Refused() }
    }
}

/// Time that only moves when a test says so.
nonisolated final class ManualClock: SourceClock, @unchecked Sendable {
    private let lock = NSLock()
    private var time: Duration = .zero
    private var sleepers: [UUID: (deadline: Duration, continuation: CheckedContinuation<Void, Error>)] = [:]
    private var cancelled: Set<UUID> = []

    /// How many are waiting for this long or less.
    func waiting(within duration: Duration) -> Int {
        lock.withLock { sleepers.values.filter { $0.deadline <= time + duration }.count }
    }

    func now() -> Duration { lock.withLock { time } }

    func sleep(for duration: Duration) async throws {
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let dead = lock.withLock {
                    if cancelled.contains(id) { return true }
                    sleepers[id] = (time + duration, continuation)
                    return false
                }
                if dead { continuation.resume(throwing: CancellationError()) }
            }
        } onCancel: {
            let sleeper = lock.withLock {
                cancelled.insert(id)
                return sleepers.removeValue(forKey: id)
            }
            sleeper?.continuation.resume(throwing: CancellationError())
        }
    }

    func advance(by duration: Duration) {
        let due = lock.withLock {
            time += duration
            let due = sleepers.filter { $0.value.deadline <= time }
            due.keys.forEach { sleepers.removeValue(forKey: $0) }
            return due.values.map(\.continuation)
        }
        due.forEach { $0.resume() }
    }
}

// MARK: - Data

nonisolated let testFolder = FolderRef(sourceId: 7, path: "media")

nonisolated func videoEntry(_ name: String, modified: Int64? = nil) -> FolderEntry {
    FolderEntry(
        name: name, path: "media/" + name, isFolder: false, category: .video, modifiedAtEpochSec: modified
    )
}

nonisolated func folderEntry(_ name: String) -> FolderEntry {
    FolderEntry(name: name, path: "media/" + name, isFolder: true)
}

nonisolated func listing(
    _ names: [String], complete: Bool = true, stale: Bool = false, problem: RefreshProblem? = nil,
    folders: [String] = []
) -> FolderSnapshot {
    FolderSnapshot(
        path: "media", entries: folders.map(folderEntry) + names.map { videoEntry($0) }, complete: complete,
        stale: stale, refreshProblem: problem
    )
}
