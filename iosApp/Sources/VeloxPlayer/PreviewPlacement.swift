import Foundation

/// Where the small picture of a seek bar drag goes, in the player's own
/// coordinates with y growing downwards.
public struct PreviewPlacement: Equatable, Sendable {
    public enum Device: Sendable {
        case phone, pad, desk

        /// The picture is this wide and 16:9.
        public var pictureWidth: Double {
            switch self {
            case .phone: 190
            case .pad: 270
            case .desk: 220
            }
        }

        public var pictureHeight: Double { pictureWidth * 9 / 16 }
    }

    public struct Input: Sendable {
        public var device: Device
        /// A phone held upright, where the status bar takes room at the top.
        public var upright: Bool
        public var width: Double
        public var height: Double
        public var barMinX: Double
        public var barWidth: Double
        public var barBottom: Double
        /// The place being shown, from 0 to 1.
        public var fraction: Double
        /// Nil for a mouse that is only resting on the bar.
        public var finger: PlayerGestureMachine.Point?
        /// The A and B marks stand above the bar.
        public var hasMarks: Bool
        public var captionHeight: Double
        public var hasPicture: Bool

        public init(
            device: Device, upright: Bool, width: Double, height: Double, barMinX: Double,
            barWidth: Double, barBottom: Double, fraction: Double, finger: PlayerGestureMachine.Point?,
            hasMarks: Bool, captionHeight: Double, hasPicture: Bool
        ) {
            self.device = device
            self.upright = upright
            self.width = width
            self.height = height
            self.barMinX = barMinX
            self.barWidth = barWidth
            self.barBottom = barBottom
            self.fraction = fraction
            self.finger = finger
            self.hasMarks = hasMarks
            self.captionHeight = captionHeight
            self.hasPicture = hasPicture
        }
    }

    static let pictureGap = 6.0
    static let barClearance = 22.0
    static let markClearance = 36.0
    static let sideGap = 36.0
    static let edge = 8.0

    /// The middle of the block of picture and caption, and its bottom edge.
    public let centerX: Double
    public let bottom: Double
    /// 0 above the bar; -1 or 1 once it moved left or right of the finger.
    public let side: Int

    /// `previous` is the side of the last placement in the same drag: a side is
    /// kept for as long as it has room.
    public static func place(_ input: Input, previous: Int = 0) -> PreviewPlacement {
        let width = input.device.pictureWidth
        let block = (input.hasPicture ? input.device.pictureHeight + pictureGap : 0) + input.captionHeight
        let top = input.device == .desk ? 44.0 : input.upright ? 58 : 10
        var lift = input.hasMarks ? markClearance : barClearance
        if let finger = input.finger {
            let clearance = input.device == .desk ? 16.0 : 40
            lift = max(lift, input.barBottom - finger.y + clearance)
        }
        let along = input.barMinX + input.fraction * input.barWidth
        let centerX = clamp(along, input.barMinX + width / 2, input.barMinX + input.barWidth - width / 2)

        guard let finger = input.finger, input.barBottom - lift - block < top else {
            return PreviewPlacement(centerX: centerX, bottom: input.barBottom - lift, side: 0)
        }
        let right = finger.x + sideGap + width <= input.width - edge
        let left = finger.x - sideGap - width >= edge
        var side = previous
        if side == 0 || !(side > 0 ? right : left) {
            side = right && (finger.x < input.width / 2 || !left) ? 1 : -1
        }
        return PreviewPlacement(
            centerX: clamp(
                finger.x + Double(side) * (sideGap + width / 2),
                width / 2 + edge, input.width - width / 2 - edge),
            bottom: clamp(finger.y - block / 2, top, input.height - block - edge) + block,
            side: side)
    }

    /// The size to give a picture so that, turned by the viewer's `rotation`,
    /// it fits the box, the rest of which stays black, or is `stretched` over it.
    public static func fitted(
        width: Double, height: Double, rotation: Int, boxWidth: Double, boxHeight: Double,
        stretched: Bool = false
    ) -> (width: Double, height: Double) {
        guard width > 0, height > 0 else { return (0, 0) }
        let onSide = (rotation % 180 + 180) % 180 == 90
        if stretched { return onSide ? (boxHeight, boxWidth) : (boxWidth, boxHeight) }
        let scale = min(boxWidth / (onSide ? height : width), boxHeight / (onSide ? width : height))
        return (width * scale, height * scale)
    }

    /// Where the film is drawn on a page that is not upright. `picture` is its
    /// size when fitted inside the window; zoom and move come after the fit.
    public static func drawn(
        picture: CGSize, window: CGSize, fit: PictureFit, scale: Double, offsetX: Double, offsetY: Double
    ) -> CGRect {
        var size = picture
        switch fit {
        case .fit: break
        case .fill:
            if picture.width > 0, picture.height > 0 {
                let fill = max(window.width / picture.width, window.height / picture.height)
                size = CGSize(width: picture.width * fill, height: picture.height * fill)
            }
        case .stretch: size = window
        }
        let width = size.width * scale
        let height = size.height * scale
        return CGRect(
            x: window.width / 2 + offsetX - width / 2, y: window.height / 2 + offsetY - height / 2,
            width: width, height: height)
    }

    private static func clamp(_ value: Double, _ low: Double, _ high: Double) -> Double {
        max(low, min(value, high))
    }
}
