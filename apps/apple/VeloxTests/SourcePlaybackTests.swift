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

}

/// A list is read apart from the player's state, so its answers come late.
@Suite("Following the list")
struct QueueListingTests {
    private func listing() -> QueueListing<String> {
        QueueListing { String($0.prefix(1)) }
    }

    @Test func itIsReadWhenTheListOrTheOpenChanges() throws {
        var list = listing()
        let result1 = list.read()
        #expect(result1 == nil)
        let result2 = list.state(openId: 1, revision: 1, currentKey: "a")
        let first = try #require(result2)
        let result3 = list.state(openId: 1, revision: 1, currentKey: "a")
        #expect(result3 == nil)
        let result4 = list.state(openId: 1, revision: 2, currentKey: "a")
        let second = try #require(result4)
        #expect(second > first)
        let result5 = list.state(openId: 2, revision: 2, currentKey: "a")
        #expect(result5 != nil)
    }

    @Test func onlyTheNewestAnswerCounts() throws {
        var list = listing()
        let result6 = list.state(openId: 1, revision: 1, currentKey: "a")
        let old = try #require(result6)
        let result7 = list.read()
        let new = try #require(result7)
        let result8 = list.answer(["a old"], openId: 1, ticket: old)
        #expect(!result8)
        #expect(list.items.isEmpty)
        let result9 = list.answer(["a new"], openId: 1, ticket: new)
        #expect(result9)
        #expect(list.current == "a new")
    }

    @Test func anAnswerAboutAnotherOpenIsDropped() throws {
        var list = listing()
        let result10 = list.state(openId: 2, revision: 1, currentKey: "a")
        let ticket = try #require(result10)
        let result11 = list.answer(["a of the list before"], openId: 1, ticket: ticket)
        #expect(!result11)
        #expect(list.current == nil)
        list.reset()
        let result12 = list.answer(["a"], openId: 2, ticket: ticket)
        #expect(!result12)
        #expect(list.current == nil)
    }

    @Test func theItemBeforeStaysUntilTheNewKeyIsInTheList() throws {
        var list = listing()
        let result13 = list.state(openId: 1, revision: 1, currentKey: "a")
        let ticket = try #require(result13)
        list.answer(["a one", "b two"], openId: 1, ticket: ticket)
        _ = list.state(openId: 1, revision: 1, currentKey: "b")
        #expect(list.current == "b two")
        let result14 = list.state(openId: 1, revision: 2, currentKey: "c")
        let grown = try #require(result14)
        #expect(list.current == "b two")
        list.answer(["a one", "b two", "c three"], openId: 1, ticket: grown)
        #expect(list.current == "c three")
    }

    @Test func aNewListStartsEmpty() throws {
        var list = listing()
        let result15 = list.state(openId: 1, revision: 1, currentKey: "a")
        let ticket = try #require(result15)
        list.answer(["a one"], openId: 1, ticket: ticket)
        _ = list.state(openId: 2, revision: 1, currentKey: "a")
        #expect(list.current == nil && list.items.isEmpty)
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
