/// A drag on the progress bar: what the bar shows while it lasts, and where the
/// player goes once it is over. It is apart from SwiftUI so that every way a drag
/// can stop is tested.
public struct Scrub: Equatable, Sendable {
    private enum Phase: Equatable {
        case idle
        case dragging(UInt64)
        /// The drag was taken away while the finger is still down, so what that
        /// finger does next means nothing.
        case dropped
    }

    private var phase = Phase.idle

    /// Where the drag points; nil when the bar shows the playback position.
    var targetMs: UInt64? {
        if case .dragging(let target) = phase { target } else { nil }
    }

    /// The finger went down or moved. Returns the place it now points at, or nil
    /// when this does not count: there is nothing to drag without a duration.
    mutating func move(to fraction: Double, durationMs: UInt64?) -> UInt64? {
        guard phase != .dropped, let durationMs, durationMs > 0 else { return nil }
        let target = Self.time(at: fraction, of: durationMs)
        phase = .dragging(target)
        return target
    }

    /// The finger was lifted. Returns where to go.
    mutating func end(at fraction: Double, durationMs: UInt64?) -> UInt64? {
        _ = move(to: fraction, durationMs: durationMs)
        return finish()
    }

    /// No lift will be reported: the system took the gesture, the bar went away
    /// or the app left the screen. Returns where to go: the last place shown.
    mutating func cancel() -> UInt64? {
        finish()
    }

    /// The film changed, stopped or failed: the drag leads nowhere.
    mutating func drop() {
        if targetMs != nil { phase = .dropped }
    }

    mutating func durationChanged(_ durationMs: UInt64?) {
        guard let target = targetMs else { return }
        if let durationMs, durationMs > 0 {
            phase = .dragging(min(target, durationMs))
        } else {
            phase = .dropped
        }
    }

    private mutating func finish() -> UInt64? {
        defer { phase = .idle }
        return targetMs
    }

    private static func time(at fraction: Double, of durationMs: UInt64) -> UInt64 {
        guard fraction > 0 else { return 0 }
        guard fraction < 1 else { return durationMs }
        return UInt64((Double(durationMs) * fraction).rounded())
    }

    /// The place along a bar `width` wide whose track starts `inset` from either
    /// end, from 0 to 1.
    public static func fraction(atX x: Double, width: Double, inset: Double) -> Double {
        let length = width - inset * 2
        guard length > 0 else { return 0 }
        return min(max((x - inset) / length, 0), 1)
    }
}
