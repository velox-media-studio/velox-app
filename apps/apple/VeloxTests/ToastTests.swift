import Testing
@testable import Velox

@MainActor
struct ToastTests {
    @Test func aShortLineLeavesSoonAndALongOneStaysLonger() {
        #expect(ToastMessage(String(repeating: "字", count: 14)).duration() == 2.2)
        #expect(ToastMessage(String(repeating: "字", count: 15)).duration() == 3.5)
        #expect(ToastMessage("字幕").duration(voiceOver: true) == 2.2)
    }

    @Test func aButtonGetsMoreTimeAndMoreStillWithVoiceOver() {
        let toast = ToastMessage("已移出媒体库，文件不动", kind: .success, undo: {})
        #expect(toast.duration() == 6)
        #expect(toast.duration(voiceOver: true) == 20)
    }

    @Test func theKindIsWhatTheCallerSays() {
        #expect(ToastMessage("这种文件放不了").kind == .plain)
        #expect(ToastMessage("好了", kind: .problem).kind == .problem)
    }

    @Test func theSameWordsSaidAgainAreANewToast() {
        let first = ToastMessage("离线", kind: .problem)
        let again = ToastMessage("离线", kind: .problem)
        #expect(first != again)
        #expect(first == first)
    }
}
