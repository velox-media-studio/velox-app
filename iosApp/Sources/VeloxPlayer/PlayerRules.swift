import Foundation

/// The rules of the player page that need no screen: when the controls hide,
/// the speed scale, chapters, the lost connection, turning the phone, keys and
/// where the picture goes when a panel is up.

// MARK: - Controls

public struct PlayerChromeConditions: Equatable, Sendable {
    public var playing: Bool
    public var scrubbing: Bool
    public var panelOpen: Bool
    public var failed: Bool
    /// A spinner or a waiting message is up.
    public var waiting: Bool
    public var voiceOver: Bool

    public init(
        playing: Bool, scrubbing: Bool, panelOpen: Bool, failed: Bool, waiting: Bool, voiceOver: Bool
    ) {
        self.playing = playing
        self.scrubbing = scrubbing
        self.panelOpen = panelOpen
        self.failed = failed
        self.waiting = waiting
        self.voiceOver = voiceOver
    }

    /// How long until the controls hide by themselves; nil while they stay.
    public func autoHideDelay(pointer: Bool) -> Double? {
        guard playing, !scrubbing, !panelOpen, !failed, !waiting, !voiceOver else { return nil }
        return pointer ? 2.6 : 3
    }
}

// MARK: - Speed

public enum SpeedScale {
    public static let range = 0.25...4.0
    public static let presets = [0.5, 1, 1.25, 1.5, 2, 3]
    static let steps = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4]
    /// How close to the middle of the slider counts as normal speed.
    static let snap = 0.08

    /// Where a rate sits on the slider, -2 to 2: each doubling is as long.
    public static func position(of rate: Double) -> Double {
        log2(min(max(rate, range.lowerBound), range.upperBound))
    }

    public static func rate(at position: Double) -> Double {
        if abs(position) < snap { return 1 }
        let rate = (pow(2, position) * 20).rounded() / 20
        return min(max(rate, range.lowerBound), range.upperBound)
    }

    /// The rate to ask for with the slider at `share`, 0 to 1; nil when that is
    /// what was asked for last, or what is playing.
    public static func change(toShare share: Double, from current: Double, sent: Double?) -> Double? {
        let wanted = rate(at: share * 4 - 2)
        return abs(wanted - (sent ?? current)) < 0.001 ? nil : wanted
    }

    public static func step(from rate: Double, up: Bool) -> Double {
        if up { return steps.first { $0 > rate + 0.001 } ?? range.upperBound }
        return steps.last { $0 < rate - 0.001 } ?? range.lowerBound
    }

    /// "1", "1.25", "0.5".
    public static func label(_ rate: Double) -> String {
        var text = String(format: "%.2f", rate)
        while text.hasSuffix("0") { text.removeLast() }
        if text.hasSuffix(".") { text.removeLast() }
        return text
    }

    /// The rate while a finger rests on the picture.
    public static func holdRate(current: Double) -> Double {
        current >= 2 ? 3 : 2
    }
}

// MARK: - Progress bar and chapters

public enum ChapterMarks {
    /// The chapter a place is in; nil before the first one or without any.
    public static func index(at milliseconds: UInt64, starts: [UInt64]) -> Int? {
        starts.lastIndex { $0 <= milliseconds }
    }

    /// Where the gaps go, as shares of the bar. A chapter at either end of the
    /// film has no gap there.
    public static func gaps(starts: [UInt64], durationMs: UInt64) -> [Double] {
        guard durationMs > 0 else { return [] }
        return starts.filter { $0 > 0 && $0 < durationMs }.map { Double($0) / Double(durationMs) }
    }

    /// The stretch of the bar the chapter at `milliseconds` covers.
    public static func span(
        at milliseconds: UInt64, starts: [UInt64], durationMs: UInt64
    ) -> ClosedRange<Double>? {
        guard durationMs > 0, let index = index(at: milliseconds, starts: starts) else { return nil }
        let start = min(starts[index], durationMs)
        let end = index + 1 < starts.count ? min(starts[index + 1], durationMs) : durationMs
        guard end >= start else { return nil }
        return Double(start) / Double(durationMs)...Double(end) / Double(durationMs)
    }

    /// The bubble over the finger: the chapter's number and name. Files often
    /// call a chapter "Chapter 3", which the number already says.
    public static func title(number: Int, name: String?, template: String) -> String {
        let numbered = String(format: template, Int64(number))
        guard let name = meaningful(name) else { return numbered }
        return "\(numbered) \(name)"
    }

    /// A row of the chapter list, which already shows the number beside it.
    public static func name(number: Int, name: String?, template: String) -> String {
        meaningful(name) ?? String(format: template, Int64(number))
    }

    private static func meaningful(_ name: String?) -> String? {
        guard let name = name?.trimmingCharacters(in: .whitespaces), !name.isEmpty,
              !isJustNumber(name) else { return nil }
        return name
    }

    static func isJustNumber(_ name: String) -> Bool {
        var rest = name.lowercased()
        for word in ["chapter", "章节", "第", "章"] { rest = rest.replacingOccurrences(of: word, with: "") }
        rest = rest.trimmingCharacters(in: CharacterSet(charactersIn: " ._-#0123456789"))
        return rest.isEmpty
    }

    /// The middle of the bubble: over the finger, but inside the bar.
    public static func bubbleCenter(x: Double, barWidth: Double, bubbleWidth: Double) -> Double {
        guard barWidth > bubbleWidth else { return barWidth / 2 }
        return min(max(x, bubbleWidth / 2), barWidth - bubbleWidth / 2)
    }
}

// MARK: - Waiting and the lost connection

public enum PlayerLinkNotice: Equatable, Sendable {
    case none
    /// The source is gone but what is buffered still plays.
    case banner(seconds: Int)
    /// Playback stopped for want of data.
    case stalled

    public static func of(
        connected: Bool, waiting: Bool, failed: Bool, positionMs: UInt64, bufferedMs: UInt64?
    ) -> PlayerLinkNotice {
        guard !connected, !failed else { return .none }
        if waiting { return .stalled }
        let buffered = bufferedMs ?? positionMs
        return .banner(seconds: buffered > positionMs ? Int((buffered - positionMs) / 1000) : 0)
    }
}

// MARK: - Turning the phone

/// Which way the phone may turn while the player is up.
public struct PlayerRotation: Equatable, Sendable {
    public enum Allowed: Equatable, Sendable {
        /// What the rest of the app allows.
        case app
        case landscape
        /// Follows the phone, both ways.
        case free
        /// Stays as it is now.
        case held
    }

    public private(set) var turnedSideways = false
    public var videoIsUpright = false
    public var locked = false

    public init() {}

    /// The phone itself is now held sideways or upright.
    public mutating func deviceTurned(sideways: Bool) {
        if sideways { turnedSideways = true }
    }

    public var allowed: Allowed {
        if locked { return .held }
        if videoIsUpright { return .app }
        // Until the phone has really been sideways, an upright phone would turn
        // the page straight back.
        return turnedSideways ? .free : .landscape
    }

    /// The shape a film is shown in; nil until it is known.
    public static func isUpright(width: UInt32, height: UInt32, rotation: Int32) -> Bool? {
        guard width > 0, height > 0 else { return nil }
        let quarter = (rotation % 180 + 180) % 180 == 90
        return quarter ? width > height : height > width
    }
}

// MARK: - Keys

public enum PlayerKey: Equatable, Sendable {
    case space, left, right, up, down, escape
    case character(String)
}

public enum PlayerCommand: Equatable, Sendable {
    case playPause, back, forward, volumeUp, volumeDown, mute, fullscreen
    case nextSubtitle, slower, faster, togglePanel, closePanel, exitFullscreen, next
    case previousFrame, nextFrame, loop

    public static func of(_ key: PlayerKey, panelOpen: Bool, fullscreen: Bool) -> PlayerCommand? {
        switch key {
        case .space: return .playPause
        case .left: return .back
        case .right: return .forward
        case .up: return .volumeUp
        case .down: return .volumeDown
        case .escape:
            if panelOpen { return .closePanel }
            return fullscreen ? .exitFullscreen : nil
        case .character(let character):
            switch character.lowercased() {
            case " ": return .playPause
            case "m": return .mute
            case "f": return .fullscreen
            case "s": return .nextSubtitle
            case "[": return .slower
            case "]": return .faster
            case "o": return .togglePanel
            case ",": return .previousFrame
            case ".": return .nextFrame
            case "l": return .loop
            case "n": return .next
            default: return nil
            }
        }
    }

    /// The next subtitle after `current`, with "none" between the last and the first.
    public static func subtitle(after current: Int64?, in ids: [Int64]) -> Int64? {
        guard let current, let index = ids.firstIndex(of: current) else { return ids.first }
        return index + 1 < ids.count ? ids[index + 1] : nil
    }
}

/// "+0.1", "-1.5", "0.0" seconds.
public func playerDelayText(milliseconds: Int64) -> String {
    let seconds = Double(milliseconds) / 1000
    return String(format: milliseconds > 0 ? "+%.1f" : "%.1f", seconds)
}

// MARK: - The picture beside a panel

/// How the picture is moved aside. Only a transform: the layer keeps its size.
public struct PlayerStage: Equatable, Sendable {
    public var scale: Double
    public var offsetX: Double
    public var offsetY: Double
    /// Of the picture as it is seen.
    public var cornerRadius: Double

    public static let full = PlayerStage(scale: 1, offsetX: 0, offsetY: 0, cornerRadius: 0)

    public enum Panel: Equatable, Sendable {
        case none
        /// Takes this much from the right.
        case side(Double)
        /// Takes this much from the bottom.
        case bottom(Double)
    }

    /// The picture's size inside the layer, which shows it whole and centred.
    public static func fitted(width: Double, height: Double, aspect: Double) -> (width: Double, height: Double) {
        guard width > 0, height > 0, aspect > 0 else { return (width, height) }
        return width / height > aspect ? (height * aspect, height) : (width, width / aspect)
    }

    public static func beside(
        _ panel: Panel, width: Double, height: Double, aspect: Double, compact: Bool, rounded: Bool
    ) -> PlayerStage {
        let picture = fitted(width: width, height: height, aspect: aspect)
        guard picture.width > 0, picture.height > 0 else { return .full }
        let radius = rounded ? 16.0 : 0
        switch panel {
        case .none:
            return .full
        case .side(let taken):
            let margin = rounded ? (compact ? 56.0 : 44) : 0
            let room = max(width - taken - margin, 1)
            let shown = fitted(width: room, height: max(height - (rounded ? 40 : 0), 1), aspect: aspect)
            return PlayerStage(
                scale: shown.width / picture.width,
                offsetX: -taken / 2 + (rounded && compact ? 16 : 0), offsetY: 0, cornerRadius: radius)
        case .bottom(let taken):
            let shown = fitted(width: width, height: max(height - taken, 1), aspect: aspect)
            return PlayerStage(
                scale: min(shown.width / picture.width, 1), offsetX: 0, offsetY: -taken / 2, cornerRadius: 0)
        }
    }
}

// MARK: - Device

/// A screen whose brightness can be set.
@MainActor
public protocol DimmableScreen: AnyObject {
    var brightness: CGFloat { get set }
}

/// Keeps the screen it dimmed or lit and what that screen showed before, so that
/// it can be put back when the page has no window to ask any more.
@MainActor
public struct BrightnessMemory {
    private var changed: (screen: any DimmableScreen, before: CGFloat)?

    public init() {}

    public mutating func set(_ value: Double, on screen: any DimmableScreen) {
        if changed?.screen !== screen {
            restore()
            changed = (screen, screen.brightness)
        }
        screen.brightness = CGFloat(value)
    }

    public mutating func restore() {
        if let changed { changed.screen.brightness = changed.before }
        changed = nil
    }
}

/// One observer of one notification, never more: starting again replaces it.
@MainActor
public final class SingleObserver {
    private let center: NotificationCenter
    private let queue: OperationQueue?
    private var token: NSObjectProtocol?

    /// With no queue the handler runs where the notification is posted, which
    /// then has to be the main actor. Tests use that: off Apple platforms,
    /// posting from the main actor to the main queue waits for itself.
    public init(center: NotificationCenter = .default, queue: OperationQueue? = .main) {
        self.center = center
        self.queue = queue
    }

    public var isWatching: Bool { token != nil }

    public func start(_ name: Notification.Name, _ handler: @escaping @MainActor () -> Void) {
        stop()
        token = center.addObserver(forName: name, object: nil, queue: queue) { _ in
            MainActor.assumeIsolated { handler() }
        }
    }

    public func stop() {
        if let token { center.removeObserver(token) }
        token = nil
    }
}
