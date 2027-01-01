import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Black bars and the shape of the picture")
struct PictureBarsTests {
    @Test func theShownSizeGivesTheShape() {
        // Cut to 1920 by 804.
        #expect(PictureSize.aspect(
            width: 1920, height: 1080, displayWidth: 1920, displayHeight: 804, rotation: 0) == 1920.0 / 804)
        // Pixels that are not square: 720 by 576 shown as 1024 by 576.
        #expect(PictureSize.aspect(
            width: 720, height: 576, displayWidth: 1024, displayHeight: 576, rotation: 0) == 1024.0 / 576)
    }

    @Test func theCodedSizeStandsInUntilThePlayerSays() {
        #expect(PictureSize.aspect(
            width: 1920, height: 1080, displayWidth: 0, displayHeight: 0, rotation: 0) == 1920.0 / 1080)
        #expect(PictureSize.aspect(
            width: 0, height: 0, displayWidth: 0, displayHeight: 0, rotation: 0) == nil)
    }

    @Test(arguments: [Int32(90), 270, -90, 450]) func aQuarterTurnSwapsTheSides(rotation: Int32) {
        #expect(PictureSize.aspect(
            width: 1920, height: 1080, displayWidth: 1920, displayHeight: 804,
            rotation: rotation) == 804.0 / 1920)
    }

    @Test func theWholeFrameIsTallerThanTheCutPicture() {
        let letterbox = PictureBars(top: 138.0 / 1080, bottom: 138.0 / 1080)
        #expect(abs(804 * letterbox.wholeHeight(rotation: 0) - 1080) < 0.001)
        #expect(abs(804 * letterbox.wholeHeight(rotation: 180) - 1080) < 0.001)
        // On its side the bars are left and right: the height loses nothing.
        #expect(letterbox.wholeHeight(rotation: 90) == 1)
        let pillarbox = PictureBars(left: 0.125, right: 0.125)
        #expect(pillarbox.wholeHeight(rotation: 0) == 1)
        #expect(pillarbox.wholeHeight(rotation: 270) == 1 / 0.75)
        #expect(PictureBars().wholeHeight(rotation: 0) == 1)
    }

    @Test func aSmallPictureIsCutByTheSameShares() {
        let letterbox = PictureBars(top: 138.0 / 1080, bottom: 138.0 / 1080)
        #expect(letterbox.crop(width: 320, height: 180) == CGRect(x: 0, y: 23, width: 320, height: 134))
        let pillarbox = PictureBars(left: 0.125, right: 0.125)
        #expect(pillarbox.crop(width: 320, height: 180) == CGRect(x: 40, y: 0, width: 240, height: 180))
        #expect(PictureBars(top: 0.5, bottom: 0.5).crop(width: 320, height: 180)
            == CGRect(x: 0, y: 0, width: 320, height: 180))
    }

    @Test func nothingToCutIsSaidOnceAfterTheSwitch() {
        var notice = BarsNotice()
        #expect(notice.heard(.notFound) == false)
        notice.switched(on: true)
        #expect(notice.heard(.unknown) == false)
        #expect(notice.heard(.finding) == false)
        #expect(notice.heard(.notFound) == true)
        #expect(notice.heard(.notFound) == false)
    }

    @Test func itIsNotSaidForTheNextFilmOrOnceSomethingWasFound() {
        var next = BarsNotice()
        next.switched(on: true)
        next.itemChanged()
        #expect(next.heard(.notFound) == false)
        var found = BarsNotice()
        found.switched(on: true)
        #expect(found.heard(.found(PictureBars(top: 0.1, bottom: 0.1))) == false)
        #expect(found.heard(.notFound) == false)
        var off = BarsNotice()
        off.switched(on: true)
        off.switched(on: false)
        #expect(off.heard(.notFound) == false)
    }

    @Test func aPinchAnswersOnce() {
        var pinch = PinchOnce()
        #expect(pinch.changed(scale: 1.05) == nil)
        #expect(pinch.changed(scale: 1.2) == .fill)
        #expect(pinch.changed(scale: 0.5) == nil)
        pinch.began()
        #expect(pinch.changed(scale: 0.8) == .fit)
    }

    @Test func croppingIsOffAndStaysOffForWhatWasStoredBefore() throws {
        #expect(!PictureGeneral().cropBars)
        let old = try JSONDecoder().decode(PictureGeneral.self, from: Data(#"{"fit":"fill"}"#.utf8))
        #expect(!old.cropBars)
        var wanted = PictureGeneral()
        wanted.cropBars = true
        let stored = try JSONEncoder().encode(wanted)
        #expect(try JSONDecoder().decode(PictureGeneral.self, from: stored).cropBars)
    }
}
