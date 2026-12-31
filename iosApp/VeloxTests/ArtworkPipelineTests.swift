import Foundation
import Testing
@testable import Velox

/// A clock that only moves when the test says so.
private final class ManualScheduler: ArtworkScheduler {
    private(set) var now: TimeInterval = 0
    private var timers: [Int: (due: TimeInterval, action: () -> Void)] = [:]
    private var next = 0
    /// Timers that have neither run nor been cancelled.
    var pending: Int { timers.count }

    func after(_ seconds: TimeInterval, _ action: @escaping () -> Void) -> () -> Void {
        next += 1
        let id = next
        timers[id] = (now + seconds, action)
        return { self.timers[id] = nil }
    }

    func advance(_ seconds: TimeInterval) {
        now += seconds
        for (id, timer) in timers.sorted(by: { $0.key < $1.key }) where timer.due <= now {
            timers[id] = nil
            timer.action()
        }
    }
}

private nonisolated final class FakeFetch: ArtworkFetch, @unchecked Sendable {
    let imageId: UInt64
    let width: UInt32
    private let lock = NSLock()
    private var waiting: CheckedContinuation<String, any Error>?
    private var result: Result<String, ArtworkError>?
    private var stopped = false

    init(imageId: UInt64, width: UInt32) {
        self.imageId = imageId
        self.width = width
    }

    var cancelled: Bool { lock.withLock { stopped } }

    func load() async throws -> String {
        try await withCheckedThrowingContinuation { continuation in
            let ready: Result<String, ArtworkError>? = lock.withLock {
                if result == nil { waiting = continuation }
                return result
            }
            if let ready { continuation.resume(with: ready.mapError { $0 }) }
        }
    }

    func cancel() {
        lock.withLock { stopped = true }
        answer(.failure(.cancelled))
    }

    func answer(_ answer: Result<String, ArtworkError>) {
        let continuation: CheckedContinuation<String, any Error>? = lock.withLock {
            guard result == nil else { return nil }
            result = answer
            defer { waiting = nil }
            return waiting
        }
        continuation?.resume(with: answer.mapError { $0 })
    }
}

private nonisolated final class FakeSource: ArtworkSource, @unchecked Sendable {
    private let lock = NSLock()
    private var made: [FakeFetch] = []

    var fetches: [FakeFetch] { lock.withLock { made } }

    func request(imageId: UInt64, minWidthPx: UInt32) -> any ArtworkFetch {
        let fetch = FakeFetch(imageId: imageId, width: minWidthPx)
        lock.withLock { made.append(fetch) }
        return fetch
    }
}

/// A decoder whose decodes finish when the test lets them.
private nonisolated final class FakeDecoder: @unchecked Sendable {
    private let lock = NSLock()
    private var held: [(path: String, resume: CheckedContinuation<Void, Never>)] = []
    private var holding = false
    private var order: [String] = []
    private var running = 0
    private var most = 0

    var started: [String] { lock.withLock { order } }
    var peak: Int { lock.withLock { most } }

    func hold() { lock.withLock { holding = true } }

    func release(_ path: String) {
        let found = lock.withLock {
            held.firstIndex { $0.path == path }.map { held.remove(at: $0) }
        }
        found?.resume.resume()
    }

    /// The data is "name:cost"; a name starting with "bad" does not decode.
    func decode(_ data: Data, _ width: Int) async -> ArtworkDecoded<String>? {
        let path = String(decoding: data, as: UTF8.self)
        let parts = path.split(separator: ":")
        lock.withLock {
            order.append(path)
            running += 1
            most = max(most, running)
        }
        await withCheckedContinuation { continuation in
            let wait = lock.withLock {
                if holding { held.append((path, continuation)) }
                return holding
            }
            if !wait { continuation.resume() }
        }
        lock.withLock { running -= 1 }
        if path.hasPrefix("bad") { return nil }
        return ArtworkDecoded(output: "\(parts[0])@\(width)", cost: Int(parts[1]) ?? 0)
    }
}

private final class Watcher {
    var states: [String] = []
    var token: ArtworkToken?

    func note(_ state: ArtworkState<String>) {
        switch state {
        case .ready(let output): states.append(output)
        case .failed(let error): states.append("\(error)")
        }
    }
}

private final class Bench {
    let source = FakeSource()
    let decoder = FakeDecoder()
    let clock = ManualScheduler()
    let pipeline: ArtworkPipeline<String>

    init(limit: Int = 1000) {
        let decoder = decoder
        pipeline = ArtworkPipeline(
            source: source,
            memoryLimit: limit,
            read: { $0 == "gone" ? nil : Data($0.utf8) },
            decode: { await decoder.decode($0, $1) },
            scheduler: clock
        )
    }

    func watch(_ id: UInt64, _ pixels: Double = 160) -> Watcher {
        let watcher = Watcher()
        watcher.token = pipeline.watch(ArtworkRequest(imageId: id, pixels: pixels), watcher.note)
        return watcher
    }

    var fetches: [FakeFetch] { source.fetches }

    /// Lets the pipeline's tasks run until `done`.
    func until(_ comment: Comment? = nil, _ done: () -> Bool, at location: SourceLocation = #_sourceLocation) async {
        let deadline = Date().addingTimeInterval(20)
        while !done() {
            if Date() > deadline {
                Issue.record(comment ?? "timed out", sourceLocation: location)
                return
            }
            try? await Task.sleep(for: .milliseconds(1))
        }
    }

    /// Gives work that should not happen the chance to happen.
    func idle() async {
        try? await Task.sleep(for: .milliseconds(30))
    }

    /// Watches, answers and waits until the picture is in memory.
    @discardableResult
    func load(_ id: UInt64, _ pixels: Double = 160, cost: Int = 10) async -> Watcher {
        let count = fetches.count
        let watcher = watch(id, pixels)
        #expect(fetches.count == count + 1)
        fetches.last?.answer(.success("p\(id):\(cost)"))
        await until { !watcher.states.isEmpty }
        return watcher
    }

    func has(_ id: UInt64, _ pixels: Double = 160) -> Bool {
        pipeline.cached(ArtworkRequest(imageId: id, pixels: pixels)) != nil
    }
}

@Suite("Artwork pipeline")
struct ArtworkPipelineTests {
    @Test func widthsRoundUpToAFewSteps() {
        #expect(ArtworkRequest.width(for: 1) == 160)
        #expect(ArtworkRequest.width(for: 160.2) == 160)
        #expect(ArtworkRequest.width(for: 161) == 240)
        #expect(ArtworkRequest.width(for: 330) == 480)
        #expect(ArtworkRequest.width(for: 2048) == 2560)
        #expect(ArtworkRequest.width(for: 9000) == 3840)
        // A wide picture cut to a tall frame is sized by the height.
        #expect(ArtworkRequest.pixels(frameWidth: 90, frameHeight: 90, aspect: 16 / 9, scale: 3) == 480)
    }

    @Test func theSameRequestIsShared() async {
        let bench = Bench()
        let first = bench.watch(1, 200)
        let second = bench.watch(1, 240)
        #expect(bench.fetches.count == 1)
        #expect(bench.fetches[0].width == 240)
        _ = bench.watch(1, 480)
        #expect(bench.fetches.count == 2)
        bench.fetches[0].answer(.success("a:10"))
        await bench.until { !second.states.isEmpty }
        #expect(first.states == ["a@240"])
        #expect(second.states == ["a@240"])
        #expect(bench.decoder.started == ["a:10"])
    }

    @Test func onlyTheLastWatcherLeavingCancels() async {
        let bench = Bench()
        let first = bench.watch(1)
        let second = bench.watch(1)
        first.token?.cancel()
        first.token?.cancel()
        #expect(!bench.fetches[0].cancelled)
        second.token?.cancel()
        #expect(bench.fetches[0].cancelled)
        await bench.idle()
        // Cancelled by us: not asked again, and nobody is told.
        #expect(bench.fetches.count == 1)
        #expect(first.states.isEmpty && second.states.isEmpty)
    }

    @Test func endingTheStreamCancels() async {
        let bench = Bench()
        let task = Task {
            for await _ in bench.pipeline.states(ArtworkRequest(imageId: 1, pixels: 160)) {}
        }
        await bench.until { bench.fetches.count == 1 }
        task.cancel()
        await bench.until("the fetch was not cancelled") { bench.fetches[0].cancelled }
    }

    @Test func threeDecodeAtOnceAndTheNewestGoesFirst() async {
        let bench = Bench()
        bench.decoder.hold()
        var watchers: [Watcher] = []
        for id in 1...6 {
            watchers.append(bench.watch(UInt64(id)))
            bench.fetches[id - 1].answer(.success("p\(id):10"))
            await bench.until { bench.decoder.started.count == min(id, 3) }
            await bench.idle()
        }
        #expect(bench.decoder.started == ["p1:10", "p2:10", "p3:10"])
        // One that nobody waits for any more is not decoded at all.
        watchers[4].token?.cancel()
        for path in ["p1:10", "p2:10", "p3:10"] {
            bench.decoder.release(path)
            await bench.idle()
        }
        #expect(bench.decoder.started == ["p1:10", "p2:10", "p3:10", "p6:10", "p4:10"])
        bench.decoder.release("p6:10")
        bench.decoder.release("p4:10")
        await bench.until { !watchers[3].states.isEmpty }
        #expect(bench.decoder.peak == 3)
        #expect(watchers[4].states.isEmpty)
    }

    @Test func leavingDuringADecodeKeepsTheResult() async {
        let bench = Bench()
        bench.decoder.hold()
        let first = bench.watch(1)
        bench.fetches[0].answer(.success("a:10"))
        await bench.until { bench.decoder.started.count == 1 }
        first.token?.cancel()
        // Asked for again while still being decoded: no second fetch.
        let second = bench.watch(1)
        #expect(bench.fetches.count == 1)
        second.token?.cancel()
        bench.decoder.release("a:10")
        await bench.until { bench.has(1) }
        #expect(first.states.isEmpty && second.states.isEmpty)
    }

    @Test func memoryIsCountedInBytesAndTheLeastRecentlyUsedGoes() async {
        let bench = Bench(limit: 100)
        await bench.load(1, cost: 40)
        await bench.load(2, cost: 40)
        #expect(bench.has(1))
        await bench.load(3, cost: 40)
        #expect(bench.has(1) && bench.has(3) && !bench.has(2))
        #expect(bench.pipeline.memoryUsed == 80)
        await bench.load(4, cost: 101)
        #expect(!bench.has(4))
        #expect(bench.pipeline.memoryUsed <= 100)
    }

    @Test func theBackgroundKeepsAQuarterAndAWarningNothing() async {
        let bench = Bench(limit: 100)
        for id in 1...5 { await bench.load(UInt64(id), cost: 10) }
        bench.pipeline.setForeground(false)
        #expect(bench.pipeline.memoryUsed == 20)
        #expect(bench.has(5) && bench.has(4) && !bench.has(3))
        await bench.load(6, cost: 10)
        #expect(bench.pipeline.memoryUsed == 20)
        bench.pipeline.setForeground(true)
        await bench.load(7, cost: 10)
        #expect(bench.pipeline.memoryUsed == 30)
        bench.pipeline.clearMemory()
        #expect(bench.pipeline.memoryUsed == 0 && !bench.has(7))
    }

    @Test func aSmallerCopyStandsInAndALargerOneServes() async {
        let bench = Bench()
        await bench.load(1, 160)
        let large = ArtworkRequest(imageId: 1, pixels: 640)
        #expect(bench.pipeline.cached(large) == nil)
        #expect(bench.pipeline.placeholder(large) == "p1@160")
        await bench.load(1, 640)
        #expect(bench.pipeline.cached(large) == "p1@640")
        #expect(bench.pipeline.cached(ArtworkRequest(imageId: 1, pixels: 320)) == "p1@640")
        #expect(bench.pipeline.cached(ArtworkRequest(imageId: 1, pixels: 160)) == "p1@160")
        // In memory: told at once, without a fetch.
        let count = bench.fetches.count
        #expect(bench.watch(1, 640).states == ["p1@640"])
        #expect(bench.fetches.count == count)
    }

    @Test(arguments: [ArtworkError.notAvailable, .broken])
    func aMissingPictureIsNotAskedForAgainForTenMinutes(error: ArtworkError) async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.failure(error))
        await bench.until { !watcher.states.isEmpty }
        #expect(watcher.states == ["\(error)"])
        bench.clock.advance(599)
        #expect(bench.watch(1, 640).states == ["\(error)"])
        #expect(bench.pipeline.refusal(1) == error)
        #expect(bench.fetches.count == 1)
        bench.clock.advance(1)
        #expect(bench.pipeline.refusal(1) == nil)
        _ = bench.watch(1)
        #expect(bench.fetches.count == 2)
    }

    @Test func dataThatDoesNotDecodeIsBroken() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.success("bad:10"))
        await bench.until { !watcher.states.isEmpty }
        #expect(watcher.states == ["broken"])
        #expect(bench.pipeline.refusal(1) == .broken)
    }

    @Test(arguments: [ArtworkError.unreachable, .storage])
    func aPassingFailureIsTriedAgainWhileWatched(error: ArtworkError) async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.failure(error))
        await bench.until { !watcher.states.isEmpty }
        #expect(bench.pipeline.refusal(1) == nil)
        // Joining late hears of the failure without another fetch.
        #expect(bench.watch(1).states == ["\(error)"])
        bench.clock.advance(29)
        #expect(bench.fetches.count == 1)
        bench.clock.advance(1)
        #expect(bench.fetches.count == 2)
        bench.fetches[1].answer(.failure(error))
        // Only once the next try is set up does moving the clock bring it.
        await bench.until { bench.clock.pending == 1 }
        #expect(watcher.states == ["\(error)"], "told once, not on every attempt")
        bench.clock.advance(30)
        #expect(bench.fetches.count == 3)
        bench.fetches[2].answer(.success("a:10"))
        await bench.until { watcher.states.count == 2 }
        #expect(watcher.states == ["\(error)", "a@160"])
    }

    @Test func nobodyWatchingMeansNoRetry() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.failure(.unreachable))
        await bench.until { !watcher.states.isEmpty }
        watcher.token?.cancel()
        bench.clock.advance(60)
        bench.pipeline.retryFailed()
        #expect(bench.fetches.count == 1)
    }

    @Test func retryFailedDoesNotWait() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        _ = bench.watch(2)
        bench.fetches[0].answer(.failure(.unreachable))
        await bench.until { !watcher.states.isEmpty }
        bench.pipeline.retryFailed()
        // Only the one that was waiting.
        #expect(bench.fetches.map(\.imageId) == [1, 2, 1])
        // The timer of the earlier failure is gone.
        bench.clock.advance(30)
        #expect(bench.fetches.count == 3)
    }

    @Test func aRequestTheCacheCleanupCancelledIsMadeAgainOnce() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.failure(.cancelled))
        await bench.until { bench.fetches.count == 2 }
        #expect(watcher.states.isEmpty)
        // Twice in a row: wait like a storage failure rather than spin.
        bench.fetches[1].answer(.failure(.cancelled))
        await bench.until { !watcher.states.isEmpty }
        await bench.idle()
        #expect(bench.fetches.count == 2)
        #expect(watcher.states == ["storage"])
        bench.clock.advance(30)
        #expect(bench.fetches.count == 3)
        bench.fetches[2].answer(.failure(.cancelled))
        await bench.until("asked again after the wait") { bench.fetches.count == 4 }
        bench.fetches[3].answer(.success("a:10"))
        await bench.until { watcher.states.last == "a@160" }
    }

    @Test func aFileDeletedBeforeItWasReadIsAskedForAgain() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.success("gone"))
        await bench.until { bench.fetches.count == 2 }
        bench.fetches[1].answer(.success("a:10"))
        await bench.until { !watcher.states.isEmpty }
        #expect(watcher.states == ["a@160"])
    }

    @Test func aClosedCoreStops() async {
        let bench = Bench()
        let watcher = bench.watch(1)
        bench.fetches[0].answer(.failure(.closed))
        await bench.until { !watcher.states.isEmpty }
        #expect(watcher.states == ["closed"])
        bench.clock.advance(60)
        bench.pipeline.retryFailed()
        #expect(bench.fetches.count == 1)
    }

    @Test func withoutACoreThereIsNoPicture() {
        let bench = Bench()
        bench.pipeline.source = nil
        #expect(bench.watch(1).states == ["notAvailable"])
        #expect(bench.pipeline.refusal(1) == nil)
    }

    @Test func aReadFileStaysReadableAfterItIsDeleted() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("artwork-\(UUID().uuidString)")
        try Data(repeating: 7, count: 100_000).write(to: url)
        let data = try #require(await ArtworkFile.read(url.path))
        try FileManager.default.removeItem(at: url)
        #expect(data.count == 100_000 && data.allSatisfy { $0 == 7 })
        #expect(await ArtworkFile.read(url.path) == nil)
    }
}
