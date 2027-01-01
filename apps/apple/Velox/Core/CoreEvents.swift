import Foundation
@preconcurrency import VeloxCoreBindings

/// Turns the core's callbacks into streams, one per subscriber.
///
/// A callback only files the value away, so it never waits for the main thread
/// or for a slow subscriber. What a subscriber has not read yet is merged:
/// the newest library revision, the newest state of each source, and the newest
/// scan progress of each source. The last state of a scan is never dropped.
/// Subscribe first, then read the current state: nothing is replayed.
nonisolated final class CoreEvents: FfiCoreListener, @unchecked Sendable {
    private let library = CoreChannel<UInt64> { pending, revision in
        pending = [max(pending.first ?? 0, revision)]
    }

    private let sources = CoreChannel<FfiSourceStatus> { pending, status in
        pending.removeAll { $0.sourceId == status.sourceId }
        pending.append(status)
    }

    private let scans = CoreChannel<FfiScanState> { pending, state in
        if let index = pending.lastIndex(where: { $0.sourceId == state.sourceId }),
           !pending[index].phase.isFinal {
            pending.remove(at: index)
        }
        pending.append(state)
    }

    /// The library changed; read what is on screen again.
    func libraryChanges() -> AsyncStream<UInt64> { library.subscribe() }

    func sourceChanges() -> AsyncStream<FfiSourceStatus> { sources.subscribe() }

    func scanChanges() -> AsyncStream<FfiScanState> { scans.subscribe() }

    /// Ends every stream once it has handed out what it holds. Streams asked
    /// for afterwards are already over.
    func finish() {
        library.finish()
        sources.finish()
        scans.finish()
    }

    var subscriberCount: Int { library.count + sources.count + scans.count }

    func onLibraryChanged(revision: UInt64) { library.publish(revision) }

    func onSourceChanged(status: FfiSourceStatus) { sources.publish(status) }

    func onScanChanged(state: FfiScanState) { scans.publish(state) }
}

extension FfiScanPhase {
    /// The scan is over.
    nonisolated var isFinal: Bool {
        switch self {
        case .completed, .failed, .cancelled: true
        case .queued, .listing, .identifying: false
        }
    }
}

/// One kind of change and everyone who wants it.
nonisolated private final class CoreChannel<Value>: @unchecked Sendable {
    typealias Merge = @Sendable (inout [Value], Value) -> Void

    private let lock = NSLock()
    private let merge: Merge
    private var mailboxes: [UUID: CoreMailbox<Value>] = [:]
    private var finished = false

    init(merge: @escaping Merge) {
        self.merge = merge
    }

    var count: Int { lock.withLock { mailboxes.count } }

    func subscribe() -> AsyncStream<Value> {
        let id = UUID()
        let mailbox = CoreMailbox<Value>(merge: merge)
        let over = lock.withLock {
            if !finished { mailboxes[id] = mailbox }
            return finished
        }
        if over { mailbox.finish(discarding: false) }
        // The stream owns the subscription: cancelling or releasing it ends it.
        let subscription = CoreSubscription(mailbox: mailbox) { [weak self] in
            self?.remove(id)
        }
        return AsyncStream(
            unfolding: { await subscription.mailbox.next()?.value },
            onCancel: { [weak self] in
                mailbox.finish(discarding: true)
                self?.remove(id)
            }
        )
    }

    func publish(_ value: Value) {
        let targets = lock.withLock { Array(mailboxes.values) }
        for mailbox in targets {
            mailbox.push(value)
        }
    }

    func finish() {
        let targets = lock.withLock {
            finished = true
            defer { mailboxes = [:] }
            return Array(mailboxes.values)
        }
        for mailbox in targets {
            mailbox.finish(discarding: false)
        }
    }

    private func remove(_ id: UUID) {
        lock.withLock { mailboxes[id] = nil }
    }
}

nonisolated private final class CoreSubscription<Value>: Sendable {
    let mailbox: CoreMailbox<Value>
    private let onRelease: @Sendable () -> Void

    init(mailbox: CoreMailbox<Value>, onRelease: @escaping @Sendable () -> Void) {
        self.mailbox = mailbox
        self.onRelease = onRelease
    }

    deinit { onRelease() }
}

/// The generated records are plain values that are not declared `Sendable`.
nonisolated private struct Delivery<Value>: @unchecked Sendable {
    let value: Value
}

/// What one subscriber has not read yet.
nonisolated private final class CoreMailbox<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private let merge: CoreChannel<Value>.Merge
    private var pending: [Value] = []
    private var waiters: [CheckedContinuation<Delivery<Value>?, Never>] = []
    private var finished = false

    init(merge: @escaping CoreChannel<Value>.Merge) {
        self.merge = merge
    }

    func push(_ value: Value) {
        lock.lock()
        if finished {
            lock.unlock()
        } else if waiters.isEmpty {
            merge(&pending, value)
            lock.unlock()
        } else {
            let waiter = waiters.removeFirst()
            lock.unlock()
            waiter.resume(returning: Delivery(value: value))
        }
    }

    func next() async -> Delivery<Value>? {
        await withCheckedContinuation { continuation in
            lock.lock()
            if !pending.isEmpty {
                let value = pending.removeFirst()
                lock.unlock()
                continuation.resume(returning: Delivery(value: value))
            } else if finished {
                lock.unlock()
                continuation.resume(returning: nil)
            } else {
                waiters.append(continuation)
                lock.unlock()
            }
        }
    }

    func finish(discarding: Bool) {
        lock.lock()
        finished = true
        if discarding { pending = [] }
        let waiting = waiters
        waiters = []
        lock.unlock()
        for waiter in waiting {
            waiter.resume(returning: nil)
        }
    }
}
