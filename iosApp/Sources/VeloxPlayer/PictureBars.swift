#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// The black part of each side of the picture, 0 to 1, as the file says to
/// stand it: the user's own rotation is not in it.
public struct PictureBars: Equatable, Sendable {
    public var top: Double
    public var bottom: Double
    public var left: Double
    public var right: Double

    public init(top: Double = 0, bottom: Double = 0, left: Double = 0, right: Double = 0) {
        self.top = top
        self.bottom = bottom
        self.left = left
        self.right = right
    }

    /// What is left of an image of the whole frame, in its own pixels.
    public func crop(width: Int, height: Int) -> CGRect {
        let whole = CGRect(x: 0, y: 0, width: width, height: height)
        let x = (Double(width) * left).rounded()
        let y = (Double(height) * top).rounded()
        let w = Double(width) - x - (Double(width) * right).rounded()
        let h = Double(height) - y - (Double(height) * bottom).rounded()
        guard w >= 1, h >= 1 else { return whole }
        return CGRect(x: x, y: y, width: w, height: h)
    }

    /// How tall the whole frame is for each point of the cut picture on the
    /// screen, turned by the user's own `rotation`.
    public func wholeHeight(rotation: Int) -> Double {
        let cut = rotation % 180 == 0 ? top + bottom : left + right
        return cut > 0 && cut < 1 ? 1 / (1 - cut) : 1
    }
}

/// What the player knows about black bars in the current file.
public enum PlayerBars: Equatable, Sendable {
    case unknown, finding, notFound
    case found(PictureBars)
}

/// Says once that there is nothing to cut, and only right after the viewer
/// turned cutting on: not for the films that follow.
public struct BarsNotice: Equatable, Sendable {
    private var asked = false

    public init() {}

    public mutating func switched(on: Bool) { asked = on }

    public mutating func itemChanged() { asked = false }

    /// True when it is time to say so.
    public mutating func heard(_ bars: PlayerBars) -> Bool {
        switch bars {
        case .unknown, .finding:
            return false
        case .found:
            asked = false
            return false
        case .notFound:
            defer { asked = false }
            return asked
        }
    }
}

public enum PictureSize {
    /// Width over height as seen: the size shown, with the pixel shape and any
    /// cut, or the coded size until the player says. `rotation` is the whole
    /// turn, the file's and the user's.
    public static func aspect(
        width: UInt32, height: UInt32, displayWidth: UInt32, displayHeight: UInt32, rotation: Int32
    ) -> Double? {
        let shown = displayWidth > 0 && displayHeight > 0
        let (w, h) = shown ? (displayWidth, displayHeight) : (width, height)
        guard w > 0, h > 0 else { return nil }
        let quarter = (rotation % 180 + 180) % 180 == 90
        return quarter ? Double(h) / Double(w) : Double(w) / Double(h)
    }
}

/// Answers once for each pinch.
public struct PinchOnce: Sendable {
    private var answered = false

    public init() {}

    public mutating func began() { answered = false }

    /// `scale` is the distance of the fingers over what it was at the start.
    public mutating func changed(scale: Double) -> PictureFit? {
        guard !answered, let fit = PictureRules.pinched(from: 1, to: scale) else { return nil }
        answered = true
        return fit
    }
}
