import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Dragging the progress bar")
struct ScrubTests {
    private let film: UInt64 = 100_000

    private func dragging(to fraction: Double) -> Scrub {
        var scrub = Scrub()
        _ = scrub.move(to: fraction, durationMs: film)
        return scrub
    }

    @Test func aTouchStartsADrag() {
        var scrub = Scrub()
        #expect(scrub.targetMs == nil)
        #expect(scrub.move(to: 0.25, durationMs: film) == 25_000)
        #expect(scrub.targetMs == 25_000)
    }

    @Test func theTargetFollowsTheFinger() {
        var scrub = dragging(to: 0.25)
        #expect(scrub.move(to: 0.5, durationMs: film) == 50_000)
        #expect(scrub.move(to: -1, durationMs: film) == 0)
        #expect(scrub.move(to: 2, durationMs: film) == film)
    }

    @Test func liftingGoesWhereTheFingerWasLifted() {
        var scrub = dragging(to: 0.25)
        #expect(scrub.end(at: 0.75, durationMs: film) == 75_000)
        #expect(scrub.targetMs == nil)
        // The gesture reports its end a second time, as a cancel.
        #expect(scrub.cancel() == nil)
    }

    @Test func aTakenAwayGestureGoesToTheLastPlaceShown() {
        var scrub = dragging(to: 0.4)
        #expect(scrub.cancel() == 40_000)
        #expect(scrub.targetMs == nil)
        #expect(scrub.move(to: 0.5, durationMs: film) == 50_000)
    }

    /// The bar leaving the screen and the app going to the background both
    /// cancel, and may both be reported.
    @Test func aBarThatGoesAwayEndsTheDragOnce() {
        var scrub = dragging(to: 0.6)
        #expect(scrub.cancel() == 60_000)
        #expect(scrub.cancel() == nil)
        #expect(scrub.targetMs == nil)
    }

    @Test(arguments: ["another film", "a failure", "a stop"])
    func aDroppedDragGoesNowhere(_ reason: String) {
        var scrub = dragging(to: 0.6)
        scrub.drop()
        #expect(scrub.targetMs == nil, "\(reason)")
        // The finger is still down on the bar of the next film.
        #expect(scrub.move(to: 0.9, durationMs: film) == nil)
        #expect(scrub.end(at: 0.9, durationMs: film) == nil)
        #expect(scrub.move(to: 0.1, durationMs: film) == 10_000)
    }

    @Test func aCancelAlsoEndsADroppedDrag() {
        var scrub = dragging(to: 0.6)
        scrub.drop()
        #expect(scrub.cancel() == nil)
        #expect(scrub.move(to: 0.2, durationMs: film) == 20_000)
    }

    @Test func droppingWithoutADragChangesNothing() {
        var scrub = Scrub()
        scrub.drop()
        #expect(scrub.move(to: 0.2, durationMs: film) == 20_000)
    }

    @Test(arguments: [UInt64?.none, 0])
    func thereIsNothingToDragWithoutADuration(_ duration: UInt64?) {
        var scrub = Scrub()
        #expect(scrub.move(to: 0.5, durationMs: duration) == nil)
        #expect(scrub.targetMs == nil)
        #expect(scrub.end(at: 0.5, durationMs: duration) == nil)
    }

    @Test func aShorterDurationPullsTheTargetIn() {
        var scrub = dragging(to: 0.8)
        scrub.durationChanged(50_000)
        #expect(scrub.targetMs == 50_000)
        scrub.durationChanged(200_000)
        #expect(scrub.targetMs == 50_000)
        #expect(scrub.end(at: 0.5, durationMs: 200_000) == 100_000)
    }

    @Test func aDurationThatIsLostDropsTheDrag() {
        var scrub = dragging(to: 0.8)
        scrub.durationChanged(nil)
        #expect(scrub.targetMs == nil)
        #expect(scrub.move(to: 0.5, durationMs: film) == nil)
    }

    @Test func positionsAlongTheBar() {
        #expect(Scrub.fraction(atX: 0, width: 220, inset: 10) == 0)
        #expect(Scrub.fraction(atX: 10, width: 220, inset: 10) == 0)
        #expect(Scrub.fraction(atX: 110, width: 220, inset: 10) == 0.5)
        #expect(Scrub.fraction(atX: 210, width: 220, inset: 10) == 1)
        #expect(Scrub.fraction(atX: 400, width: 220, inset: 10) == 1)
        #expect(Scrub.fraction(atX: 5, width: 0, inset: 10) == 0)
    }
}
