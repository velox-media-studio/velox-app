// The Mac app never uses the gesture machine, so the linker leaves it out of the
// app the Xcode tests run in. `swift test` and the iOS tests still run these.
#if canImport(VeloxPlayerLogic) || !os(macOS)
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Gestures on the picture")
struct PlayerGestureTests {
    typealias Machine = PlayerGestureMachine
    typealias Point = PlayerGestureMachine.Point

    /// An 800 × 400 page, ten minutes in of a twenty minute film.
    private func page(
        controls: Bool = true, locked: Bool = false, rate: Double = 1, duration: UInt64 = 1_200_000
    ) -> Machine.Context {
        Machine.Context(
            width: 800, height: 400, durationMs: duration, positionMs: 600_000, rate: rate,
            controlsVisible: controls, locked: locked)
    }

    private func tap(_ machine: inout Machine, x: Double, at time: Double, _ context: Machine.Context) -> [Machine.Action] {
        let point = Point(x: x, y: 200)
        return machine.down(point, at: time, context: context) + machine.up(point, at: time + 0.05)
    }

    private func drag(
        from: Point, to: Point, _ context: Machine.Context
    ) -> (moved: [Machine.Action], ended: [Machine.Action]) {
        var machine = Machine()
        _ = machine.down(from, at: 0, context: context)
        let moved = machine.move(to, at: 0.1)
        return (moved, machine.up(to, at: 0.2))
    }

    private func secondFinger(_ machine: inout Machine, at time: Double, _ context: Machine.Context) -> [Machine.Action] {
        let actions = machine.down(Point(x: 500, y: 200), at: time, context: context)
        machine.pinchBegan(distance: 100)
        return actions
    }

    @Test func spreadingTwoFingersFillsOnce() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page())
        #expect(secondFinger(&machine, at: 0.05, page()) == [])
        #expect(machine.pinchMoved(distance: 110) == [])
        #expect(machine.pinchMoved(distance: 120) == [.pinch(.fill)])
        #expect(machine.pinchMoved(distance: 60) == [])
        #expect(machine.up(Point(x: 300, y: 200), at: 0.3) == [])
        #expect(machine.tick(at: 2) == [])
    }

    @Test func drawingThemTogetherFits() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page())
        _ = secondFinger(&machine, at: 0.05, page())
        #expect(machine.pinchMoved(distance: 80) == [.pinch(.fit)])
    }

    @Test func aSecondFingerEndsTheSwipeAndTheHold() {
        var seeking = Machine()
        _ = seeking.down(Point(x: 400, y: 200), at: 0, context: page())
        _ = seeking.move(Point(x: 500, y: 200), at: 0.1)
        #expect(secondFinger(&seeking, at: 0.2, page()) == [.seekCancelled])
        #expect(seeking.move(Point(x: 600, y: 200), at: 0.3) == [])
        #expect(seeking.up(Point(x: 600, y: 200), at: 0.4) == [])

        var holding = Machine()
        _ = holding.down(Point(x: 400, y: 200), at: 0, context: page(rate: 1.5))
        _ = holding.tick(at: 0.5)
        #expect(secondFinger(&holding, at: 0.6, page()) == [.holdEnded(restore: 1.5)])
    }

    @Test func aSecondFingerIsNoDoubleTap() {
        var machine = Machine()
        _ = tap(&machine, x: 400, at: 0, page())
        _ = machine.down(Point(x: 400, y: 200), at: 0.1, context: page())
        _ = secondFinger(&machine, at: 0.12, page())
        #expect(machine.up(Point(x: 400, y: 200), at: 0.15) == [])
        #expect(machine.tick(at: 2) == [])
    }

    @Test func aLockedPageTakesNoPinch() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page(locked: true))
        _ = secondFinger(&machine, at: 0.05, page(locked: true))
        #expect(machine.pinchMoved(distance: 200) == [])
    }

    @Test func aTapShowsHiddenControlsAtOnce() {
        var machine = Machine()
        #expect(tap(&machine, x: 400, at: 0, page(controls: false)) == [.showControls])
        #expect(machine.tick(at: 1) == [])
    }

    @Test func aTapHidesVisibleControlsOnlyAfterAQuarterSecond() {
        var machine = Machine()
        #expect(tap(&machine, x: 400, at: 0, page()) == [])
        #expect(machine.nextDeadline == 0.3)
        #expect(machine.tick(at: 0.29) == [])
        #expect(machine.tick(at: 0.3) == [.hideControls])
        #expect(machine.tick(at: 2) == [])
    }

    @Test func aDoubleTapInTheMiddlePlaysOrPausesAndHidesNothing() {
        var machine = Machine()
        _ = tap(&machine, x: 400, at: 0, page())
        #expect(tap(&machine, x: 410, at: 0.15, page()) == [.togglePlayPause])
        #expect(machine.tick(at: 1) == [])
    }

    @Test func twoSlowTapsAreTwoSingleTaps() {
        var machine = Machine()
        _ = tap(&machine, x: 400, at: 0, page(controls: false))
        #expect(tap(&machine, x: 400, at: 0.4, page()) == [])
        #expect(machine.tick(at: 0.75) == [.hideControls])
    }

    @Test func doubleTapsAtTheSidesJumpAndKeepAdding() {
        var machine = Machine()
        _ = tap(&machine, x: 100, at: 0, page())
        #expect(tap(&machine, x: 100, at: 0.15, page()) == [.skip(seconds: -10, total: 10)])
        #expect(tap(&machine, x: 120, at: 0.6, page()) == [.skip(seconds: -10, total: 20)])
        #expect(tap(&machine, x: 90, at: 1.1, page()) == [.skip(seconds: -10, total: 30)])
        #expect(machine.tick(at: 2) == [])
        // After a pause the count starts again.
        #expect(tap(&machine, x: 100, at: 3, page()) == [])
        var forward = Machine()
        _ = tap(&forward, x: 700, at: 0, page())
        #expect(tap(&forward, x: 700, at: 0.15, page()) == [.skip(seconds: 10, total: 10)])
    }

    @Test func theSidesAreTheOuterThirtySixPercent() {
        for (x, expected) in [(287.0, -10), (513.0, 10)] {
            var machine = Machine()
            _ = tap(&machine, x: x, at: 0, page())
            #expect(tap(&machine, x: x, at: 0.15, page()) == [.skip(seconds: expected, total: 10)])
        }
        for x in [289.0, 511.0] {
            var machine = Machine()
            _ = tap(&machine, x: x, at: 0, page())
            #expect(tap(&machine, x: x, at: 0.15, page()) == [.togglePlayPause])
        }
    }

    @Test func nineCountsAsStillAndTenAsADrag() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page())
        #expect(machine.move(Point(x: 409, y: 200), at: 0.1) == [])
        #expect(machine.move(Point(x: 410, y: 200), at: 0.2) == [.seekMoved(targetMs: 606_000, offsetMs: 6_000)])
    }

    @Test func theWholeWidthIsFortyPercentOfTheFilm() {
        let result = drag(from: Point(x: 200, y: 200), to: Point(x: 600, y: 210), page())
        #expect(result.moved == [.seekMoved(targetMs: 840_000, offsetMs: 240_000)])
        #expect(result.ended == [.seekEnded(targetMs: 840_000)])
    }

    @Test func theWholeWidthIsNeverMoreThanTenMinutes() {
        let result = drag(from: Point(x: 600, y: 200), to: Point(x: 200, y: 200), page(duration: 7_200_000))
        #expect(result.moved == [.seekMoved(targetMs: 300_000, offsetMs: -300_000)])
    }

    @Test func aSeekStopsAtTheEnds() {
        let result = drag(from: Point(x: 21, y: 200), to: Point(x: 2000, y: 200), page(duration: 700_000))
        #expect(result.ended == [.seekEnded(targetMs: 700_000)])
    }

    @Test func theLeftHalfIsBrightnessAndTheRightVolume() {
        let left = drag(from: Point(x: 399, y: 300), to: Point(x: 399, y: 100), page())
        #expect(left.moved == [.brightnessBegan, .brightness(delta: 0.65)])
        #expect(left.ended == [])
        let right = drag(from: Point(x: 400, y: 100), to: Point(x: 400, y: 300), page())
        #expect(right.moved == [.volumeBegan, .volume(delta: -0.65)])
    }

    @Test func swipesFromTheEdgesAreLeftToTheSystem() {
        for start in [Point(x: 19, y: 200), Point(x: 781, y: 200), Point(x: 400, y: 19), Point(x: 400, y: 381)] {
            let across = drag(from: start, to: Point(x: start.x + 100, y: start.y), page())
            let down = drag(from: start, to: Point(x: start.x, y: start.y + 100), page())
            #expect(across.moved == [] && across.ended == [])
            #expect(down.moved == [] && down.ended == [])
        }
    }

    @Test func holdingPlaysTwiceAsFastUntilLifted() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 1, context: page(rate: 1.25))
        #expect(machine.nextDeadline == 1.45)
        #expect(machine.tick(at: 1.44) == [])
        #expect(machine.tick(at: 1.45) == [.holdBegan(rate: 2)])
        #expect(machine.move(Point(x: 600, y: 200), at: 2) == [])
        #expect(machine.up(Point(x: 600, y: 200), at: 3) == [.holdEnded(restore: 1.25)])
    }

    @Test func holdingWhenAlreadyFastPlaysThreeTimes() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page(rate: 2))
        #expect(machine.tick(at: 0.5) == [.holdBegan(rate: 3)])
        #expect(machine.cancel() == [.holdEnded(restore: 2)])
    }

    @Test func aDragDoesNotTurnIntoAHold() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page())
        _ = machine.move(Point(x: 450, y: 200), at: 0.1)
        #expect(machine.tick(at: 1) == [])
        #expect(machine.cancel() == [.seekCancelled])
    }

    @Test func aSecondFingerEndsTheSeek() {
        var machine = Machine()
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: page())
        _ = machine.move(Point(x: 450, y: 200), at: 0.1)
        #expect(machine.down(Point(x: 100, y: 200), at: 0.2, context: page()) == [.seekCancelled])
        #expect(machine.move(Point(x: 500, y: 200), at: 0.3) == [])
        #expect(machine.up(Point(x: 500, y: 200), at: 0.4) == [])
    }

    @Test func lockedOnlyOffersTheUnlockButton() {
        var machine = Machine()
        let locked = page(locked: true)
        #expect(tap(&machine, x: 100, at: 0, locked) == [.revealUnlock])
        #expect(tap(&machine, x: 100, at: 0.15, locked) == [.revealUnlock])
        #expect(machine.tick(at: 1) == [])
        _ = machine.down(Point(x: 400, y: 200), at: 2, context: locked)
        #expect(machine.tick(at: 3) == [])
        #expect(machine.move(Point(x: 600, y: 200), at: 3.1) == [])
        #expect(machine.up(Point(x: 600, y: 200), at: 3.2) == [])
    }

    @Test func withoutALengthThereIsNoSeekAndNoHold() {
        var machine = Machine()
        let empty = page(duration: 0)
        _ = machine.down(Point(x: 400, y: 200), at: 0, context: empty)
        #expect(machine.tick(at: 1) == [])
        #expect(machine.move(Point(x: 600, y: 200), at: 1.1) == [])
    }
}
#endif
