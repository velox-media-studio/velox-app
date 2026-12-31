import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Where the small picture goes")
struct PreviewPlacementTests {
    /// A phone held sideways with the bar near the bottom.
    private func input(
        fraction: Double = 0.5, finger: PlayerGestureMachine.Point? = .init(x: 422, y: 298),
        device: PreviewPlacement.Device = .phone, hasMarks: Bool = false, hasPicture: Bool = true
    ) -> PreviewPlacement.Input {
        PreviewPlacement.Input(
            device: device, upright: false, width: 844, height: 390, barMinX: 72, barWidth: 700,
            barBottom: 300, fraction: fraction, finger: finger, hasMarks: hasMarks,
            captionHeight: 40, hasPicture: hasPicture)
    }

    @Test func itStandsClearOfTheFinger() {
        let place = PreviewPlacement.place(input())
        #expect(place.centerX == 422)
        // 40 above a finger 2 points above the bar's bottom edge.
        #expect(place.bottom == 258)
        #expect(place.side == 0)
    }

    @Test func aRestingMouseLeavesTheShortGap() {
        #expect(PreviewPlacement.place(input(finger: nil, device: .desk)).bottom == 278)
        #expect(PreviewPlacement.place(input(finger: nil, device: .desk, hasMarks: true)).bottom == 264)
        let pressed = PreviewPlacement.place(input(finger: .init(x: 422, y: 290), device: .desk))
        #expect(pressed.bottom == 274)
    }

    @Test func itStaysWithinTheEndsOfTheBar() {
        #expect(PreviewPlacement.place(input(fraction: 0)).centerX == 72 + 95)
        #expect(PreviewPlacement.place(input(fraction: 1)).centerX == 772 - 95)
    }

    @Test func withNoRoomAboveItMovesBesideTheFinger() {
        let finger = PlayerGestureMachine.Point(x: 300, y: 140)
        let place = PreviewPlacement.place(input(finger: finger))
        #expect(place.side == 1)
        #expect(place.centerX == 300 + 36 + 95)
        // Level with the finger: a block of 152.875 around y 140.
        #expect(abs(place.bottom - (140 + 152.875 / 2)) < 1e-9)
        let right = PreviewPlacement.place(input(finger: .init(x: 600, y: 140)))
        #expect(right.side == -1)
    }

    @Test func aChosenSideIsKeptWhileItHasRoom() {
        let finger = PlayerGestureMachine.Point(x: 500, y: 140)
        #expect(PreviewPlacement.place(input(finger: finger)).side == -1)
        #expect(PreviewPlacement.place(input(finger: finger), previous: 1).side == 1)
        let farRight = PlayerGestureMachine.Point(x: 700, y: 140)
        #expect(PreviewPlacement.place(input(finger: farRight), previous: 1).side == -1)
    }

    @Test func theTimeAloneNeedsLessRoom() {
        let finger = PlayerGestureMachine.Point(x: 300, y: 140)
        #expect(PreviewPlacement.place(input(finger: finger, hasPicture: false)).side == 0)
    }

    @Test func aTurnedPictureFitsInsideTheBox() {
        let flat = PreviewPlacement.fitted(
            width: 320, height: 180, rotation: 0, boxWidth: 192, boxHeight: 108)
        #expect(flat.width == 192 && flat.height == 108)
        let turned = PreviewPlacement.fitted(
            width: 320, height: 180, rotation: 270, boxWidth: 192, boxHeight: 108)
        #expect(abs(turned.width - 108) < 1e-9 && abs(turned.height - 60.75) < 1e-9)
    }

    @Test func aStretchedFilmCoversTheWindowAndIsNotCut() {
        let window = CGSize(width: 800, height: 400)
        func drawn(_ fit: PictureFit, scale: Double = 1) -> CGRect {
            PreviewPlacement.drawn(
                picture: CGSize(width: 400, height: 400), window: window, fit: fit,
                scale: scale, offsetX: 0, offsetY: 0)
        }
        #expect(drawn(.fit) == CGRect(x: 200, y: 0, width: 400, height: 400))
        #expect(drawn(.fill) == CGRect(x: 0, y: -200, width: 800, height: 800))
        #expect(drawn(.stretch) == CGRect(x: 0, y: 0, width: 800, height: 400))
        #expect(drawn(.stretch, scale: 2) == CGRect(x: -400, y: -200, width: 1600, height: 800))

        let filled = PreviewPlacement.fitted(
            width: 400, height: 400, rotation: 90, boxWidth: 800, boxHeight: 400, stretched: true)
        #expect(filled.width == 400 && filled.height == 800)
    }
}

@Suite("Which picture the bar shows")
struct PreviewShelfTests {
    private func shelf() -> PreviewShelf<Int> {
        var shelf = PreviewShelf<Int>()
        shelf.follow(.init(openId: 7, itemKey: "a"))
        return shelf
    }

    private func deliver(_ picture: Int, openId: UInt64 = 7, to shelf: inout PreviewShelf<Int>) -> Bool {
        _ = shelf.mailbox.put(picture, openId: openId, generation: shelf.mailbox.generation)
        return shelf.receive()
    }

    @Test func theLastPictureStaysUntilTheNext() {
        var shelf = shelf()
        #expect(shelf.picture == nil)
        let firstShows = deliver(1, to: &shelf)
        #expect(firstShows)
        let shownTwice = shelf.receive()
        #expect(!shownTwice)
        #expect(shelf.picture == 1)
        let nextShows = deliver(2, to: &shelf)
        #expect(nextShows)
        #expect(shelf.picture == 2)
    }

    @Test func onlyTheNewestWaits() {
        var shelf = shelf()
        let generation = shelf.mailbox.generation
        let firstAsksForATake = shelf.mailbox.put(1, openId: 7, generation: generation)
        #expect(firstAsksForATake)
        let secondAsksToo = shelf.mailbox.put(2, openId: 7, generation: generation)
        #expect(!secondAsksToo)
        let takenOnce = shelf.receive()
        #expect(takenOnce)
        #expect(shelf.picture == 2)
        let asksAgain = shelf.mailbox.put(3, openId: 7, generation: generation)
        #expect(asksAgain)
    }

    @Test func anotherOpensPictureIsRefused() {
        var shelf = shelf()
        let otherOpenShows = deliver(1, openId: 6, to: &shelf)
        #expect(!otherOpenShows)
        #expect(shelf.picture == nil)
    }

    @Test func theNextEpisodeNeverShowsTheLastOnes() {
        var shelf = shelf()
        let beforeTheMoveShows = deliver(1, to: &shelf)
        #expect(beforeTheMoveShows)
        // Still being decoded when the list moves on, under the same open.
        let begun = shelf.mailbox.generation
        shelf.follow(.init(openId: 7, itemKey: "b"))
        #expect(shelf.picture == nil)
        let lateOneAsks = shelf.mailbox.put(2, openId: 7, generation: begun)
        #expect(!lateOneAsks)
        let lateOneShows = shelf.receive()
        #expect(!lateOneShows)
    }

    @Test func aStopAndANewDragClearIt() {
        var shelf = shelf()
        let shownBeforeTheStop = deliver(1, to: &shelf)
        #expect(shownBeforeTheStop)
        shelf.follow(.init(openId: 7, itemKey: "a"))
        #expect(shelf.picture == 1)
        shelf.clear()
        #expect(shelf.picture == nil)
        let shownAfterClear = deliver(2, to: &shelf)
        #expect(shownAfterClear)
        shelf.follow(nil)
        #expect(shelf.picture == nil)
        let shownAfterStop = deliver(3, to: &shelf)
        #expect(!shownAfterStop)
    }

    @Test func picturesAreFetchedAheadOnlyWhenItCostsLittle() {
        #expect(PreviewRules.fetchesAhead(local: true, metered: true, lowPower: false, hot: false))
        #expect(PreviewRules.fetchesAhead(local: false, metered: false, lowPower: false, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: false, metered: true, lowPower: false, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: true, metered: false, lowPower: true, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: true, metered: false, lowPower: false, hot: true))
    }

    @Test func onlyTheNewestRequestWaits() {
        let wanted = LatestValue<Int>()
        let firstNeedsAQueuePlace = wanted.put(1)
        #expect(firstNeedsAQueuePlace)
        let secondNeedsOne = wanted.put(2)
        #expect(!secondNeedsOne)
        #expect(wanted.take() == 2)
        #expect(wanted.take() == nil)
        let laterNeedsOne = wanted.put(3)
        #expect(laterNeedsOne)
    }
}
