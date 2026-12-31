import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

nonisolated private final class Session: PlayerLifecycleTarget {
    private let lock = NSLock()
    nonisolated(unsafe) private var heard: [String] = []
    var calls: [String] { lock.withLock { heard } }
    private func hear(_ call: String) { lock.withLock { heard.append(call) } }
    func onBackground() throws { hear("background") }
    func onForeground() throws { hear("foreground") }
    func onNetworkChanged() { hear("network") }
}

struct PlayerLifecycleTests {
    @Test(arguments: [
        (PlayerLifecycleEvent.background, "background"),
        (PlayerLifecycleEvent.foreground, "foreground"),
        (PlayerLifecycleEvent.networkChanged, "network"),
    ])
    func eachEventIsOneCall(event: PlayerLifecycleEvent, call: String) {
        let session = Session()
        event.send(to: session)
        #expect(session.calls == [call])
    }
}

@Suite("Player error classification")
struct PlayerErrorClassificationTests {
    @Test func classifiesKnownMessages() {
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "File not found.") == .fileNotFound)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "Permission denied.") == .permissionDenied)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "Only local files are supported.") == .other)
        #expect(PlayerErrorClassifier.category(kind: .unsupportedFormat, code: -17, message: "Failed to recognize file format.") == .unsupportedFormat)
        #expect(PlayerErrorClassifier.category(kind: .sourceUnavailable, code: -13, message: "Failed to open /tmp/x.mp4.") == .openFailed)
        // What mpv says when it cannot reach what it was given.
        #expect(PlayerErrorClassifier.category(kind: .sourceUnavailable, code: -13, message: "loading failed") == .openFailed)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "Invalid data found when processing input") == .damagedFile)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "Incomplete file") == .damagedFile)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "No decoder for codec") == .unsupportedFormat)
        #expect(PlayerErrorClassifier.category(kind: nil, code: 0, message: "something else") == .other)
    }

    @Test func keepsRawDetail() {
        let presentation = PlayerErrorClassifier.presentation(
            kind: nil,
            code: 0,
            message: "Permission denied."
        )
        #expect(presentation.category == .permissionDenied)
        #expect(presentation.detail == "Permission denied.")
    }
}
