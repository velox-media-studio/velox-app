import Foundation

/// What matters about a network path: a source may be reachable differently
/// when any of these changes.
nonisolated struct NetworkSignature: Equatable, Sendable {
    var reachable: Bool
    var interfaces: Set<String>
    var cellular: Bool
}

/// Reports real changes only, and one for everything within `delay`. The first
/// signature is where things stand, not a change.
nonisolated final class NetworkChangeFilter: @unchecked Sendable {
    private let delay: TimeInterval
    private let queue: DispatchQueue
    private let onChange: @Sendable () -> Void

    // Only touched on `queue`.
    private var reported: NetworkSignature?
    private var latest: NetworkSignature?
    private var scheduled = false

    init(delay: TimeInterval = 1, queue: DispatchQueue, onChange: @escaping @Sendable () -> Void) {
        self.delay = delay
        self.queue = queue
        self.onChange = onChange
    }

    func observe(_ signature: NetworkSignature) {
        queue.async { [self] in
            latest = signature
            guard reported != nil else {
                reported = signature
                return
            }
            guard !scheduled, signature != reported else { return }
            scheduled = true
            queue.asyncAfter(deadline: .now() + delay) { [self] in
                scheduled = false
                guard latest != reported else { return }
                reported = latest
                onChange()
            }
        }
    }
}
