import Foundation
import Testing
@testable import Velox
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Opening files of a source")
struct SourceOpenTrackerTests {
    @Test func theAnswerOfTheCurrentOpenCounts() {
        var opens = SourceOpenTracker()
        let first = opens.begin()
        #expect(opens.finished(first, .opened) == .adopt)
        let second = opens.begin()
        #expect(opens.finished(second, .failed) == .report)
    }

    @Test func onlyTheLaterOfTwoQuickOpensIsShown() {
        var opens = SourceOpenTracker()
        let first = opens.begin()
        let second = opens.begin()
        #expect(opens.finished(first, .cancelled) == .ignore)
        #expect(opens.finished(first, .failed) == .ignore)
        #expect(opens.finished(first, .opened) == .ignore)
        #expect(opens.finished(second, .opened) == .adopt)
    }

    /// Closing while it connects shows no error page and leaves nothing playing.
    @Test func anAnswerAfterClosingIsDropped() {
        var opens = SourceOpenTracker()
        let ticket = opens.begin()
        opens.close()
        #expect(opens.finished(ticket, .cancelled) == .ignore)
        #expect(opens.finished(ticket, .failed) == .ignore)
        #expect(opens.finished(ticket, .opened) == .stop)
    }

    @Test func aLateAnswerDoesNotStopOtherMedia() {
        var opens = SourceOpenTracker()
        let ticket = opens.begin()
        opens.replaced()
        #expect(opens.finished(ticket, .opened) == .ignore)
    }

    @Test func anOvertakenOpenIsAskedForAgainOnlySoOften() {
        var opens = SourceOpenTracker()
        let ticket = opens.begin()
        for _ in 0..<3 {
            #expect(opens.finished(ticket, .cancelled) == .reopen)
        }
        #expect(opens.finished(ticket, .cancelled) == .report)
    }

    @Test func openingAgainStartsWherePlaybackGot() {
        var opens = SourceOpenTracker()
        _ = opens.begin()
        #expect(opens.restart(.resume) == .resume)
        #expect(opens.restart(.beginning) == .beginning)
        opens.reached(0)
        #expect(opens.restart(.beginning) == .beginning)
        opens.reached(42_000)
        #expect(opens.restart(.beginning) == .position(42_000))
        // Another file starts from what is asked again.
        _ = opens.begin()
        #expect(opens.restart(.resume) == .resume)
    }
}

@Suite("Why a file did not play")
struct PlaybackProblemTests {
    private let certificate = Certificate(
        sha256: "ab", subject: "nas", notBefore: "2026-01-01", notAfter: "2027-01-01")

    @Test func everyReasonHasItsOwnPage() {
        #expect(PlaybackProblem(.offline) == .offline)
        #expect(PlaybackProblem(.temporarilyUnavailable) == .offline)
        #expect(PlaybackProblem(.wrongPassword) == .wrongPassword)
        #expect(PlaybackProblem(.permissionDenied(account: "a")) == .permissionDenied)
        #expect(PlaybackProblem(.notFound) == .gone)
        #expect(PlaybackProblem(.sourceRemoved) == .gone)
        #expect(PlaybackProblem(.certificateChanged(expected: [], presented: certificate)) == .certificate)
        #expect(PlaybackProblem(.keychainLocked) == .keychain)
        #expect(PlaybackProblem(.keychainUnavailable) == .keychain)
        #expect(PlaybackProblem(.storage) == .other)
        #expect(PlaybackProblem(.other) == .other)
    }

    @Test func givingUpIsNotAProblem() {
        #expect(PlaybackProblem(.cancelled) == nil)
    }

    @Test func onlyAMissingFileCannotBeTriedAgain() {
        let others: [PlaybackProblem] = [
            .offline, .wrongPassword, .permissionDenied, .certificate, .keychain, .other,
        ]
        let stuck = others.filter { !$0.canRetry }
        #expect(stuck.isEmpty)
        #expect(!PlaybackProblem.gone.canRetry)
    }

    @Test(arguments: ["zh-Hans", "en"])
    func everyLineIsTranslated(language: String) {
        let locale = Locale(identifier: language)
        let all: [PlaybackProblem] = [
            .offline, .wrongPassword, .permissionDenied, .gone, .certificate, .keychain, .other,
        ]
        for problem in all {
            for line in [problem.title, problem.text] {
                let key = "s." + line.key
                #expect(L10n.string(key, locale: locale, table: "Sources") != key)
            }
        }
    }
}
