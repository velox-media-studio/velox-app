// The rules of the A-B loop and of stepping frames, with neither mpv nor the core.
import Foundation

/// The two points of a loop, in milliseconds.
public struct ABLoop: Equatable, Sendable {
    public var start: UInt64?
    public var end: UInt64?

    public init(start: UInt64? = nil, end: UInt64? = nil) {
        self.start = start
        self.end = end
    }

    public var isEmpty: Bool { start == nil && end == nil }
}

/// What the user pressed.
public enum LoopPress: Sendable, Equatable {
    case a, b, clear
    /// One key for all three: set A, then B, then clear.
    case cycle
}

/// One call to the core.
public enum LoopCall: Equatable, Sendable {
    case start(UInt64)
    case end(UInt64)
    case clear
}

public enum LoopOutcome: Equatable, Sendable {
    case setA(UInt64)
    case looping
    case cleared
    /// B cannot be put after A.
    case tooClose
    /// Nothing is loaded, or the file cannot be sought in.
    case unavailable
}

public enum LoopRules {
    /// The shortest loop made by setting B.
    static let shortest: UInt64 = 1000

    /// The loop after `press` at `position`, and what to say about it.
    public static func press(
        _ press: LoopPress, at position: UInt64, loop: ABLoop, durationMs: UInt64
    ) -> (loop: ABLoop, outcome: LoopOutcome) {
        let position = min(position, durationMs)
        switch press {
        case .a:
            let end = loop.end.flatMap { $0 > position ? $0 : nil }
            return (ABLoop(start: position, end: end), end == nil ? .setA(position) : .looping)
        case .b:
            var start = loop.start ?? 0
            var end = position
            if end < start { (start, end) = (end, start) }
            if end - start < shortest { end = min(start + shortest, durationMs) }
            guard end > start else { return (loop, .tooClose) }
            return (ABLoop(start: start, end: end), .looping)
        case .clear:
            return (ABLoop(), .cleared)
        case .cycle:
            let next: LoopPress = loop.start == nil ? .a : loop.end == nil ? .b : .clear
            return self.press(next, at: position, loop: loop, durationMs: durationMs)
        }
    }

    /// The calls that turn `old` into `new`, in an order the core accepts: it
    /// refuses an A that is not before B, and a B without an A.
    public static func calls(from old: ABLoop, to new: ABLoop) -> [LoopCall] {
        guard old != new else { return [] }
        guard let start = new.start else { return [.clear] }
        var calls: [LoopCall] = []
        var current = old
        // A point cannot be taken away alone, and A cannot pass the old B.
        if let oldEnd = current.end, new.end == nil || start >= oldEnd {
            calls.append(.clear)
            current = ABLoop()
        }
        if current.start != start { calls.append(.start(start)) }
        if let end = new.end, current.end != end { calls.append(.end(end)) }
        return calls
    }
}

/// Holding a step button repeats it faster than the player can step, above all
/// backwards. One step is on its way at a time and the others are dropped, so
/// nothing is left to run when the finger lifts.
public struct FramePacer: Sendable {
    static let patience = 0.3
    private var sent: (position: UInt64, time: Double)?

    public init() {}

    /// Whether to send a step now: the last one has moved the position, or has
    /// had long enough.
    public mutating func allows(position: UInt64, now: Double) -> Bool {
        if let sent, sent.position == position, now - sent.time < Self.patience { return false }
        sent = (position, now)
        return true
    }
}

/// Where the two tags of the loop sit on the progress bar.
public enum LoopTags {
    public static let width = 18.0
    static let gap = 2.0

    /// The centres of the tags for points at `a` and `b` on a bar this wide:
    /// pushed apart when close, and kept inside the bar.
    public static func centres(a: Double, b: Double?, barWidth: Double) -> (a: Double, b: Double?) {
        let low = width / 2
        let high = max(barWidth - width / 2, low)
        guard let b else { return (min(max(a, low), high), nil) }
        let apart = width + gap
        var left = a
        var right = b
        if right - left < apart {
            let middle = (a + b) / 2
            left = middle - apart / 2
            right = middle + apart / 2
        }
        if left < low {
            left = low
            right = max(right, left + apart)
        }
        if right > high {
            right = high
            left = min(left, right - apart)
        }
        return (left, right)
    }
}
