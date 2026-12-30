import Foundation
@preconcurrency import VeloxCoreBindings

/// An open core and the objects obtained from it.
nonisolated struct CoreServices: @unchecked Sendable {
    let core: FfiCore
    let sources: FfiSources
    let library: FfiLibrary

    init(core: FfiCore) {
        self.core = core
        sources = core.sources()
        library = core.library()
    }
}

/// The host's core, readable from any thread. The main actor may be busy when
/// the player or the quitting app needs it.
nonisolated final class CoreGate: @unchecked Sendable {
    private let condition = NSCondition()
    private var services: CoreServices?
    private var settled = false
    private var closed = false

    var isClosed: Bool {
        condition.lock()
        defer { condition.unlock() }
        return closed
    }

    var current: CoreServices? {
        condition.lock()
        defer { condition.unlock() }
        return services
    }

    /// A new attempt to open has started.
    func begin() {
        condition.lock()
        defer { condition.unlock() }
        settled = false
    }

    /// Stores the result of an attempt. False when the gate has been closed,
    /// and the caller then has to shut the new core down.
    func settle(_ result: CoreServices?) -> Bool {
        condition.lock()
        defer { condition.unlock() }
        if closed { return false }
        services = result
        settled = true
        condition.broadcast()
        return true
    }

    /// Closes for good and hands back the core to shut down.
    func close() -> CoreServices? {
        condition.lock()
        defer { condition.unlock() }
        closed = true
        defer { services = nil }
        condition.broadcast()
        return services
    }

    /// Blocks while the core is still opening, at most `timeout` seconds.
    /// Never call it on the main thread.
    func wait(upTo timeout: TimeInterval) -> CoreServices? {
        let deadline = Date().addingTimeInterval(timeout)
        condition.lock()
        defer { condition.unlock() }
        while !settled, !closed, condition.wait(until: deadline) {}
        return services
    }
}
