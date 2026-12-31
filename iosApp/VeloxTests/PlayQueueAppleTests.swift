// Playing lists with the real core and player. macOS only: it runs inside the
// app, with the player's surface in a window off screen.
#if os(macOS)
import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

private let english = Locale(identifier: "en")
private let chinese = Locale(identifier: "zh-Hans")

@MainActor
@Suite("What the list says")
struct PlayQueueNamingTests {
    @Test func everyKindOfItemIsNamed() {
        func names(_ kind: FfiQueueItemKind) -> [String] {
            [english, chinese].map { PlayTitle.name(of: kind, locale: $0) }
        }
        #expect(names(.movie(title: "Amber Lantern", part: nil)) == ["Amber Lantern", "Amber Lantern"])
        #expect(names(.movie(title: "Amber Lantern", part: 2))
            == ["Amber Lantern Part 2", "Amber Lantern 第 2 段"])
        #expect(names(.episode(
            showTitle: "Harbor Lights", seasonNumber: 1, episodeNumber: 5, endEpisodeNumber: nil, title: "x"))
            == ["Harbor Lights Season 1 Episode 5", "Harbor Lights 第 1 季第 5 集"])
        #expect(names(.episode(
            showTitle: "Harbor Lights", seasonNumber: 1, episodeNumber: 5, endEpisodeNumber: 6, title: "x"))
            == ["Harbor Lights Season 1 Episodes 5–6", "Harbor Lights 第 1 季第 5–6 集"])
        #expect(names(.episode(
            showTitle: "Harbor Lights", seasonNumber: 0, episodeNumber: 2, endEpisodeNumber: nil, title: "x"))
            == ["Harbor Lights Special 2", "Harbor Lights 特别篇第 2 集"])
        #expect(names(.episode(
            showTitle: "Harbor Lights", seasonNumber: 0, episodeNumber: 2, endEpisodeNumber: 3, title: "x"))
            == ["Harbor Lights Specials 2–3", "Harbor Lights 特别篇第 2–3 集"])
        #expect(names(.file(name: "clip.mkv")) == ["clip.mkv", "clip.mkv"])
    }

    @Test func aTargetReachesTheCoreAsAsked() {
        guard case .movie(1, nil) = FfiPlayTarget(.movie(movieId: 1, fileId: nil)),
              case .episode(2, 3) = FfiPlayTarget(.episode(episodeId: 2, fileId: 3)),
              case .file(4, "a/b.mkv", 5) = FfiPlayTarget(.file(sourceId: 4, path: "a/b.mkv", fileId: 5))
        else {
            Issue.record("a target changed on the way")
            return
        }
    }

    @Test func aLaterItemThatDoesNotOpenSaysWhy() {
        #expect(PlaybackProblem(FfiOpenErrorCategory.unreachable) == .offline)
        #expect(PlaybackProblem(FfiOpenErrorCategory.timeout) == .offline)
        #expect(PlaybackProblem(FfiOpenErrorCategory.unauthorized) == .wrongPassword)
        #expect(PlaybackProblem(FfiOpenErrorCategory.permissionDenied) == .permissionDenied)
        #expect(PlaybackProblem(FfiOpenErrorCategory.notFound) == .gone)
        #expect(PlaybackProblem(FfiOpenErrorCategory.certificateUntrusted) == .certificate)
        #expect(PlaybackProblem(FfiOpenErrorCategory.unsupported) == .other)
    }
}

// Both suites drive the one shared player, so this one sits inside the other to
// take its turn with it.
extension SharedPlayerTests.SourcePlayAppleTests {
    @MainActor
    @Suite("Playing a list")
    struct PlayQueueAppleTests {
        private static let show = "Harbor Lights/Season 01"

        private func showBench(seconds: Int = 3) async throws -> PlayBench {
            let names = (1...3).map { "\(Self.show)/Harbor Lights S01E0\($0)" }
            return try await PlayBench(
                clips: names, seconds: seconds,
                files: ["Harbor Lights/tvshow.nfo": "<tvshow><title>Harbor Lights</title></tvshow>"])
        }

        @Test func anotherItemTakesNothingOfTheOneBeforeItAlong() {
            let player = PlayerModel.shared
            // Another suite may have left a drag behind on the shared player.
            player.position.scrub = Scrub()
            player.position.positionMs = 5_000
            player.position.bufferedMs = 6_000
            _ = player.position.scrub.move(to: 0.9, durationMs: 8_000)
            #expect(player.position.isScrubbing)
            player.itemChanged()
            #expect(!player.position.isScrubbing && player.position.shownMs == 0)
            #expect(player.position.bufferedMs == nil)
            // Lifting the finger afterwards seeks nowhere in the new item.
            player.scrubEnded(at: 0.9)
            #expect(player.position.shownMs == 0)
        }

        @Test func aShowPlaysThroughByItself() async throws {
            let bench = try await showBench()
            defer { bench.remove() }
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()

            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            #expect(player.title == "Harbor Lights Season 1 Episode 1")

            var seen: [String] = []
            var blank = false
            var jumps: [UInt64] = []
            try await until("the list is over", seconds: 40) {
                if let title = player.title, !title.isEmpty {
                    if seen.last != title {
                        // The first look at a new item must not show the old time.
                        jumps.append(player.position.shownMs)
                        seen.append(title)
                    }
                } else {
                    blank = true
                }
                return player.queue?.finished == true && player.status == .ended
            }
            #expect(seen == (1...3).map { "Harbor Lights Season 1 Episode \($0)" })
            #expect(!blank)
            #expect(jumps.allSatisfy { $0 < 1_500 }, "times at each change: \(jumps)")
            #expect(player.queue?.index == 2 && player.queue?.total == 3)
            #expect(player.queue?.hasNext == false && player.queue?.hasPrevious == true)
            #expect(player.queueItems.count == 3)
            #expect(player.sourceFile?.path.hasSuffix("S01E03.mov") == true)

            var watched: [Bool] = []
            for _ in 0..<100 where watched != [true, true, true] {
                watched = try await bench.episodes().1.map { $0.progress?.watched == true }
                try await Task.sleep(for: .milliseconds(100))
            }
            #expect(watched == [true, true, true])

            app.dismissPlayer()
            #expect(player.queue == nil && player.queueItems.isEmpty && player.currentItem == nil)
            await bench.close()
            await bench.shutDown()
        }

        @Test func thePlayerClosesWhenTheListSaysSoAndChangesReachIt() async throws {
            let bench = try await showBench(seconds: 8)
            defer { bench.remove() }
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            var closes = 0
            let dismiss = player.onCloseRequested
            player.onCloseRequested = {
                closes += 1
                dismiss?()
            }

            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            // Nothing but the request is known until the list has been read.
            #expect(player.playsFrom(source: bench.source + 100))
            try await until("plays") { player.status == .playing && player.queueItems.count == 3 }
            #expect(player.playsFrom(source: bench.source))
            #expect(!player.playsFrom(source: bench.source + 100))

            let keys = player.queueItems.map(\.key)
            player.moveQueueItem(keys[2], to: 1)
            try await until("moved") { player.queueItems.map(\.key) == [keys[0], keys[2], keys[1]] }
            player.removeQueueItem(keys[2])
            try await until("removed") { player.queueItems.map(\.key) == [keys[0], keys[1]] }
            player.setQueueMode(.repeatAll)
            player.setSleepTimer(.minutes(minutes: 30))
            try await until("set") {
                player.queue?.mode == .repeatAll && player.queue?.sleepTimer == .minutes(minutes: 30)
            }
            let left = try #require(player.queue?.sleepRemainingMs)
            try await Task.sleep(for: .seconds(1))
            player.refreshSleepRemaining()
            try await until("counts down") { (player.queue?.sleepRemainingMs ?? left) < left }
            player.setSleepTimer(.off)
            player.setQueueMode(.sequential)
            player.refreshQueue()
            player.jump(to: keys[1])
            try await until("jumped") {
                player.title == "Harbor Lights Season 1 Episode 2" && player.status == .playing
            }
            player.previous()
            try await until("back") {
                player.title == "Harbor Lights Season 1 Episode 1" && player.status == .playing
                    && player.durationMs != nil
            }
            // A finger still on the bar when the item changes lets go of it, and
            // the old item's time goes with it.
            player.scrubMoved(to: 0.9)
            #expect(player.position.isScrubbing)
            player.next()
            try await until("lets go") { !player.position.isScrubbing }
            player.scrubCancelled()
            #expect(player.position.shownMs < 3_000)
            try await until("on again") {
                player.title == "Harbor Lights Season 1 Episode 2" && player.status == .playing
            }

            player.setAfterPlayback(.close)
            try await until("closes", seconds: 30) { !app.playerPresented }
            try await Task.sleep(for: .seconds(1))
            #expect(closes == 1)
            #expect(player.status == .idle && player.queue == nil && player.title == nil)
            player.onCloseRequested = dismiss
            await bench.shutDown()
        }

        @Test func closingWhileTheNextEpisodeOpensLeavesNothing() async throws {
            let bench = try await showBench(seconds: 8)
            defer { bench.remove() }
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            try await until("plays") { player.status == .playing }

            player.next()
            app.dismissPlayer()
            let states = player.debugCallbackCount
            try await Task.sleep(for: .seconds(2))
            #expect(player.status == .idle && player.title == nil && player.queue == nil)
            #expect(player.debugCallbackCount == states)
            #expect(await player.debugProperty("idle-active") == "yes")
            await bench.shutDown()
        }

        @Test func anotherOpenEndsTheListBeforeIt() async throws {
            let bench = try await showBench(seconds: 4)
            defer { bench.remove() }
            try await bench.addClip("Other/Loose", seconds: 30)
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            try await until("plays") { player.status == .playing }

            player.open(bench.request("Other/Loose"))
            try await until("the other plays") { player.status == .playing && player.title == "Loose.mov" }
            // Longer than an episode of the list before.
            try await Task.sleep(for: .seconds(6))
            #expect(player.title == "Loose.mov" && player.queue?.total == 1)
            #expect(await player.debugProperty("path")?.hasSuffix("Loose.mov") == true)
            await bench.close()
            await bench.shutDown()
        }

        @Test func onlyRemovingTheSourceOfTheCurrentItemStopsIt() async throws {
            let bench = try await showBench(seconds: 20)
            defer { bench.remove() }
            let other = try await bench.addSource("elsewhere", clips: ["Loose"], seconds: 2)
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            try await until("plays") { player.status == .playing && player.currentItem != nil }

            let setup = CoreSourceSetupClient(host: bench.host, willRemove: {
                await app.sources.willRemoveSource($0)
            })
            try await setup.remove(source: other)
            #expect(app.playerPresented && player.status == .playing)
            try await setup.remove(source: bench.source)
            #expect(!app.playerPresented && player.status == .idle && player.sourceFile == nil)
            await bench.shutDown()
        }

        @Test func aLaterItemThatIsGoneSaysSoAndCanBeTriedAgain() async throws {
            let bench = try await showBench(seconds: 3)
            defer { bench.remove() }
            let player = PlayerModel.shared
            let app = bench.app()
            let (show, episodes) = try await bench.episodes()
            #expect(app.playLibrary(try #require(
                PlayerContext.episode(episodes[0], of: show.show, startMs: 0, locale: english))))
            try await until("plays") { player.status == .playing && player.queueItems.count == 3 }
            let second = bench.folder.appendingPathComponent("\(Self.show)/Harbor Lights S01E02.mov")
            let kept = bench.root.appendingPathComponent("kept.mov")
            try FileManager.default.moveItem(at: second, to: kept)

            try await until("fails at the second") { player.status == .error }
            #expect(player.openError.map { PlaybackProblem($0.category) } == .gone)
            #expect(player.title == "Harbor Lights Season 1 Episode 2")
            #expect(player.sourceFile?.path.hasSuffix("S01E02.mov") == true)

            try FileManager.default.moveItem(at: kept, to: second)
            player.retry()
            try await until("plays the second") { player.status == .playing && player.position.positionMs > 0 }
            #expect(player.openError == nil && player.errorInfo == nil)
            #expect(player.queue?.index == 1 && player.queue?.total == 3)
            app.dismissPlayer()
            await bench.close()
            await bench.shutDown()
        }

        private func until(_ what: String, seconds: Double = 30, _ condition: () -> Bool) async throws {
            let deadline = Date().addingTimeInterval(seconds)
            while !condition() {
                guard Date() < deadline else {
                    let player = PlayerModel.shared
                    Issue.record(
                        "timed out: \(what), status \(player.status), title \(player.title ?? "-"), queue \(String(describing: player.queue)), error \(String(describing: player.errorInfo)), open \(String(describing: player.openError)), source \(String(describing: player.sourceFailure)), at \(player.position.positionMs)/\(player.durationMs ?? 0)")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(20))
            }
        }
    }
}
#endif
