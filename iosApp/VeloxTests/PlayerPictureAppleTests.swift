// The picture settings with the real core and player. macOS only, like the
// other list tests.
#if os(macOS)
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

private let english = Locale(identifier: "en")

extension SharedPlayerTests.SourcePlayAppleTests {
    @MainActor
    @Suite("The picture of what plays")
    struct PlayerPictureAppleTests {
        private static let show = "Harbor Lights/Season 01"

        private func until(_ what: String, seconds: Double = 20, _ condition: () -> Bool) async throws {
            let deadline = Date().addingTimeInterval(seconds)
            while !condition() {
                guard Date() < deadline else {
                    let player = PlayerModel.shared
                    Issue.record("timed out: \(what), status \(player.status), picture \(player.picture), video \(player.video), error \(String(describing: player.errorInfo))")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(20))
            }
        }

        /// What the core says it has, behind everything asked of it so far.
        private func inCore() async -> FfiPictureSettings? {
            await withCheckedContinuation { continuation in
                guard let engine = PlayerModel.shared.engine else { return continuation.resume(returning: nil) }
                engine.perform { continuation.resume(returning: $0.state().picture) }
            }
        }

        @Test func changesReachThePlayerAndStayWithTheShow() async throws {
            let bench = try await PlayBench(
                clips: (1...3).map { "\(Self.show)/Harbor Lights S01E0\($0)" }, seconds: 8,
                files: ["Harbor Lights/tvshow.nfo": "<tvshow><title>Harbor Lights</title></tvshow>"])
            defer { bench.remove() }
            let player = PlayerModel.shared
            let name = "picture-tests-\(UUID().uuidString)"
            let defaults = try #require(UserDefaults(suiteName: name))
            let kept = player.pictureStore
            defer {
                player.pictureStore = kept
                defaults.removePersistentDomain(forName: name)
            }
            let app = bench.app()
            player.pictureStore = PictureStore(defaults: defaults)
            let (show, episodes) = try await bench.episodes()
            let first = try #require(PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))

            #expect(app.playLibrary(first))
            try await until("plays") { player.status == .playing && player.video.width > 0 }
            let upright = player.video.rotation
            player.setPicture {
                $0.general.fit = .fill
                $0.general.brightness = 20
                $0.shape.aspect = .classic
                $0.shape.rotation = 90
            }
            var now = try #require(await inCore())
            #expect(now.fit == .fill && now.brightness == 20 && now.rotation == 90)
            #expect(abs((now.aspect ?? 0) - 4.0 / 3) < 0.001)
            // The player's rotation takes in the one set here, which the page
            // takes off again before it turns a phone.
            try await until("turned") { player.video.rotation == (upright + 90) % 360 }

            player.next()
            try await until("the next one") {
                player.title == "Harbor Lights Season 1 Episode 2" && player.status == .playing
            }
            now = try #require(await inCore())
            #expect(now.rotation == 90 && now.aspect != nil && now.fit == .fill && now.brightness == 20)
            #expect(player.picture.shape == PictureShape(aspect: .classic, rotation: 90))

            app.dismissPlayer()
            // A new store, as after a new launch.
            player.pictureStore = PictureStore(defaults: defaults)
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[2], of: show.show, startMs: 0, locale: english))))
            // Known from the request, before the list has been read.
            #expect(player.picture.shape == PictureShape(aspect: .classic, rotation: 90))
            #expect(player.picture.general.fit == .fill)
            try await until("plays again") { player.status == .playing && player.video.width > 0 }
            now = try #require(await inCore())
            #expect(now.rotation == 90 && now.fit == .fill && now.brightness == 20)

            // A local file has a shape of its own and shares the rest.
            app.dismissPlayer()
            app.openLocalFile(bench.folder.appendingPathComponent("\(Self.show)/Harbor Lights S01E01.mov"))
            try await until("a local file") { player.status == .playing && player.video.width > 0 }
            now = try #require(await inCore())
            #expect(now.rotation == 0 && now.aspect == nil && now.fit == .fill)

            // Out of range: the core refuses, and the page shows what it has.
            player.setPicture { $0.general.hue = 99 }
            try await until("put back") { player.picture.general.hue == 0 }
            #expect(player.pictureStore.general.hue == 0)

            app.dismissPlayer()
            await bench.close()
            await bench.shutDown()
        }
    }
}
#endif
