import Synchronization

/// Hands pictures from the thread that decodes them to the main thread. Only
/// the newest waits, and one begun for an earlier film or drag is refused:
/// episodes of one list share their `openId`.
public nonisolated final class PreviewMailbox<Picture: Sendable>: Sendable {
    public struct Delivery: Sendable {
        public let openId: UInt64
        public let generation: UInt64
        public let picture: Picture
    }

    private struct State {
        var generation: UInt64 = 0
        var waiting: Delivery?
    }

    private let state = Mutex(State())

    public init() {}

    /// Read this before decoding, and pass it to `put`.
    public var generation: UInt64 {
        state.withLock { $0.generation }
    }

    /// Everything begun until now is out of date.
    public func advance() {
        state.withLock {
            $0.generation += 1
            $0.waiting = nil
        }
    }

    /// True when the caller has to schedule a `take` on the main thread.
    public func put(_ picture: Picture, openId: UInt64, generation: UInt64) -> Bool {
        state.withLock {
            guard generation == $0.generation else { return false }
            let idle = $0.waiting == nil
            $0.waiting = Delivery(openId: openId, generation: generation, picture: picture)
            return idle
        }
    }

    public func take() -> Delivery? {
        state.withLock {
            defer { $0.waiting = nil }
            return $0.waiting
        }
    }
}

/// A picture and the time of its frame, which never part.
public struct PreviewFrame<Image: Sendable>: Sendable {
    public let image: Image
    public let timeMs: UInt64

    public init(image: Image, timeMs: UInt64) {
        self.image = image
        self.timeMs = timeMs
    }
}

/// The picture the seek bar shows. The last one stays until the next arrives.
public struct PreviewShelf<Picture: Sendable> {
    /// What is being played.
    public struct Film: Equatable, Sendable {
        public let openId: UInt64
        public let itemKey: String?

        public init(openId: UInt64, itemKey: String?) {
            self.openId = openId
            self.itemKey = itemKey
        }
    }

    public private(set) var picture: Picture?
    public private(set) var film: Film?
    public let mailbox = PreviewMailbox<Picture>()

    public init() {}

    /// Call with every state of the player; nil once it has stopped.
    public mutating func follow(_ next: Film?) {
        guard next != film else { return }
        film = next
        clear()
    }

    /// A new drag starts with the time alone.
    public mutating func clear() {
        picture = nil
        mailbox.advance()
    }

    /// Takes what waits in the mailbox. False when there was nothing to show.
    @discardableResult
    public mutating func receive() -> Bool {
        guard let delivery = mailbox.take(), delivery.openId == film?.openId,
              delivery.generation == mailbox.generation else { return false }
        picture = delivery.picture
        return true
    }
}

/// When pictures are fetched before anyone asks for them.
public enum PreviewRules {
    public static func fetchesAhead(local: Bool, metered: Bool, lowPower: Bool, hot: Bool) -> Bool {
        (local || !metered) && !lowPower && !hot
    }
}

/// The newest of what is asked for, so that one request at a time waits.
public nonisolated final class LatestValue<Value: Sendable>: Sendable {
    private let waiting = Mutex<Value?>(nil)

    public init() {}

    /// True when nothing was waiting: the caller arranges for a `take`.
    public func put(_ value: Value) -> Bool {
        waiting.withLock {
            let empty = $0 == nil
            $0 = value
            return empty
        }
    }

    public func take() -> Value? {
        waiting.withLock {
            defer { $0 = nil }
            return $0
        }
    }
}
