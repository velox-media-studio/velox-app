import Foundation

/// Which way the player page of a phone is held.
public enum PlayerDirection: String, Equatable, Sendable {
    case upright, sideways

    public var other: PlayerDirection { self == .upright ? .sideways : .upright }
}

/// Turning the phone while the player is up.
///
/// The page follows the phone. The turn button, and a film that opens, ask for
/// one direction, which is kept until the phone has really been turned there.
/// Where the system's own rotation lock is on, no turn is ever reported, so the
/// direction asked for stays.
public struct PlayerTurning: Equatable, Sendable {
    /// What the system may show.
    public enum Allowed: Equatable, Sendable {
        /// Follows the phone, both ways.
        case free
        case only(PlayerDirection)
        /// Stays as it is now: the screen is locked.
        case held
    }

    /// Where the phone was last seen. Lying flat does not change it.
    public private(set) var device: PlayerDirection?
    /// Asked for and not yet reached by the phone.
    public private(set) var wanted: PlayerDirection?
    public private(set) var videoIsUpright: Bool
    public var locked = false
    /// False while the film's shape is still a guess.
    private var shapeKnown: Bool
    private var pressed = false

    /// `videoIsUpright` is nil until the shape is known; a film is then taken to
    /// be a wide one.
    public init(videoIsUpright: Bool?, remembered: PlayerDirection?, device: PlayerDirection?) {
        self.videoIsUpright = videoIsUpright ?? false
        shapeKnown = videoIsUpright != nil
        self.device = device
        ask(for: Self.opening(videoIsUpright: self.videoIsUpright, remembered: remembered))
    }

    /// The shape a film is shown in; nil until it is known.
    public static func isUpright(width: UInt32, height: UInt32, rotation: Int32) -> Bool? {
        guard width > 0, height > 0 else { return nil }
        let quarter = (rotation % 180 + 180) % 180 == 90
        return quarter ? width > height : height > width
    }

    /// The direction a film opens in: an upright one upright, a wide one as the
    /// button was last used, sideways if it never was.
    public static func opening(videoIsUpright: Bool, remembered: PlayerDirection?) -> PlayerDirection {
        videoIsUpright ? .upright : remembered ?? .sideways
    }

    public var allowed: Allowed {
        if locked { return .held }
        return wanted.map(Allowed.only) ?? .free
    }

    private mutating func ask(for direction: PlayerDirection) {
        wanted = direction == device ? nil : direction
    }

    /// The phone itself was turned.
    public mutating func deviceTurned(_ direction: PlayerDirection) {
        device = direction
        if wanted == direction { wanted = nil }
    }

    /// The turn button, with the page showing `shown`. Returns the direction to
    /// turn to, which is also the one to remember.
    public mutating func press(shown: PlayerDirection) -> PlayerDirection {
        let direction = shown.other
        pressed = true
        ask(for: direction)
        return direction
    }

    /// The shape of the film being shown is known, of this one or the next.
    /// Returns the direction to turn to, nil to stay as it is.
    public mutating func videoShape(isUpright: Bool, remembered: PlayerDirection?) -> PlayerDirection? {
        let guessed = !shapeKnown
        shapeKnown = true
        guard isUpright != videoIsUpright else { return nil }
        videoIsUpright = isUpright
        // A press made while the shape was a guess stands.
        if guessed, pressed { return nil }
        let direction = Self.opening(videoIsUpright: isUpright, remembered: remembered)
        ask(for: direction)
        return locked ? nil : direction
    }
}
