// Until the player page uses this, the app the Xcode tests link against leaves
// it out, so these run under `swift test` only.
#if canImport(VeloxPlayerLogic)
import Testing
@testable import VeloxPlayerLogic

@Suite("Where a drag on the bar points")
struct ScrubDragTests {
    /// A track 800 points long, playback at its middle.
    private func drag(_ moves: (x: Double, lift: Double)...) -> ScrubDrag {
        var drag = ScrubDrag(origin: 0.5)
        for move in moves { drag.move(x: move.x, lift: move.lift, length: 800) }
        return drag
    }

    @Test func atFullSpeedThePlaceIsUnderTheFinger() {
        #expect(drag((200, 0)).fraction == 0.25)
        #expect(drag((200, 0), (600, 30)).fraction == 0.75)
    }

    @Test func liftingSlowsInThreeSteps() {
        #expect(drag((200, 59)).speed == 1)
        #expect(drag((200, 0), (200, 60)).speed == 0.5)
        #expect(drag((200, 0), (200, 120)).speed == 0.25)
        #expect(drag((200, 0), (200, 180)).speed == 0.1)
    }

    @Test func theFasterSpeedNeedsSixPointsBack() {
        #expect(drag((200, 0), (200, 60), (200, 54)).speed == 0.5)
        #expect(drag((200, 0), (200, 60), (200, 53)).speed == 1)
        #expect(drag((200, 0), (200, 200), (200, 0)).speed == 1)
    }

    @Test func aSlowDragAddsUpTheFingersMovement() {
        #expect(drag((200, 0), (200, 130)).fraction == 0.25)
        #expect(drag((200, 0), (200, 130), (280, 130)).fraction == 0.275)
    }

    @Test func changingSpeedNeverMovesThePlace() {
        var drag = drag((200, 0), (200, 70), (280, 70))
        #expect(drag.fraction == 0.3)
        drag.move(x: 280, lift: 0, length: 800)
        #expect(drag.speed == 1)
        #expect(drag.fraction == 0.3)
        drag.move(x: 360, lift: 0, length: 800)
        #expect(abs(drag.fraction - 0.4) < 1e-9)
    }

    @Test func bothEndsStopTheDrag() {
        #expect(drag((-50, 0)).fraction == 0)
        #expect(drag((900, 0)).fraction == 1)
        // Back from the end at once, without first making up what went past.
        let back = drag((200, 0), (200, 70), (2_000, 70), (1_920, 70))
        #expect(abs(back.fraction - 0.95) < 1e-9)
    }

    @Test func nearTheOldPlaceItSticks() {
        #expect(drag((407, 0)).snapped)
        #expect(drag((407, 0)).fraction == 0.5)
        #expect(!drag((408, 0)).snapped)
    }

    @Test func aSlowDragSticksByTheSameFingerDistance() {
        // At a tenth, 7 points of finger are 0.7 points of bar.
        let near = drag((400, 0), (400, 200), (407, 200))
        #expect(near.snapped)
        #expect(!drag((400, 0), (400, 200), (408.5, 200)).snapped)
    }

    @Test func aSwipeOfTheWholeWidthIsFourTenthsOfTheFilm() {
        let swipe = SwipeSeek.target(dx: 400, width: 400, positionMs: 60_000, durationMs: 1_000_000)
        #expect(swipe.targetMs == 460_000)
        #expect(!swipe.snapped)
        let long = SwipeSeek.target(dx: -400, width: 400, positionMs: 700_000, durationMs: 7_200_000)
        #expect(long.targetMs == 100_000)
    }

    @Test func aShortSwipeIsNoSwipe() {
        let swipe = SwipeSeek.target(dx: -7.9, width: 400, positionMs: 60_000, durationMs: 1_000_000)
        #expect(swipe.snapped)
        #expect(swipe.targetMs == 60_000)
    }
}
#endif
