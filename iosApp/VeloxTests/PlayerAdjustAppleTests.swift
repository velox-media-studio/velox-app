// The A-B loop, frame steps and the end of a list with the real core and
// player. macOS only, like the other list tests.
#if os(macOS)
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

private let english = Locale(identifier: "en")

extension SharedPlayerTests.SourcePlayAppleTests {
    @MainActor
    @Suite("Adjusting what plays")
    struct PlayerAdjustAppleTests {
        private static let show = "Harbor Lights/Season 01"

        private func until(_ what: String, seconds: Double = 20, _ condition: () -> Bool) async throws {
            let deadline = Date().addingTimeInterval(seconds)
            while !condition() {
                guard Date() < deadline else {
                    let player = PlayerModel.shared
                    Issue.record("timed out: \(what), status \(player.status), at \(player.position.positionMs), error \(String(describing: player.errorInfo)), source \(String(describing: player.sourceFailure)), connection \(player.connection)")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(20))
            }
        }

        private func press(_ press: LoopPress) async -> LoopOutcome {
            await withCheckedContinuation { continuation in
                PlayerModel.shared.pressLoop(press) { continuation.resume(returning: $0) }
            }
        }

        private func seek(_ milliseconds: UInt64) async throws {
            let player = PlayerModel.shared
            player.seek(to: milliseconds)
            try await until("at \(milliseconds)") {
                !player.seeking && abs(Int64(player.position.positionMs) - Int64(milliseconds)) < 200
            }
            try await Task.sleep(for: .milliseconds(400))
        }

        @Test func theLoopTurnsBackFramesStepAndTheEndIsSet() async throws {
            let bench = try await PlayBench(
                clips: (1...3).map { "\(Self.show)/Harbor Lights S01E0\($0)" }, seconds: 10,
                files: ["Harbor Lights/tvshow.nfo": "<tvshow><title>Harbor Lights</title></tvshow>"])
            defer { bench.remove() }
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            try await until("plays") { player.status == .playing && player.seekable && player.durationMs != nil }
            player.pause()
            try await until("paused") { player.paused }

            try await seek(2_000)
            guard case .setA = await press(.a) else { return #expect(Bool(false), "A was not set") }
            try await until("A") { player.loopStartMs != nil }
            try await seek(4_000)
            #expect(await press(.b) == .looping)
            try await until("B") { player.loopEndMs != nil }
            let a = try #require(player.loopStartMs)
            let b = try #require(player.loopEndMs)
            #expect(abs(Int64(a) - 2_000) < 200 && abs(Int64(b) - 4_000) < 200, "\(a) \(b)")

            player.play()
            var turns = 0
            var last = player.position.positionMs
            var furthest: UInt64 = 0
            for _ in 0..<60 {
                try await Task.sleep(for: .milliseconds(100))
                let now = player.position.positionMs
                if now + 800 < last { turns += 1 }
                if turns > 0 { furthest = max(furthest, now) }
                last = now
            }
            #expect(turns >= 2, "turns: \(turns)")
            #expect(furthest < b + 700, "ran on to \(furthest)")

            // Cleared just before B, where the player has stopped decoding.
            for round in 0..<4 {
                if player.loopEndMs == nil {
                    try await seek(2_000)
                    _ = await press(.a)
                    try await seek(4_000)
                    #expect(await press(.b) == .looping)
                    try await until("round \(round)") { player.loopEndMs != nil }
                    player.play()
                }
                try await until("close to B") { (3_600..<3_900).contains(player.position.positionMs) }
                #expect(await press(.clear) == .cleared)
                try await until("goes on past B \(round)") { player.position.positionMs > 4_600 }
                #expect(player.status == .playing && player.errorInfo == nil)
            }

            // Twice at once: B goes first, and the second press sees no loop.
            #expect(await press(.clear) == .cleared)
            try await until("cleared") { player.loopStartMs == nil && player.loopEndMs == nil }
            player.pause()
            try await seek(3_000)
            player.pressLoop(.cycle) { _ in }
            #expect(await press(.cycle) == .looping)
            try await until("both") { player.loopStartMs != nil && player.loopEndMs != nil }
            // A later pair than the one set: the core takes it in this order.
            try await seek(7_000)
            guard case .setA = await press(.a) else { return #expect(Bool(false), "A did not move past B") }
            try await until("only A") { player.loopEndMs == nil && (player.loopStartMs ?? 0) > 6_000 }
            #expect(await press(.clear) == .cleared)

            try await seek(3_000)
            player.play()
            try await until("past the old B", seconds: 8) { player.position.positionMs > 5_000 }

            let before = player.position.positionMs
            #expect(player.stepFrame(backward: false))
            try await until("one on") { player.paused && player.position.positionMs != before }
            try await Task.sleep(for: .milliseconds(500))
            let on = player.position.positionMs
            #expect(player.stepFrame(backward: false))
            // A second step before the first has moved anything is dropped.
            #expect(!player.stepFrame(backward: false))
            try await until("another on") { player.position.positionMs != on }
            try await Task.sleep(for: .milliseconds(500))
            let further = player.position.positionMs
            // The clips have five frames a second.
            #expect(further > on && further - on < 300, "\(on) \(further)")
            #expect(player.stepFrame(backward: true))
            try await until("one back") { player.position.positionMs < further }
            #expect(further - player.position.positionMs < 300)
            #expect(player.paused)

            player.setSleepTimer(.minutes(minutes: 15))
            player.setAfterPlayback(.pause)
            try await until("minutes") {
                player.queue?.sleepTimer == .minutes(minutes: 15) && player.queue?.afterPlayback == .pause
                    && (player.queue?.sleepRemainingMs ?? 0) > 800_000
            }
            player.setSleepTimer(.endOfItem)
            try await until("end of item") { player.queue?.sleepTimer == .endOfItem }
            player.setAfterPlayback(.next)
            player.setSleepTimer(.off)
            try await until("off") { player.queue?.sleepTimer == .off && player.queue?.afterPlayback == .next }

            app.dismissPlayer()
            #expect(player.loopStartMs == nil)
            await bench.close()
            await bench.shutDown()
        }
    }
}
#endif
