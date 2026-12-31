import Foundation

/// What the fingers on the picture mean. It knows nothing about UIKit: it is
/// given touches and the time, and answers with what to do.
public struct PlayerGestureMachine: Sendable {
    public struct Point: Equatable, Sendable {
        public var x: Double
        public var y: Double

        public init(x: Double, y: Double) {
            self.x = x
            self.y = y
        }
    }

    /// The page as it is when a touch arrives.
    public struct Context: Equatable, Sendable {
        public var width: Double
        public var height: Double
        public var durationMs: UInt64
        public var positionMs: UInt64
        public var rate: Double
        public var controlsVisible: Bool
        public var locked: Bool

        public init(
            width: Double, height: Double, durationMs: UInt64, positionMs: UInt64, rate: Double,
            controlsVisible: Bool, locked: Bool
        ) {
            self.width = width
            self.height = height
            self.durationMs = durationMs
            self.positionMs = positionMs
            self.rate = rate
            self.controlsVisible = controlsVisible
            self.locked = locked
        }
    }

    public enum Action: Equatable, Sendable {
        case showControls
        case hideControls
        case togglePlayPause
        /// Jump by `seconds`; `total` is what the taps in a row add up to.
        case skip(seconds: Int, total: Int)
        case holdBegan(rate: Double)
        /// `restore` is the rate from before the hold.
        case holdEnded(restore: Double)
        case seekMoved(targetMs: UInt64, offsetMs: Int64)
        case seekEnded(targetMs: UInt64)
        case seekCancelled
        case brightnessBegan
        /// How far from the value at the start, where 1 is the whole range.
        case brightness(delta: Double)
        case volumeBegan
        case volume(delta: Double)
        /// A tap while locked: only the unlock button comes up.
        case revealUnlock
        /// Two fingers spread apart or drawn together.
        case pinch(PictureFit)
    }

    public static let slop = 9.0
    public static let edge = 20.0
    public static let holdDelay = 0.45
    /// How long after a tap a second one still makes a double tap, and how long
    /// visible controls wait before a single tap hides them.
    public static let doubleTapWindow = 0.25
    /// Further taps on the same side within this keep adding.
    public static let chainWindow = 0.6
    public static let skipSeconds = 10
    public static let sideShare = 0.36

    private enum Zone: Equatable { case back, middle, forward }

    private enum Drag: Equatable {
        case undecided
        case seek(targetMs: UInt64)
        case brightness
        case volume
        case ignored
    }

    private struct Touch {
        var start: Point
        var startTime: TimeInterval
        var context: Context
        var drag = Drag.undecided
        var holding = false
    }

    private var touch: Touch?
    /// The distance between two fingers when the second came down.
    private var pinchStart: Double?
    private var lastTap: (time: TimeInterval, zone: Zone)?
    private var chain: (time: TimeInterval, zone: Zone, total: Int)?
    private var hideAt: TimeInterval?

    public init() {}

    /// When `tick` next has something to do.
    public var nextDeadline: TimeInterval? {
        var deadlines: [TimeInterval] = []
        if let hideAt { deadlines.append(hideAt) }
        if let touch, canHold(touch) { deadlines.append(touch.startTime + Self.holdDelay) }
        return deadlines.min()
    }

    private func canHold(_ touch: Touch) -> Bool {
        touch.drag == .undecided && !touch.holding && !touch.context.locked && touch.context.durationMs > 0
    }

    public mutating func down(_ point: Point, at time: TimeInterval, context: Context) -> [Action] {
        // A second finger ends what the first one was doing.
        if touch != nil {
            let actions = cancel()
            touch = Touch(start: point, startTime: time, context: context, drag: .ignored)
            return actions
        }
        if let lastTap, time - lastTap.time <= Self.doubleTapWindow { hideAt = nil }
        touch = Touch(start: point, startTime: time, context: context)
        return []
    }

    public mutating func move(_ point: Point, at time: TimeInterval) -> [Action] {
        guard var touch, !touch.holding else { return [] }
        let dx = point.x - touch.start.x
        let dy = point.y - touch.start.y
        var actions: [Action] = []
        if touch.drag == .undecided {
            guard (dx * dx + dy * dy).squareRoot() > Self.slop else { return [] }
            lastTap = nil
            chain = nil
            let context = touch.context
            let start = touch.start
            let nearEdge = start.x < Self.edge || start.y < Self.edge
                || start.x > context.width - Self.edge || start.y > context.height - Self.edge
            if context.locked || nearEdge || context.width <= 0 || context.height <= 0 {
                touch.drag = .ignored
            } else if abs(dx) > abs(dy) {
                touch.drag = context.durationMs > 0 ? .seek(targetMs: context.positionMs) : .ignored
            } else if start.x < context.width / 2 {
                touch.drag = .brightness
                actions.append(.brightnessBegan)
            } else {
                touch.drag = .volume
                actions.append(.volumeBegan)
            }
        }
        switch touch.drag {
        case .seek:
            let target = Self.seekTarget(dx: dx, context: touch.context)
            touch.drag = .seek(targetMs: target)
            let offset = Int64(clamping: target) - Int64(clamping: touch.context.positionMs)
            actions.append(.seekMoved(targetMs: target, offsetMs: offset))
        case .brightness:
            actions.append(.brightness(delta: Self.verticalDelta(dy: dy, height: touch.context.height)))
        case .volume:
            actions.append(.volume(delta: Self.verticalDelta(dy: dy, height: touch.context.height)))
        case .undecided, .ignored:
            break
        }
        self.touch = touch
        return actions
    }

    public mutating func up(_ point: Point, at time: TimeInterval) -> [Action] {
        guard let touch else { return [] }
        self.touch = nil
        if touch.holding { return [.holdEnded(restore: touch.context.rate)] }
        switch touch.drag {
        case .seek(let target): return [.seekEnded(targetMs: target)]
        case .brightness, .volume, .ignored: return []
        case .undecided: return tap(at: touch.start, down: touch.startTime, up: time, context: touch.context)
        }
    }

    /// The second finger is down, `distance` from the first. Call after its
    /// `down`, which ends what the first was doing.
    public mutating func pinchBegan(distance: Double) {
        pinchStart = touch?.context.locked == false ? distance : nil
    }

    /// Answers once for each pinch.
    public mutating func pinchMoved(distance: Double) -> [Action] {
        guard let start = pinchStart, let fit = PictureRules.pinched(from: start, to: distance) else { return [] }
        pinchStart = nil
        return [.pinch(fit)]
    }

    public mutating func pinchEnded() {
        pinchStart = nil
    }

    /// The system took the touch away, or the page is leaving the screen.
    public mutating func cancel() -> [Action] {
        hideAt = nil
        lastTap = nil
        chain = nil
        pinchStart = nil
        guard let touch else { return [] }
        self.touch = nil
        if touch.holding { return [.holdEnded(restore: touch.context.rate)] }
        if case .seek = touch.drag { return [.seekCancelled] }
        return []
    }

    public mutating func tick(at time: TimeInterval) -> [Action] {
        var actions: [Action] = []
        if let hideAt, time >= hideAt {
            self.hideAt = nil
            actions.append(.hideControls)
        }
        if var touch, canHold(touch), time >= touch.startTime + Self.holdDelay {
            touch.holding = true
            self.touch = touch
            lastTap = nil
            chain = nil
            actions.append(.holdBegan(rate: SpeedScale.holdRate(current: touch.context.rate)))
        }
        return actions
    }

    private mutating func tap(at point: Point, down: TimeInterval, up: TimeInterval, context: Context) -> [Action] {
        if context.locked {
            hideAt = nil
            lastTap = nil
            chain = nil
            return [.revealUnlock]
        }
        let zone: Zone = point.x < context.width * Self.sideShare ? .back
            : point.x > context.width * (1 - Self.sideShare) ? .forward : .middle
        if let chain, chain.zone == zone, down - chain.time <= Self.chainWindow {
            let total = chain.total + Self.skipSeconds
            self.chain = (up, zone, total)
            hideAt = nil
            return [.skip(seconds: zone == .back ? -Self.skipSeconds : Self.skipSeconds, total: total)]
        }
        chain = nil
        if let lastTap, lastTap.zone == zone, down - lastTap.time <= Self.doubleTapWindow {
            self.lastTap = nil
            hideAt = nil
            if zone == .middle { return [.togglePlayPause] }
            chain = (up, zone, Self.skipSeconds)
            return [.skip(seconds: zone == .back ? -Self.skipSeconds : Self.skipSeconds, total: Self.skipSeconds)]
        }
        lastTap = (up, zone)
        // Hidden controls come at once; hiding them waits for a second tap.
        guard context.controlsVisible else { return [.showControls] }
        hideAt = up + Self.doubleTapWindow
        return []
    }

    /// The whole width is 40% of the film, ten minutes at most.
    static func seekTarget(dx: Double, context: Context) -> UInt64 {
        let span = min(Double(context.durationMs) * 0.4, 600_000)
        let target = Double(context.positionMs) + dx / context.width * span
        return UInt64(min(max(target, 0), Double(context.durationMs)).rounded())
    }

    /// The whole height is 130% of the range; up is more.
    static func verticalDelta(dy: Double, height: Double) -> Double {
        -dy / height * 1.3
    }
}
