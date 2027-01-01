// Work of the core that can be stopped. Cancelling a Swift task does not stop
// it, so every `cancel()` here is passed on.
import Foundation
@preconcurrency import VeloxCoreBindings

/// A cursor of the core, made on the first `next` because the core may still be
/// opening. Cancelling or releasing it lets the core's cursor go.
nonisolated final class CoreCursor<Handle: AnyObject>: @unchecked Sendable {
    private let lock = NSLock()
    private let make: @Sendable () async throws -> Handle
    private let stop: @Sendable (Handle) -> Void
    private var handle: Handle?
    private var cancelled = false

    init(
        make: @escaping @Sendable () async throws -> Handle,
        stop: @escaping @Sendable (Handle) -> Void
    ) {
        self.make = make
        self.stop = stop
    }

    /// The next value, or nil when there are no more or after `cancel()`.
    func next<Value>(_ read: (Handle) async throws -> Value?) async throws -> Value? {
        try await coreCall {
            guard let handle = try await opened() else { return nil }
            return try await withTaskCancellationHandler {
                try await read(handle)
            } onCancel: {
                cancel()
            }
        }
    }

    func cancel() {
        let open = lock.withLock {
            cancelled = true
            defer { handle = nil }
            return handle
        }
        open.map(stop)
    }

    private func opened() async throws -> Handle? {
        let (current, over) = lock.withLock { (handle, cancelled) }
        if over { return nil }
        if let current { return current }
        let made = try await make()
        let kept: Handle? = lock.withLock {
            if cancelled { return nil }
            if handle == nil { handle = made }
            return handle
        }
        if kept == nil { stop(made) }
        return kept
    }

    deinit {
        handle.map(stop)
    }
}

nonisolated struct CoreFolderListing: FolderListing {
    let cursor: CoreCursor<FfiFolderCursor>

    init(_ make: @escaping @Sendable () async throws -> FfiFolderCursor) {
        cursor = CoreCursor(make: make, stop: { $0.cancel() })
    }

    func next() async throws -> FolderSnapshot? {
        try await cursor.next { try await $0.next().map(FolderSnapshot.init) }
    }

    func cancel() { cursor.cancel() }
}

nonisolated struct CoreFolderSummaries: FolderSummaries {
    let cursor: CoreCursor<FfiSummaryCursor>

    init(_ make: @escaping @Sendable () async throws -> FfiSummaryCursor) {
        cursor = CoreCursor(make: make, stop: { $0.cancel() })
    }

    func next() async throws -> FolderSummary? {
        try await cursor.next { try await $0.next().map(FolderSummary.init) }
    }

    func cancel() { cursor.cancel() }
}

/// One call that starts at once and takes the core's cancel handle.
nonisolated final class CoreOperation<Value: Sendable>: SetupOperation {
    private let handle: FfiCancel
    private let task: Task<Value, any Error>

    init(_ work: @escaping @Sendable (FfiCancel) async throws -> Value) {
        let handle = FfiCancel()
        self.handle = handle
        task = Task.detached { try await coreCall { try await work(handle) } }
    }

    func result() async throws -> Value {
        let answer = await withTaskCancellationHandler {
            await task.result
        } onCancel: {
            cancel()
        }
        if handle.isCancelled() { throw SourceError.cancelled }
        return try answer.get()
    }

    func cancel() {
        handle.cancel()
    }
}
