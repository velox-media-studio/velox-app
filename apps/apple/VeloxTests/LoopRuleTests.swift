import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the A-B loop and of stepping")
struct LoopRuleTests {
    private func press(
        _ press: LoopPress, at position: UInt64, _ loop: ABLoop = ABLoop(), duration: UInt64 = 60_000
    ) -> (loop: ABLoop, outcome: LoopOutcome) {
        LoopRules.press(press, at: position, loop: loop, durationMs: duration)
    }

    @Test func settingAKeepsOnlyABehindIt() {
        #expect(press(.a, at: 5000).loop == ABLoop(start: 5000))
        #expect(press(.a, at: 5000).outcome == .setA(5000))
        #expect(press(.a, at: 5000, ABLoop(start: 1000, end: 9000)).loop == ABLoop(start: 5000, end: 9000))
        #expect(press(.a, at: 9000, ABLoop(start: 1000, end: 9000)).loop == ABLoop(start: 9000))
        #expect(press(.a, at: 12_000, ABLoop(start: 1000, end: 9000)).loop == ABLoop(start: 12_000))
    }

    @Test func settingB() {
        #expect(press(.b, at: 8000).loop == ABLoop(start: 0, end: 8000))
        #expect(press(.b, at: 2000, ABLoop(start: 8000)).loop == ABLoop(start: 2000, end: 8000))
        #expect(press(.b, at: 8300, ABLoop(start: 8000)).loop == ABLoop(start: 8000, end: 9000))
        #expect(press(.b, at: 8000, ABLoop(start: 8000)).loop == ABLoop(start: 8000, end: 9000))
        #expect(press(.b, at: 7800, ABLoop(start: 8000)).loop == ABLoop(start: 7800, end: 8800))
        #expect(press(.b, at: 20_000, ABLoop(start: 8000, end: 12_000)).loop == ABLoop(start: 8000, end: 20_000))
        #expect(press(.b, at: 59_900, ABLoop(start: 59_500)).loop == ABLoop(start: 59_500, end: 60_000))
    }

    @Test func noRoomForBChangesNothing() {
        let loop = ABLoop(start: 60_000)
        let result = press(.b, at: 60_000, loop)
        #expect(result.loop == loop)
        #expect(result.outcome == .tooClose)
    }

    @Test func oneKeyGoesRound() {
        let first = press(.cycle, at: 3000).loop
        let second = press(.cycle, at: 6000, first).loop
        #expect(second == ABLoop(start: 3000, end: 6000))
        #expect(press(.cycle, at: 7000, second).outcome == .cleared)
        // Twice at once: the second press works on what the first one made.
        #expect(press(.cycle, at: 3000, first).loop == ABLoop(start: 3000, end: 4000))
    }

    @Test func callsComeInAnOrderTheCoreAccepts() {
        func calls(_ old: ABLoop, _ new: ABLoop) -> [LoopCall] { LoopRules.calls(from: old, to: new) }
        let loop = ABLoop(start: 2000, end: 4000)
        #expect(calls(ABLoop(), ABLoop(start: 1)) == [.start(1)])
        #expect(calls(ABLoop(), loop) == [.start(2000), .end(4000)])
        #expect(calls(loop, ABLoop()) == [.clear])
        #expect(calls(loop, loop) == [])
        #expect(calls(loop, ABLoop(start: 3000, end: 4000)) == [.start(3000)])
        #expect(calls(loop, ABLoop(start: 2000, end: 5000)) == [.end(5000)])
        #expect(calls(loop, ABLoop(start: 1000, end: 2000)) == [.start(1000), .end(2000)])
        #expect(calls(loop, ABLoop(start: 8000)) == [.clear, .start(8000)])
        #expect(calls(loop, ABLoop(start: 3000)) == [.clear, .start(3000)])
        #expect(calls(loop, ABLoop(start: 5000, end: 7000)) == [.clear, .start(5000), .end(7000)])
    }

    @Test func oneStepIsOnItsWayAtATime() {
        var pacer = FramePacer()
        func allows(_ position: UInt64, _ now: Double) -> Bool { pacer.allows(position: position, now: now) }
        let answers = [allows(1000, 0), allows(1000, 0.1), allows(1040, 0.2), allows(1040, 0.4), allows(1040, 0.5)]
        #expect(answers == [true, false, true, false, true])
    }

    @Test func tagsStayApartAndInside() {
        func centres(_ a: Double, _ b: Double) -> [Double] {
            let both = LoopTags.centres(a: a, b: b, barWidth: 300)
            return [both.a, both.b ?? -1]
        }
        #expect(centres(50, 200) == [50, 200])
        #expect(centres(100, 104) == [92, 112])
        #expect(centres(0, 2) == [9, 29])
        #expect(centres(299, 300) == [271, 291])
        #expect(LoopTags.centres(a: 300, b: nil, barWidth: 300).a == 291)
    }
}
