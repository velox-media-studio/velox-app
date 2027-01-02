import Testing

#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

struct ScrubLandingTests {
    private let film: UInt64 = 7_200_000

    private func release(
        finger: UInt64, picture: UInt64?, origin: UInt64 = 60_000, msPerPoint: Double = 10_000
    ) -> ScrubRelease {
        ScrubRelease.decide(
            fingerMs: finger, pictureMs: picture, originMs: origin, durationMs: film, msPerPoint: msPerPoint)
    }

    @Test func aCloseEnoughPictureIsWherePlaybackStarts() {
        let landing = release(finger: 600_000, picture: 598_000)
        #expect(landing == ScrubRelease(seekMs: 598_001, shownMs: 598_000, onPicture: true))
    }

    @Test func aPictureTooFarOffLeavesTheFingersPlace() {
        let landing = release(finger: 600_000, picture: 606_000)
        #expect(landing == ScrubRelease(seekMs: 600_000, shownMs: 600_000, onPicture: false))
    }

    @Test func neverMoreThanFiveSecondsOff() {
        #expect(release(finger: 600_000, picture: 595_000).onPicture)
        #expect(!release(finger: 600_000, picture: 594_999).onPicture)
    }

    @Test(arguments: [1.0, 0.5, 0.25, 0.1])
    func threePointsAtEverySpeed(speed: Double) {
        let msPerPoint = 1_000 * speed
        let allowed = UInt64(3 * msPerPoint)
        #expect(release(finger: 600_000, picture: 600_000 - allowed, msPerPoint: msPerPoint).onPicture)
        #expect(!release(finger: 600_000, picture: 600_000 - allowed - 1, msPerPoint: msPerPoint).onPicture)
    }

    @Test func aSwipeGoesByItsOwnScale() {
        // Ten minutes over a screen 400 points wide: 1.5 s a point.
        let msPerPoint = SwipeSeek.msPerPoint(width: 400, durationMs: film)
        #expect(msPerPoint == 1_500)
        #expect(release(finger: 600_000, picture: 595_500, msPerPoint: msPerPoint).onPicture)
        #expect(!release(finger: 600_000, picture: 595_000 - 1, msPerPoint: msPerPoint).onPicture)
    }

    @Test func aFewSecondsForwardDoNotFallBack() {
        // The keyframe shown is where the drag began.
        #expect(!release(finger: 63_000, picture: 60_000).onPicture)
        #expect(release(finger: 63_000, picture: 62_400).onPicture)
        // Backwards just as well.
        #expect(!release(finger: 57_000, picture: 60_000).onPicture)
    }

    @Test func theEndsGoByTheFinger() {
        #expect(!release(finger: 0, picture: 0).onPicture)
        #expect(!release(finger: film, picture: film - 40).onPicture)
    }

    @Test func withoutAPictureNothingChanges() {
        #expect(release(finger: 600_000, picture: nil) == ScrubRelease(
            seekMs: 600_000, shownMs: 600_000, onPicture: false))
    }

    @Test func aTransportStreamIsNotPromisedTheFrame() {
        #expect(!ScrubRelease.seeksToTheFrame(path: "/films/a.M2TS"))
        #expect(!ScrubRelease.seeksToTheFrame(path: "a.ts"))
        #expect(ScrubRelease.seeksToTheFrame(path: "/films/a.mkv"))
        #expect(ScrubRelease.seeksToTheFrame(path: ""))
    }

    /// Moves at the given times to the given places, then a lift.
    private func lift(_ moves: [(at: Double, x: Double)], at: Double) -> Int? {
        var filter = LiftFilter<Int>()
        for (index, move) in moves.enumerated() {
            filter.moved(at: move.at, x: move.x, y: 0, before: index - 1)
        }
        return filter.lifted(at: at)
    }

    @Test func aSlipAsTheFingerLiftsIsTakenBack() {
        #expect(lift([(0, 100), (0.1, 200), (0.5, 202), (0.55, 203)], at: 0.58) == 1)
    }

    @Test func aRealMoveIsKept() {
        // Too far.
        #expect(lift([(0, 100), (0.1, 200), (0.5, 205)], at: 0.52) == nil)
        // Went on for too long.
        #expect(lift([(0, 100), (0.1, 200), (0.5, 201), (0.6, 202)], at: 0.65) == nil)
        // No rest before it.
        #expect(lift([(0, 100), (0.1, 200), (0.3, 202)], at: 0.32) == nil)
        // Nothing moved since the rest.
        #expect(lift([(0, 100), (0.1, 200), (0.5, 200)], at: 0.52) == nil)
    }
}
