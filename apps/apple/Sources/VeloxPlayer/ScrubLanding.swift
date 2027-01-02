// Where a drag ends when the finger lifts: on the frame of the small picture
// when that is close enough to the finger, otherwise where the finger is.

/// The seek to make on release.
public struct ScrubRelease: Equatable, Sendable {
    /// Points of the bar, or of the swipe, the picture may be off.
    static let points = 3.0
    static let limitMs = 5_000.0
    /// Of the distance from where the drag began, so that a short move forward
    /// does not fall back to where it came from.
    static let ofDistance = 0.25

    /// What to ask the player for.
    public let seekMs: UInt64
    /// What the bar and the time show at once.
    public let shownMs: UInt64
    /// Playback starts at the picture's frame, so it may fill the screen.
    public let onPicture: Bool

    /// `pictureMs` is the time of the small picture on screen, `msPerPoint`
    /// how much film a point of finger movement covers at the current speed.
    public static func decide(
        fingerMs: UInt64, pictureMs: UInt64?, originMs: UInt64, durationMs: UInt64, msPerPoint: Double
    ) -> ScrubRelease {
        let finger = ScrubRelease(seekMs: fingerMs, shownMs: fingerMs, onPicture: false)
        guard let pictureMs, fingerMs > 0, fingerMs < durationMs else { return finger }
        let distance = Double(fingerMs > originMs ? fingerMs - originMs : originMs - fingerMs)
        let tolerance = min(points * msPerPoint, limitMs, distance * ofDistance)
        let off = Double(pictureMs > fingerMs ? pictureMs - fingerMs : fingerMs - pictureMs)
        guard off <= tolerance else { return finger }
        // A frame's time is rounded down to a millisecond, and the player would
        // start a keyframe earlier for a target just short of it.
        return ScrubRelease(seekMs: pictureMs + 1, shownMs: pictureMs, onPicture: true)
    }

    /// Whether the player's exact seek can end on a given frame of the file at
    /// `path`. In a transport stream, which has no index, it ends on a later
    /// keyframe.
    public static func seeksToTheFrame(path: String) -> Bool {
        let name = path.lowercased()
        return ![".ts", ".m2ts", ".mts", ".m2t", ".tp", ".trp"].contains { name.hasSuffix($0) }
    }
}

/// Takes back the little slip a finger makes as it lifts off a place it had
/// been resting on.
public struct LiftFilter<Value> {
    static var rest: Double { 0.25 }
    static var slip: Double { 0.12 }
    static var reach: Double { 4 }

    private var last: (at: Double, x: Double, y: Double)?
    private var held: (value: Value, at: Double, x: Double, y: Double)?

    public init() {}

    /// The finger is now at `x`, `y` points, at `at` seconds. `before` is what
    /// was on screen until this move.
    public mutating func moved(at: Double, x: Double, y: Double, before: @autoclosure () -> Value) {
        if let last {
            guard last.x != x || last.y != y else { return }
            if at - last.at >= Self.rest {
                held = (before(), at, last.x, last.y)
            }
        }
        if let held, at - held.at > Self.slip || Self.far(x - held.x, y - held.y) {
            self.held = nil
        }
        last = (at, x, y)
    }

    /// The finger lifted: what to go by instead of the last move, if anything.
    public func lifted(at: Double) -> Value? {
        guard let held, at - held.at <= Self.slip else { return nil }
        return held.value
    }

    private static func far(_ x: Double, _ y: Double) -> Bool {
        x * x + y * y > reach * reach
    }
}
