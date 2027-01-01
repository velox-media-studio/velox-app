/// Decides when the system stops playback and whether it may go on afterwards.
/// It knows nothing of the system: notifications and the user's presses come in
/// as events, and what the player has to do comes out.
struct SystemPauseRules {
    enum Interruption: Equatable {
        /// A call, an alarm, a voice assistant, another app's sound.
        case otherSound
        /// The headphones or speaker being played to went away.
        case outputLost
        /// Told late, about a time the app was suspended. No end follows.
        case wasSuspended

        /// From the raw value of the system's reason, absent on some systems.
        init(reason: UInt?) {
            switch reason {
            case 1: self = .wasSuspended
            case 4: self = .outputLost
            default: self = .otherSound
            }
        }
    }

    enum Event: Equatable {
        case interruptionBegan(Interruption, playing: Bool, at: Double)
        case interruptionEnded(shouldResume: Bool)
        case outputLost(playing: Bool)
        case enteredBackground(playing: Bool, at: Double)
        case enteredForeground
        case userPlay
        case userPause
        /// Another film was opened, or this one closed.
        case mediaChanged
        /// The player reports that it is running.
        case playerRunning
        case activated(ticket: Int, succeeded: Bool)
    }

    enum Action: Equatable {
        case play
        case pause
        /// Make the audio session active, then answer with `activated`.
        case activate(ticket: Int)
        case sayCannotPlay
    }

    private enum Asker { case system, user }

    /// An interruption this soon after leaving the screen is the reason for leaving.
    static let together = 2.0

    private(set) var interrupted = false
    private(set) var inBackground = false
    /// The system stopped a film that was running and may start it again.
    private(set) var stoppedBySystem = false
    private var needsActivation = false
    /// The film was opened after the interruption began, whose end may never come.
    private var openedSinceInterruption = false
    private var resumeInForeground = false
    private var leftWhilePlayingAt: Double?
    private var ticket = 0
    private var asker: Asker?

    mutating func handle(_ event: Event) -> Action? {
        switch event {
        case .interruptionBegan(.wasSuspended, _, _):
            return nil
        case .interruptionBegan(.outputLost, let playing, _):
            needsActivation = true
            return handle(.outputLost(playing: playing))
        case .interruptionBegan(.otherSound, let playing, let time):
            drop()
            interrupted = true
            needsActivation = true
            openedSinceInterruption = false
            resumeInForeground = false
            if playing || leftWhilePlayingAt.map({ time - $0 <= Self.together }) == true {
                stoppedBySystem = true
            }
            return playing ? .pause : nil
        case .interruptionEnded(let shouldResume):
            interrupted = false
            guard shouldResume else {
                forget()
                return nil
            }
            guard stoppedBySystem else { return nil }
            if inBackground {
                resumeInForeground = true
                return nil
            }
            return activate(for: .system)
        case .outputLost(let playing):
            drop()
            forget()
            return playing ? .pause : nil
        case .enteredBackground(let playing, let time):
            inBackground = true
            needsActivation = true
            if playing { leftWhilePlayingAt = time }
            return playing ? .pause : nil
        case .enteredForeground:
            inBackground = false
            leftWhilePlayingAt = nil
            guard resumeInForeground, stoppedBySystem else { return nil }
            resumeInForeground = false
            return activate(for: .system)
        case .userPlay:
            drop()
            forget()
            return needsActivation ? activate(for: .user) : .play
        case .userPause:
            drop()
            forget()
            return .pause
        case .mediaChanged:
            drop()
            forget()
            openedSinceInterruption = interrupted
            return nil
        case .playerRunning:
            if inBackground { return .pause }
            guard interrupted else { return nil }
            guard openedSinceInterruption else { return .pause }
            // Every state of the player asks; one activation at a time.
            return asker == nil ? activate(for: .user) : nil
        case .activated(let answered, let succeeded):
            guard answered == ticket, let asked = asker else { return nil }
            asker = nil
            openedSinceInterruption = false
            guard succeeded else {
                if asked == .user { return .sayCannotPlay }
                forget()
                return nil
            }
            needsActivation = false
            interrupted = false
            if inBackground {
                resumeInForeground = asked == .system
                return nil
            }
            forget()
            return .play
        }
    }

    /// An activation on its way no longer counts.
    private mutating func drop() {
        ticket += 1
        asker = nil
    }

    private mutating func forget() {
        stoppedBySystem = false
        resumeInForeground = false
        leftWhilePlayingAt = nil
    }

    private mutating func activate(for asked: Asker) -> Action {
        drop()
        asker = asked
        return .activate(ticket: ticket)
    }

    /// Whether the screen must be kept from sleeping.
    static func keepsDisplayAwake(running: Bool, hasPicture: Bool) -> Bool {
        running && hasPicture
    }
}
