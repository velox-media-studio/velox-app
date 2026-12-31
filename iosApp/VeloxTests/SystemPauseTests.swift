import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Stops made by the system")
struct SystemPauseTests {
    private var rules = SystemPauseRules()

    private mutating func send(_ event: SystemPauseRules.Event) -> SystemPauseRules.Action? {
        rules.handle(event)
    }

    private mutating func call(playing: Bool = true, at time: Double = 10) -> SystemPauseRules.Action? {
        send(.interruptionBegan(.otherSound, playing: playing, at: time))
    }

    private mutating func over(resume: Bool = true) -> SystemPauseRules.Action? {
        send(.interruptionEnded(shouldResume: resume))
    }

    /// Answers an activation and says what follows.
    private mutating func answer(
        _ action: SystemPauseRules.Action?, _ succeeded: Bool = true,
        sourceLocation: SourceLocation = #_sourceLocation
    ) -> SystemPauseRules.Action? {
        guard case .activate(let ticket) = action else {
            Issue.record("no activation asked: \(String(describing: action))", sourceLocation: sourceLocation)
            return nil
        }
        return send(.activated(ticket: ticket, succeeded: succeeded))
    }

    @Test mutating func aCallPausesAndItsEndResumesAfterActivating() {
        #expect(call() == .pause)
        let asked = over()
        #expect(answer(asked) == .play)
    }

    @Test mutating func aFilmAlreadyPausedIsLeftAlone() {
        #expect(call(playing: false) == nil)
        #expect(over() == nil)
    }

    @Test mutating func noResumeWithoutShouldResume() {
        _ = call()
        #expect(over(resume: false) == nil)
        // And the stop is forgotten for any later end.
        #expect(over() == nil)
    }

    @Test mutating func aFailedActivationStaysPaused() {
        _ = call()
        let asked = over()
        #expect(answer(asked, false) == nil)
        #expect(over() == nil)
    }

    @Test mutating func aLateNoticeAboutSuspensionDoesNothing() {
        #expect(send(.interruptionBegan(.wasSuspended, playing: true, at: 10)) == nil)
        #expect(!rules.interrupted)
        #expect(send(.userPlay) == .play)
    }

    @Test func theSystemsReasons() {
        #expect(SystemPauseRules.Interruption(reason: nil) == .otherSound)
        #expect(SystemPauseRules.Interruption(reason: 0) == .otherSound)
        #expect(SystemPauseRules.Interruption(reason: 1) == .wasSuspended)
        #expect(SystemPauseRules.Interruption(reason: 2) == .otherSound)
        #expect(SystemPauseRules.Interruption(reason: 4) == .outputLost)
    }

    @Test mutating func playDuringACallNeedsTheSession() {
        _ = call()
        let refused = send(.userPlay)
        #expect(answer(refused, false) == .sayCannotPlay)
        #expect(rules.interrupted)
        let again = send(.userPlay)
        #expect(answer(again) == .play)
        #expect(over() == nil)
    }

    @Test mutating func playAfterACallWithoutResumeStillActivates() {
        _ = call()
        _ = over(resume: false)
        let asked = send(.userPlay)
        #expect(answer(asked) == .play)
        #expect(send(.userPlay) == .play)
    }

    @Test mutating func pressingPauseDuringACallCancelsTheResume() {
        _ = call()
        #expect(send(.userPause) == .pause)
        #expect(over() == nil)
    }

    @Test mutating func pressingPauseWhileActivatingWins() {
        _ = call()
        guard case .activate(let ticket) = over() else { return }
        _ = send(.userPause)
        #expect(send(.activated(ticket: ticket, succeeded: true)) == nil)
    }

    @Test mutating func anotherFilmDuringACallIsNotStarted() {
        _ = call()
        _ = send(.mediaChanged)
        #expect(over() == nil)
    }

    @Test mutating func closingDuringACallEndsIt() {
        _ = call()
        _ = send(.mediaChanged)
        #expect(over() == nil)
        #expect(send(.enteredForeground) == nil)
    }

    @Test mutating func closingWhileActivatingEndsIt() {
        _ = call()
        guard case .activate(let ticket) = over() else { return }
        _ = send(.mediaChanged)
        #expect(send(.activated(ticket: ticket, succeeded: true)) == nil)
    }

    @Test mutating func twoCallsInARow() {
        _ = call()
        #expect(call(playing: false) == nil)
        let asked = over()
        #expect(answer(asked) == .play)
        _ = call()
        let second = over()
        #expect(answer(second) == .play)
    }

    @Test mutating func aSecondCallWhileActivatingKeepsTheResume() {
        _ = call()
        guard case .activate(let ticket) = over() else { return }
        _ = call(playing: false)
        #expect(send(.activated(ticket: ticket, succeeded: true)) == nil)
        let asked = over()
        #expect(answer(asked) == .play)
    }

    @Test mutating func unpluggingPausesForGood() {
        #expect(send(.outputLost(playing: true)) == .pause)
        #expect(over() == nil)
        #expect(send(.outputLost(playing: false)) == nil)
    }

    @Test mutating func unpluggingDuringACallCancelsTheResume() {
        _ = call()
        _ = send(.outputLost(playing: false))
        #expect(over() == nil)
    }

    @Test mutating func anInterruptionForALostOutputDoesNotResume() {
        #expect(send(.interruptionBegan(.outputLost, playing: true, at: 10)) == .pause)
        #expect(over() == nil)
        let asked = send(.userPlay)
        #expect(answer(asked) == .play)
    }

    @Test mutating func leavingPausesAndComingBackDoesNotResume() {
        #expect(send(.enteredBackground(playing: true, at: 10)) == .pause)
        #expect(send(.enteredForeground) == nil)
        let asked = send(.userPlay)
        #expect(answer(asked) == .play)
    }

    @Test mutating func aCallThenLeavingResumesOnReturn() {
        _ = call()
        _ = send(.enteredBackground(playing: false, at: 11))
        #expect(over() == nil)
        let asked = send(.enteredForeground)
        #expect(answer(asked) == .play)
    }

    @Test mutating func leavingJustBeforeTheCallCountsAsTheCall() {
        _ = send(.enteredBackground(playing: true, at: 10))
        _ = call(playing: false, at: 11)
        #expect(over() == nil)
        let asked = send(.enteredForeground)
        #expect(answer(asked) == .play)
    }

    @Test mutating func aCallLongAfterLeavingDoesNotStartTheFilm() {
        _ = send(.enteredBackground(playing: true, at: 10))
        _ = call(playing: false, at: 60)
        #expect(over() == nil)
        #expect(send(.enteredForeground) == nil)
    }

    @Test mutating func leavingWhileActivatingWaitsForTheReturn() {
        _ = call()
        guard case .activate(let ticket) = over() else { return }
        _ = send(.enteredBackground(playing: false, at: 20))
        #expect(send(.activated(ticket: ticket, succeeded: true)) == nil)
        let asked = send(.enteredForeground)
        #expect(answer(asked) == .play)
    }

    @Test mutating func unpluggingWhileAwayCancelsTheResume() {
        _ = call()
        _ = send(.enteredBackground(playing: false, at: 11))
        _ = over()
        _ = send(.outputLost(playing: false))
        #expect(send(.enteredForeground) == nil)
    }

    @Test mutating func whatStartsByItselfWhileStoppedIsPaused() {
        #expect(send(.playerRunning) == nil)
        _ = send(.enteredBackground(playing: false, at: 10))
        #expect(send(.playerRunning) == .pause)
        _ = send(.enteredForeground)
        #expect(send(.playerRunning) == nil)
        _ = call(playing: false)
        #expect(send(.playerRunning) == .pause)
    }

    @Test mutating func aFilmOpenedAfterACallThatNeverEndedPlays() {
        _ = call()
        _ = send(.mediaChanged)
        let asked = send(.playerRunning)
        #expect(send(.playerRunning) == nil)
        #expect(answer(asked) == .play)
        #expect(!rules.interrupted)
        #expect(send(.playerRunning) == nil)
    }

    @Test mutating func aFilmOpenedDuringACallStopsAndSaysSo() {
        _ = call()
        _ = send(.mediaChanged)
        let asked = send(.playerRunning)
        #expect(answer(asked, false) == .sayCannotPlay)
        #expect(send(.playerRunning) == .pause)
        #expect(over() == nil)
    }

    @Test func onlyAPictureInMotionKeepsTheScreenOn() {
        #expect(SystemPauseRules.keepsDisplayAwake(running: true, hasPicture: true))
        #expect(!SystemPauseRules.keepsDisplayAwake(running: false, hasPicture: true))
        #expect(!SystemPauseRules.keepsDisplayAwake(running: true, hasPicture: false))
    }
}
