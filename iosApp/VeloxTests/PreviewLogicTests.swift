import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

// Until the player page uses this, the app the Xcode tests link against leaves
// it out, so these run under `swift test` only.
#if canImport(VeloxPlayerLogic)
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
}
#endif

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
        let answer1 = deliver(1, to: &shelf)
        #expect(answer1)
        let answer2 = shelf.receive()
        #expect(!answer2)
        #expect(shelf.picture == 1)
        let answer3 = deliver(2, to: &shelf)
        #expect(answer3)
        #expect(shelf.picture == 2)
    }

    @Test func onlyTheNewestWaits() {
        var shelf = shelf()
        let generation = shelf.mailbox.generation
        let answer4 = shelf.mailbox.put(1, openId: 7, generation: generation)
        #expect(answer4)
        let answer5 = shelf.mailbox.put(2, openId: 7, generation: generation)
        #expect(!answer5)
        let answer6 = shelf.receive()
        #expect(answer6)
        #expect(shelf.picture == 2)
        let answer7 = shelf.mailbox.put(3, openId: 7, generation: generation)
        #expect(answer7)
    }

    @Test func anotherOpensPictureIsRefused() {
        var shelf = shelf()
        let answer8 = deliver(1, openId: 6, to: &shelf)
        #expect(!answer8)
        #expect(shelf.picture == nil)
    }

    @Test func theNextEpisodeNeverShowsTheLastOnes() {
        var shelf = shelf()
        let answer9 = deliver(1, to: &shelf)
        #expect(answer9)
        // Still being decoded when the list moves on, under the same open.
        let begun = shelf.mailbox.generation
        shelf.follow(.init(openId: 7, itemKey: "b"))
        #expect(shelf.picture == nil)
        let answer10 = shelf.mailbox.put(2, openId: 7, generation: begun)
        #expect(!answer10)
        let answer11 = shelf.receive()
        #expect(!answer11)
    }

    @Test func aStopAndANewDragClearIt() {
        var shelf = shelf()
        let answer12 = deliver(1, to: &shelf)
        #expect(answer12)
        shelf.follow(.init(openId: 7, itemKey: "a"))
        #expect(shelf.picture == 1)
        shelf.clear()
        #expect(shelf.picture == nil)
        let answer13 = deliver(2, to: &shelf)
        #expect(answer13)
        shelf.follow(nil)
        #expect(shelf.picture == nil)
        let answer14 = deliver(3, to: &shelf)
        #expect(!answer14)
    }

    @Test func picturesAreFetchedAheadOnlyWhenItCostsLittle() {
        #expect(PreviewRules.fetchesAhead(local: true, metered: true, lowPower: false, hot: false))
        #expect(PreviewRules.fetchesAhead(local: false, metered: false, lowPower: false, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: false, metered: true, lowPower: false, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: true, metered: false, lowPower: true, hot: false))
        #expect(!PreviewRules.fetchesAhead(local: true, metered: false, lowPower: false, hot: true))
    }
}
