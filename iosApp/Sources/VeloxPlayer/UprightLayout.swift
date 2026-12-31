#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

/// Where the picture, the video layer and the panel go on a screen held upright.
///
/// Everything is in points of the whole page, y running down. Showing or hiding
/// the controls moves nothing, so nothing here depends on it.
public struct UprightLayout: Equatable, Sendable {
    /// The picture as it is seen.
    public var picture: CGRect
    /// The video layer. It only changes size with the screen, the film or the
    /// fit; a panel moves it by `stage` alone.
    public var layer: CGRect
    public var stage: PlayerStage
    /// Text subtitles go in the strip of the layer under the picture.
    public var subtitlesBelow: Bool
    /// The player keeps the picture at the top of the layer although the
    /// subtitles are on it.
    public var pictureOnTop: Bool
    /// The top edge of the panel, while one is open.
    public var panelTop: Double?

    /// The round buttons at the top.
    public static let headerHeight = 44.0
    /// The strip under the picture for two lines of subtitles.
    public static let subtitleStrip = 74.0
    static let stripSpare = 8.0
    static let phonePanelPicture = 340.0
    static let padPanelPicture = 500.0
    static let padPictureTop = 24.0
    /// An iPad window narrower than this keeps the sideways page.
    public static let narrowestPad = 600.0

    /// A phone's status bar may be hidden with the controls, which on a phone
    /// with a home button takes its room away; the page keeps it.
    public static func topInset(safe: Double) -> Double { max(safe, 20) }

    public static func bottomInset(safe: Double) -> Double { safe > 0 ? safe : 16 }

    /// The bottom edge of the header.
    public static func headerBottom(safeTop: Double) -> Double { topInset(safe: safeTop) + headerHeight }

    /// `aspect` is the shown picture's, `fills` whether it covers the screen
    /// instead of fitting it, and `controls` the height of everything from the
    /// title row down to the lower safe area.
    public static func phone(
        width: Double, height: Double, safeTop: Double, safeBottom: Double,
        controls: Double, aspect: Double, fills: Bool, panelOpen: Bool
    ) -> UprightLayout {
        let page = CGRect(x: 0, y: 0, width: width, height: height)
        var rest = page
        var layer = page
        var strip = false
        if !fills {
            let size = PlayerStage.fitted(width: width, height: height, aspect: aspect)
            let top = headerBottom(safeTop: safeTop)
            let titleTop = height - bottomInset(safe: safeBottom) - controls
            let x = (width - size.width) / 2
            if aspect < 1 || size.height > titleTop - top {
                rest = CGRect(x: x, y: (height - size.height) / 2, width: size.width, height: size.height)
            } else {
                var y = (top + titleTop - size.height) / 2
                strip = size.height + subtitleStrip + stripSpare <= titleTop - top
                if strip { y = min(y, titleTop - subtitleStrip - stripSpare - size.height) }
                rest = CGRect(x: x, y: y, width: size.width, height: size.height)
                layer = strip
                    ? CGRect(x: x, y: y, width: size.width, height: size.height + subtitleStrip)
                    : rest
            }
        }
        var picture = rest
        var panelTop: Double?
        if panelOpen {
            picture = raised(rest, width: width, top: topInset(safe: safeTop), limit: phonePanelPicture)
            panelTop = picture.maxY + 8
        }
        // Where the player draws the picture inside the layer.
        let inLayer = rest.offsetBy(dx: -layer.minX, dy: -layer.minY)
        return UprightLayout(
            picture: picture, layer: layer, stage: stage(layer: layer, inLayer: inLayer, to: picture),
            subtitlesBelow: strip && !panelOpen, pictureOnTop: strip && panelOpen, panelTop: panelTop)
    }

    /// The picture in the middle of the whole screen, and at the top while a
    /// panel covers the lower part. Subtitles stay on it.
    public static func pad(
        width: Double, height: Double, safeTop: Double, aspect: Double, fills: Bool, panelOpen: Bool
    ) -> UprightLayout {
        let page = CGRect(x: 0, y: 0, width: width, height: height)
        var rest = page
        if !fills {
            let size = PlayerStage.fitted(width: width, height: height, aspect: aspect)
            rest = CGRect(
                x: (width - size.width) / 2, y: (height - size.height) / 2,
                width: size.width, height: size.height)
        }
        var picture = rest
        var panelTop: Double?
        if panelOpen {
            picture = raised(rest, width: width, top: max(padPictureTop, safeTop), limit: padPanelPicture)
            panelTop = picture.maxY + 12
        }
        return UprightLayout(
            picture: picture, layer: page, stage: stage(layer: page, inLayer: rest, to: picture),
            subtitlesBelow: false, pictureOnTop: false, panelTop: panelTop)
    }

    /// Moved to the top, and made smaller if it is taller than `limit`.
    private static func raised(_ picture: CGRect, width: Double, top: Double, limit: Double) -> CGRect {
        guard picture.height > 0 else { return picture }
        let scale = min(1, limit / picture.height)
        let size = CGSize(width: picture.width * scale, height: picture.height * scale)
        return CGRect(x: (width - size.width) / 2, y: top, width: size.width, height: size.height)
    }

    /// The transform of the layer, about its centre, that shows what it draws at
    /// `inLayer` at `target` on the page.
    private static func stage(layer: CGRect, inLayer: CGRect, to target: CGRect) -> PlayerStage {
        guard inLayer.width > 0 else { return .full }
        let scale = target.width / inLayer.width
        return PlayerStage(
            scale: scale,
            offsetX: target.midX - layer.midX - scale * (inLayer.midX - layer.width / 2),
            offsetY: target.midY - layer.midY - scale * (inLayer.midY - layer.height / 2),
            cornerRadius: 0)
    }

    // MARK: - A lost link

    /// Where the spinner and the words of a lost link go.
    public struct Lost: Equatable, Sendable {
        /// The centre of the spinner.
        public var mark: Double
        /// The top of the words.
        public var words: Double
    }

    static let lostGap = 24.0
    static let lostMarkToWords = 32.0
    /// The foot of the picture, where its subtitles are.
    static let lostSubtitleRoom = 44.0
    /// The least from the picture's top edge to words on it: room for the spinner.
    static let lostMarkRoom = 52.0

    /// The spinner goes in the middle of the picture and the words under the
    /// picture. With no room there above `bottom`, they go on the picture under
    /// the spinner, and both move up to stay clear of the subtitles and of
    /// `bottom`. `words` is the height of the words.
    public static func lost(picture: CGRect, bottom: Double, words: Double) -> Lost {
        let below = picture.maxY + lostGap
        if below + words <= bottom { return Lost(mark: picture.midY, words: below) }
        let clear = max(picture.maxY - lostSubtitleRoom - words, picture.minY + lostMarkRoom)
        let top = min(picture.midY + lostMarkToWords, clear, bottom - words)
        return Lost(mark: top - lostMarkToWords, words: top)
    }

    // MARK: - Subtitle size

    /// The height of the characters wanted on an upright phone, below the
    /// picture and beside an open panel.
    static let subtitlePoints = 18.0
    static let panelSubtitlePoints = 15.0
    /// Points of character size for each point of picture height at 100 %: the
    /// core's font size of 46 in 720 lines, and the font's own share of it.
    static let pointsPerPictureHeight = 46.0 / 720 * 0.72

    /// The percentage to ask the core for, so that text comes out the same size
    /// whatever the picture's height.
    public static func subtitleScale(pictureHeight: Double, panelOpen: Bool) -> UInt32 {
        guard pictureHeight > 0 else { return 100 }
        let wanted = panelOpen ? panelSubtitlePoints : subtitlePoints
        let percent = wanted / (pictureHeight * pointsPerPictureHeight) * 100
        return UInt32(min(max(percent.rounded(), 50), 400))
    }
}
