// Which open of a file of a source counts. Foundation only, so that it is
// tested on Linux as well.

/// Where playback of a source file starts.
public enum SourcePlayStart: Sendable, Equatable {
    /// Where it was left, or the beginning when it was watched to the end.
    case resume
    case beginning
    case position(UInt64)
}

/// Opening a source connects first, so answers can arrive after the player has
/// moved on. Each open takes a ticket; this says what its answer still means.
public struct SourceOpenTracker: Sendable {
    public enum Outcome: Sendable, Equatable {
        case opened
        /// Something newer on the session took over before it loaded.
        case cancelled
        case failed
    }

    public enum Action: Sendable, Equatable {
        /// This is the file on screen now.
        case adopt
        /// Say why it did not open.
        case report
        /// An older open overtook it on its way into the session: ask again.
        case reopen
        /// It loaded after the player was closed: stop it.
        case stop
        case ignore
    }

    private enum Wanted: Equatable {
        case nothing
        case ticket(Int)
        /// Other media, which must not be stopped by a late answer.
        case otherMedia
    }

    private static let reopenLimit = 3

    private var lastTicket = 0
    private var wanted = Wanted.nothing
    private var reopened = 0
    private var reachedMs: UInt64?

    public init() {}

    /// A new open, which replaces whatever was wanted before.
    public mutating func begin() -> Int {
        lastTicket += 1
        wanted = .ticket(lastTicket)
        reopened = 0
        reachedMs = nil
        return lastTicket
    }

    public func isWanted(_ ticket: Int) -> Bool { wanted == .ticket(ticket) }

    /// The player was closed.
    public mutating func close() { wanted = .nothing }

    /// Something that is not a source file is playing now.
    public mutating func replaced() { wanted = .otherMedia }

    public mutating func finished(_ ticket: Int, _ outcome: Outcome) -> Action {
        guard isWanted(ticket) else {
            return outcome == .opened && wanted == .nothing ? .stop : .ignore
        }
        switch outcome {
        case .opened:
            return .adopt
        case .failed:
            return .report
        case .cancelled:
            guard reopened < Self.reopenLimit else { return .report }
            reopened += 1
            return .reopen
        }
    }

    /// Playback got this far.
    public mutating func reached(_ positionMs: UInt64) { reachedMs = positionMs }

    /// Where to start when the same file is opened again after a failure:
    /// where it got to, otherwise where it was asked to start.
    public func restart(_ asked: SourcePlayStart) -> SourcePlayStart {
        guard let reachedMs, reachedMs > 0 else { return asked }
        return .position(reachedMs)
    }
}
