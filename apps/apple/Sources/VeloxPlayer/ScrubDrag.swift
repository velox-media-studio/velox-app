/// Where a finger (or a pressed mouse) on the progress bar points. Lifting it
/// away from the bar slows the drag down, and close to where it started it
/// sticks there.
public struct ScrubDrag: Equatable, Sendable {
    /// Points above the bar's middle line at which each slower speed starts.
    static let lifts: [Double] = [60, 120, 180]
    static let speeds: [Double] = [1, 0.5, 0.25, 0.1]
    /// How far back the finger has to come for the faster speed.
    static let hysteresis = 6.0
    /// Points of finger movement.
    static let snapDistance = 8.0

    /// Where playback was when the drag began, from 0 to 1.
    public let origin: Double
    /// 0 is full speed; 1, 2 and 3 are a half, a quarter and a tenth.
    public private(set) var level = 0
    /// Letting go now changes nothing.
    public private(set) var snapped = false

    private var raw: Double?
    private var lastX = 0.0
    /// Once a slow speed was used the place follows the finger's movement, so
    /// that it does not jump when the speed changes.
    private var relative = false

    public init(origin: Double) {
        self.origin = min(max(origin, 0), 1)
    }

    /// The place shown, from 0 to 1.
    public var fraction: Double { snapped ? origin : raw ?? origin }
    public var speed: Double { Self.speed(level: level) }
    public static func speed(level: Int) -> Double { speeds[min(max(level, 0), speeds.count - 1)] }

    /// The finger is `x` points along a track `length` long, `lift` points
    /// above its middle line.
    public mutating func move(x: Double, lift: Double, length: Double) {
        guard length > 0 else { return }
        while level < Self.lifts.count, lift >= Self.lifts[level] { level += 1 }
        while level > 0, lift < Self.lifts[level - 1] - Self.hysteresis { level -= 1 }
        if level > 0, raw != nil { relative = true }
        let place = if relative, let raw { raw + (x - lastX) / length * speed } else { x / length }
        let clamped = min(max(place, 0), 1)
        raw = clamped
        lastX = x
        snapped = abs(clamped - origin) * length / speed < Self.snapDistance
    }
}

/// A sideways swipe on the picture, or on a trackpad.
public enum SwipeSeek {
    /// How much film a point of the swipe covers: the whole width is 40% of the
    /// film, ten minutes at most.
    public static func msPerPoint(width: Double, durationMs: UInt64) -> Double {
        width > 0 ? min(Double(durationMs) * 0.4, 600_000) / width : 0
    }

    /// `dx` from where the swipe started, over a screen `width` wide.
    public static func target(
        dx: Double, width: Double, positionMs: UInt64, durationMs: UInt64
    ) -> (targetMs: UInt64, snapped: Bool) {
        guard width > 0, abs(dx) >= ScrubDrag.snapDistance else { return (positionMs, true) }
        let context = PlayerGestureMachine.Context(
            width: width, height: 1, durationMs: durationMs, positionMs: positionMs, rate: 1,
            controlsVisible: false, locked: false
        )
        return (PlayerGestureMachine.seekTarget(dx: dx, context: context), false)
    }
}

/// Tells when the picture of a seek is on screen.
public struct SeekLanding: Equatable, Sendable {
    let targetMs: UInt64
    private var sawSeeking = false

    public init(targetMs: UInt64) {
        self.targetMs = targetMs
    }

    /// Given each state of the session; `over` once there is nothing to wait for.
    public mutating func landed(seeking: Bool, positionMs: UInt64, over: Bool) -> Bool {
        if over { return true }
        if seeking {
            sawSeeking = true
            return false
        }
        return sawSeeking || abs(Int64(positionMs) - Int64(targetMs)) <= 200
    }
}
