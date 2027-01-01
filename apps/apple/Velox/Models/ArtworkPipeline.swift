import Foundation

// Fetches, decodes and keeps pictures. Everything here runs on the main actor
// except the reading and decoding it is given, so that a picture already in
// memory can be had while a view is being drawn.

/// A decoded picture and the memory it takes.
nonisolated struct ArtworkDecoded<Output: Sendable>: Sendable {
    let output: Output
    let cost: Int
}

/// What a watcher of a picture is told.
nonisolated enum ArtworkState<Output: Sendable>: Sendable {
    case ready(Output)
    /// Not to be had now. After `unreachable` and `storage` it is tried again
    /// for as long as somebody watches.
    case failed(ArtworkError)
}

/// The time source, so that tests do not have to wait.
protocol ArtworkScheduler {
    var now: TimeInterval { get }
    /// Runs `action` after `seconds`, unless the returned closure is called first.
    func after(_ seconds: TimeInterval, _ action: @escaping () -> Void) -> () -> Void
}

struct ArtworkSystemScheduler: ArtworkScheduler {
    var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    func after(_ seconds: TimeInterval, _ action: @escaping () -> Void) -> () -> Void {
        let task = Task {
            try? await Task.sleep(for: .seconds(seconds))
            if !Task.isCancelled { action() }
        }
        return { task.cancel() }
    }
}

/// Stops one watcher. The last one to stop cancels the work.
struct ArtworkToken {
    fileprivate let stop: () -> Void
    func cancel() { stop() }
}

final class ArtworkPipeline<Output: Sendable> {
    typealias Decode = @Sendable (Data, Int) async -> ArtworkDecoded<Output>?
    typealias Read = @Sendable (String) async -> Data?

    static var maxDecodes: Int { 3 }
    static var retryDelay: TimeInterval { 30 }
    /// How long a picture that does not exist or is damaged is not asked for again.
    static var refusalTime: TimeInterval { 600 }

    private final class Job {
        let request: ArtworkRequest
        var watchers: [Int: (ArtworkState<Output>) -> Void] = [:]
        var fetch: (any ArtworkFetch)?
        var task: Task<Void, Never>?
        var stopTimer: (() -> Void)?
        var data: Data?
        var decoding = false
        var askedAgain = false
        /// The last failure, kept while waiting to try again.
        var failure: ArtworkError?
        /// Tells answers of an earlier attempt apart.
        var attempt = 0

        init(_ request: ArtworkRequest) { self.request = request }
    }

    private struct Entry {
        let output: Output
        let cost: Int
        var used: Int
    }

    var source: (any ArtworkSource)?
    private let memoryLimit: Int
    private let read: Read
    private let decode: Decode
    private let scheduler: any ArtworkScheduler

    private var jobs: [ArtworkRequest: Job] = [:]
    /// Jobs with data waiting for a decoder. The newest is taken first: what was
    /// asked for last is what is on screen now.
    private var queue: [Job] = []
    private(set) var runningDecodes = 0
    private var nextWatcher = 0

    private var entries: [ArtworkRequest: Entry] = [:]
    private(set) var memoryUsed = 0
    private var limit: Int
    private var clock = 0
    private var refused: [UInt64: (error: ArtworkError, until: TimeInterval)] = [:]

    init(
        source: (any ArtworkSource)? = nil,
        memoryLimit: Int,
        read: @escaping Read = { await ArtworkFile.read($0) },
        decode: @escaping Decode,
        scheduler: any ArtworkScheduler = ArtworkSystemScheduler()
    ) {
        self.source = source
        self.memoryLimit = memoryLimit
        limit = memoryLimit
        self.read = read
        self.decode = decode
        self.scheduler = scheduler
    }

    // MARK: Memory

    /// The picture at the asked width or, failing that, the next larger one.
    func cached(_ request: ArtworkRequest) -> Output? {
        for width in ArtworkRequest.widths where width >= request.width {
            if let output = use(ArtworkRequest(imageId: request.imageId, pixels: Double(width))) {
                return output
            }
        }
        return nil
    }

    /// The largest smaller picture, to show until the asked one is there.
    func placeholder(_ request: ArtworkRequest) -> Output? {
        for width in ArtworkRequest.widths.reversed() where width < request.width {
            if let output = use(ArtworkRequest(imageId: request.imageId, pixels: Double(width))) {
                return output
            }
        }
        return nil
    }

    private func use(_ request: ArtworkRequest) -> Output? {
        guard entries[request] != nil else { return nil }
        clock += 1
        entries[request]?.used = clock
        return entries[request]?.output
    }

    private func store(_ decoded: ArtworkDecoded<Output>, for request: ArtworkRequest) {
        if let old = entries.removeValue(forKey: request) { memoryUsed -= old.cost }
        clock += 1
        entries[request] = Entry(output: decoded.output, cost: decoded.cost, used: clock)
        memoryUsed += decoded.cost
        evict(to: limit)
    }

    private func evict(to bytes: Int) {
        while memoryUsed > bytes, let oldest = entries.min(by: { $0.value.used < $1.value.used }) {
            entries.removeValue(forKey: oldest.key)
            memoryUsed -= oldest.value.cost
        }
    }

    func clearMemory() {
        entries.removeAll()
        memoryUsed = 0
    }

    /// In the background only a quarter is kept.
    func setForeground(_ foreground: Bool) {
        limit = foreground ? memoryLimit : memoryLimit / 4
        evict(to: limit)
    }

    // MARK: Watching

    /// Why the image is not being asked for at the moment.
    func refusal(_ imageId: UInt64) -> ArtworkError? {
        guard let entry = refused[imageId] else { return nil }
        if scheduler.now < entry.until { return entry.error }
        refused.removeValue(forKey: imageId)
        return nil
    }

    /// Calls `changed` with what there is now and with whatever comes later.
    func watch(_ request: ArtworkRequest, _ changed: @escaping (ArtworkState<Output>) -> Void) -> ArtworkToken {
        if let output = cached(request) {
            changed(.ready(output))
            return ArtworkToken {}
        }
        if source == nil {
            changed(.failed(.notAvailable))
            return ArtworkToken {}
        }
        if let error = refusal(request.imageId) {
            changed(.failed(error))
            return ArtworkToken {}
        }
        nextWatcher += 1
        let id = nextWatcher
        if let job = jobs[request] {
            job.watchers[id] = changed
            if let failure = job.failure { changed(.failed(failure)) }
        } else {
            let job = Job(request)
            job.watchers[id] = changed
            jobs[request] = job
            fetch(job)
        }
        return ArtworkToken { [weak self] in self?.leave(request, id) }
    }

    /// The states of one picture; ending the iteration stops watching.
    func states(_ request: ArtworkRequest) -> AsyncStream<ArtworkState<Output>> {
        let (stream, continuation) = AsyncStream.makeStream(of: ArtworkState<Output>.self)
        let token = watch(request) { state in
            continuation.yield(state)
            switch state {
            case .ready, .failed(.notAvailable), .failed(.broken), .failed(.closed):
                continuation.finish()
            case .failed:
                break
            }
        }
        continuation.onTermination = { _ in
            Task { @MainActor in token.cancel() }
        }
        return stream
    }

    /// Tries everything that is waiting at once, for when a source is back.
    func retryFailed() {
        for job in jobs.values where job.stopTimer != nil {
            fetch(job)
        }
    }

    private func leave(_ request: ArtworkRequest, _ watcher: Int) {
        guard let job = jobs[request], job.watchers.removeValue(forKey: watcher) != nil,
              job.watchers.isEmpty else { return }
        // A decode cannot be stopped; its result is kept when it arrives.
        if job.decoding { return }
        job.fetch?.cancel()
        job.task?.cancel()
        job.stopTimer?()
        queue.removeAll { $0 === job }
        jobs.removeValue(forKey: request)
    }

    // MARK: Work

    private func fetch(_ job: Job) {
        guard let source else { return finish(job, .failed(.notAvailable)) }
        job.stopTimer?()
        job.stopTimer = nil
        job.attempt += 1
        let attempt = job.attempt
        let fetch = source.request(imageId: job.request.imageId, minWidthPx: UInt32(job.request.width))
        job.fetch = fetch
        let read = read
        job.task = Task { [weak self] in
            let answer: Result<Data?, ArtworkError>
            do {
                answer = .success(await read(try await fetch.load()))
            } catch {
                answer = .failure(error as? ArtworkError ?? .storage)
            }
            self?.fetched(job, attempt, answer)
        }
    }

    private func fetched(_ job: Job, _ attempt: Int, _ answer: Result<Data?, ArtworkError>) {
        // Cancelled by us, or an older attempt.
        guard jobs[job.request] === job, job.attempt == attempt else { return }
        switch answer {
        case .success(let data?):
            job.data = data
            queue.append(job)
            decodeNext()
        case .success(nil), .failure(.cancelled):
            // The cache was cleared under the request: ask once more.
            if job.askedAgain {
                retryLater(job, .storage)
            } else {
                job.askedAgain = true
                fetch(job)
            }
        case .failure(.notAvailable):
            refuse(job, .notAvailable)
        case .failure(.broken):
            refuse(job, .broken)
        case .failure(.unreachable):
            retryLater(job, .unreachable)
        case .failure(.storage):
            retryLater(job, .storage)
        case .failure(.closed):
            finish(job, .failed(.closed))
        }
    }

    private func decodeNext() {
        while runningDecodes < Self.maxDecodes, let job = queue.popLast() {
            guard let data = job.data else { continue }
            job.data = nil
            job.decoding = true
            runningDecodes += 1
            let decode = decode
            let width = job.request.width
            Task {
                let decoded = await decode(data, width)
                runningDecodes -= 1
                job.decoding = false
                if let decoded {
                    store(decoded, for: job.request)
                    finish(job, .ready(decoded.output))
                } else {
                    refuse(job, .broken)
                }
                decodeNext()
            }
        }
    }

    private func refuse(_ job: Job, _ error: ArtworkError) {
        refused[job.request.imageId] = (error, scheduler.now + Self.refusalTime)
        finish(job, .failed(error))
    }

    private func retryLater(_ job: Job, _ error: ArtworkError) {
        let changed = job.failure != error
        job.failure = error
        job.stopTimer = scheduler.after(Self.retryDelay) { [weak self, weak job] in
            guard let self, let job, self.jobs[job.request] === job else { return }
            job.askedAgain = false
            self.fetch(job)
        }
        if changed { tell(job, .failed(error)) }
    }

    private func finish(_ job: Job, _ state: ArtworkState<Output>) {
        jobs.removeValue(forKey: job.request)
        tell(job, state)
    }

    private func tell(_ job: Job, _ state: ArtworkState<Output>) {
        for (_, changed) in job.watchers.sorted(by: { $0.key < $1.key }) {
            changed(state)
        }
    }
}

nonisolated enum ArtworkFile {
    /// Mapped, so the content stays readable if the cache deletes the file while
    /// it waits for a decoder.
    static func read(_ path: String) async -> Data? {
        await Task.detached(priority: .userInitiated) {
            try? Data(contentsOf: URL(fileURLWithPath: path), options: .alwaysMapped)
        }.value
    }
}
