import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

private nonisolated struct Phone: CustomStringConvertible, Sendable {
    var width, height, safeTop, safeBottom: Double
    var description: String { "\(Int(width))×\(Int(height))" }
}

private nonisolated let phones = [
    Phone(width: 393, height: 852, safeTop: 59, safeBottom: 34),
    Phone(width: 375, height: 667, safeTop: 20, safeBottom: 0),
    Phone(width: 440, height: 956, safeTop: 62, safeBottom: 34),
]
private let aspects = [2.39, 16.0 / 9, 4.0 / 3, 1.0, 9.0 / 16]
/// Title, marks, bar, keys and buttons.
private let controls = 266.0

@Suite("The upright page")
struct UprightLayoutTests {
    private func layout(
        _ phone: Phone, aspect: Double, fills: Bool = false, panel: Bool = false, controls height: Double = controls
    ) -> UprightLayout {
        UprightLayout.phone(
            width: phone.width, height: phone.height, safeTop: phone.safeTop, safeBottom: phone.safeBottom,
            controls: height, aspect: aspect, fills: fills, panelOpen: panel)
    }

    private func titleTop(_ phone: Phone, controls height: Double = controls) -> Double {
        phone.height - UprightLayout.bottomInset(safe: phone.safeBottom) - height
    }

    /// The picture inside the layer, moved as the stage says.
    private func shown(_ layout: UprightLayout, inLayer: CGRect) -> CGRect {
        let stage = layout.stage
        let centre = CGPoint(x: layout.layer.midX + stage.offsetX, y: layout.layer.midY + stage.offsetY)
        return CGRect(
            x: centre.x + stage.scale * (inLayer.minX - layout.layer.width / 2),
            y: centre.y + stage.scale * (inLayer.minY - layout.layer.height / 2),
            width: stage.scale * inLayer.width, height: stage.scale * inLayer.height)
    }

    private func close(_ a: CGRect, _ b: CGRect) -> Bool {
        abs(a.minX - b.minX) < 0.01 && abs(a.minY - b.minY) < 0.01
            && abs(a.width - b.width) < 0.01 && abs(a.height - b.height) < 0.01
    }

    @Test func aWidePictureSitsBetweenTheHeaderAndTheTitle() {
        let layout = layout(phones[0], aspect: 16.0 / 9)
        let height = 393 * 9.0 / 16
        #expect(close(layout.picture, CGRect(x: 0, y: (103 + titleTop(phones[0]) - height) / 2, width: 393, height: height)))
        #expect(layout.subtitlesBelow)
        #expect(close(layout.layer, CGRect(x: 0, y: layout.picture.minY, width: 393, height: height + 74)))
        #expect(layout.stage.scale == 1)
        #expect(abs(layout.stage.offsetY) < 0.01)
    }

    @Test func thePictureMovesUpToLeaveTheStrip() {
        // Room for the strip, but not in the middle.
        let phone = phones[0]
        let height = 393 / 1.15
        let room = titleTop(phone) - 103
        #expect(height + 82 <= room && height + 164 > room)
        let layout = layout(phone, aspect: 1.15)
        #expect(abs(layout.picture.maxY - (titleTop(phone) - 82)) < 0.01)
    }

    @Test func withoutRoomForTheStripTheLayerIsThePicture() {
        let phone = phones[0]
        let layout = layout(phone, aspect: 16.0 / 9, controls: 480)
        let room = titleTop(phone, controls: 480) - 103
        #expect(layout.picture.height <= room && layout.picture.height + 82 > room)
        #expect(!layout.subtitlesBelow)
        #expect(close(layout.layer, layout.picture))
    }

    @Test func aPictureThatDoesNotFitIsCentredOnTheScreen() {
        let layout = layout(phones[1], aspect: 1, controls: 320)
        #expect(close(layout.picture, CGRect(x: 0, y: (667 - 375) / 2.0, width: 375, height: 375)))
        #expect(close(layout.layer, CGRect(x: 0, y: 0, width: 375, height: 667)))
        #expect(!layout.subtitlesBelow)
    }

    @Test(arguments: phones) fileprivate func anUprightPictureIsCentredOnTheScreen(_ phone: Phone) {
        let layout = layout(phone, aspect: 9.0 / 16)
        #expect(abs(layout.picture.midY - phone.height / 2) < 0.01)
        #expect(layout.layer.size == CGSize(width: phone.width, height: phone.height))
        #expect(!layout.subtitlesBelow)
    }

    @Test(arguments: phones) fileprivate func fillingTakesTheWholeScreen(_ phone: Phone) {
        let layout = layout(phone, aspect: phone.width / phone.height, fills: true)
        #expect(layout.picture == CGRect(x: 0, y: 0, width: phone.width, height: phone.height))
        #expect(layout.layer == layout.picture)
        #expect(!layout.subtitlesBelow)
    }

    @Test(arguments: phones) fileprivate func everyShapeStaysOnTheScreenAndClearOfTheHeader(_ phone: Phone) {
        for aspect in aspects {
            let layout = layout(phone, aspect: aspect)
            #expect(layout.picture.minX >= -0.01 && layout.picture.maxX <= phone.width + 0.01, "\(aspect)")
            #expect(layout.picture.minY >= -0.01 && layout.picture.maxY <= phone.height + 0.01, "\(aspect)")
            if aspect >= 1, layout.layer.height < phone.height {
                #expect(layout.picture.minY >= UprightLayout.headerBottom(safeTop: phone.safeTop) - 0.01, "\(aspect)")
                #expect(layout.picture.maxY <= titleTop(phone) + 0.01, "\(aspect)")
            }
        }
    }

    @Test(arguments: phones) fileprivate func thePanelStartsUnderThePicture(_ phone: Phone) throws {
        for aspect in aspects {
            let layout = layout(phone, aspect: aspect, panel: true)
            let top = try #require(layout.panelTop)
            #expect(abs(layout.picture.minY - UprightLayout.topInset(safe: phone.safeTop)) < 0.01)
            #expect(layout.picture.height <= 340.01)
            #expect(abs(top - layout.picture.maxY - 8) < 0.01)
            #expect(top < phone.height - 250, "room for the panel, \(aspect)")
            let fitted = layout.picture.width / layout.picture.height
            #expect(abs(fitted - aspect) < 0.01, "\(aspect)")
        }
    }

    @Test(arguments: phones) fileprivate func thePanelMovesTheLayerWithoutResizingIt(_ phone: Phone) {
        for aspect in aspects {
            let closed = layout(phone, aspect: aspect)
            let open = layout(phone, aspect: aspect, panel: true)
            #expect(open.layer == closed.layer, "\(aspect)")
            let inLayer = closed.picture.offsetBy(dx: -closed.layer.minX, dy: -closed.layer.minY)
            #expect(close(shown(closed, inLayer: inLayer), closed.picture), "\(aspect)")
            #expect(close(shown(open, inLayer: inLayer), open.picture), "\(aspect)")
        }
    }

    @Test func withAPanelTheSubtitlesGoBackOnThePictureWhichStaysOnTop() {
        let closed = layout(phones[0], aspect: 2.39)
        #expect(closed.subtitlesBelow && !closed.pictureOnTop)
        let open = layout(phones[0], aspect: 2.39, panel: true)
        #expect(!open.subtitlesBelow && open.pictureOnTop)
        let tall = layout(phones[0], aspect: 9.0 / 16, panel: true)
        #expect(!tall.subtitlesBelow && !tall.pictureOnTop)
    }

    @Test func aHomeButtonPhoneKeepsTheStatusBarsRoomWhenItHides() {
        #expect(UprightLayout.topInset(safe: 0) == UprightLayout.topInset(safe: 20))
        #expect(UprightLayout.bottomInset(safe: 0) == 16)
        #expect(UprightLayout.bottomInset(safe: 34) == 34)
    }

    @Test func aPadKeepsThePictureInTheMiddleUntilAPanelOpens() throws {
        let closed = UprightLayout.pad(
            width: 834, height: 1194, safeTop: 24, aspect: 16.0 / 9, fills: false, panelOpen: false)
        #expect(close(closed.picture, CGRect(x: 0, y: (1194 - 834 * 9.0 / 16) / 2, width: 834, height: 834 * 9.0 / 16)))
        #expect(closed.layer == CGRect(x: 0, y: 0, width: 834, height: 1194))
        #expect(closed.stage == .full)
        let open = UprightLayout.pad(
            width: 834, height: 1194, safeTop: 24, aspect: 16.0 / 9, fills: false, panelOpen: true)
        #expect(open.picture.minY == 24)
        #expect(open.layer == closed.layer)
        #expect(try #require(open.panelTop) == open.picture.maxY + 12)
        let inLayer = closed.picture
        #expect(close(shown(open, inLayer: inLayer), open.picture))
        #expect(!open.subtitlesBelow && !open.pictureOnTop)
    }

    @Test func aPadsTallPictureIsHeldToFiveHundred() {
        let open = UprightLayout.pad(
            width: 834, height: 1194, safeTop: 24, aspect: 9.0 / 16, fills: false, panelOpen: true)
        #expect(abs(open.picture.height - 500) < 0.01)
        #expect(abs(open.picture.midX - 417) < 0.01)
    }

    @Test func theWordsOfALostLinkGoUnderThePicture() {
        let picture = CGRect(x: 0, y: 300, width: 393, height: 221)
        let lost = UprightLayout.lost(picture: picture, bottom: 818, words: 70)
        #expect(lost == UprightLayout.Lost(mark: picture.midY, words: picture.maxY + 24))
    }

    @Test func withNoRoomBelowTheWordsGoOnThePictureUnderTheSpinner() {
        let screen = CGRect(x: 0, y: 0, width: 393, height: 852)
        let lost = UprightLayout.lost(picture: screen, bottom: 818, words: 70)
        #expect(lost == UprightLayout.Lost(mark: 426, words: 458))
    }

    @Test func spinnerAndWordsMoveUpFromAPanel() {
        let picture = CGRect(x: 0, y: 59, width: 393, height: 164)
        let lost = UprightLayout.lost(picture: picture, bottom: 223, words: 100)
        #expect(lost == UprightLayout.Lost(mark: 79, words: 111))
    }

    @Test func wordsOnThePictureStayClearOfItsSubtitles() {
        let picture = CGRect(x: 0, y: 59, width: 393, height: 221)
        let lost = UprightLayout.lost(picture: picture, bottom: 280, words: 52)
        #expect(lost == UprightLayout.Lost(mark: 152, words: 184))
    }

    @Test(arguments: phones) fileprivate func theWordsOfALostLinkStayInSight(_ phone: Phone) {
        for aspect in aspects {
            for (fills, panel) in [(false, false), (false, true), (true, false), (true, true)] {
                let layout = layout(phone, aspect: aspect, fills: fills, panel: panel)
                let bottom = layout.panelTop.map { $0 - 8 }
                    ?? phone.height - UprightLayout.bottomInset(safe: phone.safeBottom)
                let lost = UprightLayout.lost(picture: layout.picture, bottom: bottom, words: 70)
                #expect(lost.words + 70 <= bottom + 0.01, "\(aspect) \(fills) \(panel)")
                #expect(lost.words > lost.mark && lost.mark > layout.picture.minY, "\(aspect) \(fills) \(panel)")
            }
        }
    }

    @Test func subtitlesGrowAsThePictureGetsFlatter() {
        let wide = UprightLayout.subtitleScale(pictureHeight: 393 / 2.39, panelOpen: false)
        let usual = UprightLayout.subtitleScale(pictureHeight: 393 * 9.0 / 16, panelOpen: false)
        #expect(wide > usual && usual > 100)
        #expect(UprightLayout.subtitleScale(pictureHeight: 393 * 9.0 / 16, panelOpen: true) < usual)
    }

    @Test func theSubtitleScaleStaysInWhatTheCoreTakes() {
        #expect(UprightLayout.subtitleScale(pictureHeight: 40, panelOpen: false) == 400)
        #expect(UprightLayout.subtitleScale(pictureHeight: 2000, panelOpen: false) == 50)
        #expect(UprightLayout.subtitleScale(pictureHeight: 0, panelOpen: false) == 100)
    }
}
