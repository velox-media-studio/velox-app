import AVFoundation
import Foundation
import Testing
@testable import Velox
@testable import VeloxPlayer

extension SharedPlayerTests {
/// A file opened on its own, with the shared model and the real player.
@MainActor
@Suite("Going on with a file opened on its own", .serialized)
struct FilePositionPlayTests {
    private let model = PlayerModel.shared

    private var state: String {
        "status=\(model.status) at=\(model.position.positionMs) error=\(model.errorMessage ?? "-")"
    }

    private func wait(_ condition: @MainActor () -> Bool) async -> Bool {
        await PlayerSelfTest.waitUntil(timeout: 15, condition: condition)
    }

    /// Plays two minutes of silence to `stopMs`, closes it and opens it again,
    /// and returns where that starts.
    private func reopened(after stopMs: UInt64) async throws -> UInt64 {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("velox-\(UUID()).caf")
        defer { try? FileManager.default.removeItem(at: url) }
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 8_000, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960_000))
        buffer.frameLength = buffer.frameCapacity
        try AVAudioFile(forWriting: url, settings: format.settings).write(from: buffer)

        let suite = "FilePositionPlayTests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        let kept = model.positionStore
        model.positionStore = FilePositionStore(defaults: defaults)
        defer {
            model.positionStore = kept
            defaults.removePersistentDomain(forName: suite)
        }

        model.open(url: url)
        #expect(await wait { model.status == .playing && model.position.positionMs > 500 }, "\(state)")
        model.seek(to: stopMs)
        #expect(await wait { !model.seeking && model.position.positionMs > stopMs + 500 }, "\(state)")
        model.close()
        #expect(await wait { model.status == .idle }, "\(state)")

        model.open(url: url, paused: true)
        #expect(await wait { model.status == .paused && model.durationMs != nil }, "\(state)")
        try await Task.sleep(for: .seconds(1))
        let start = model.position.positionMs
        model.close()
        _ = await wait { model.status == .idle }
        return start
    }

    @Test func pastTheFirstMinuteItGoesOn() async throws {
        let start = try await reopened(after: 70_000)
        #expect(start >= 70_000 && start < 80_000, "\(start)")
    }

    @Test func withinTheFirstMinuteItStartsOver() async throws {
        let start = try await reopened(after: 35_000)
        #expect(start < 5_000, "\(start)")
    }
}
}
