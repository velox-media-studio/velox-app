import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the player page")
struct PlayerRuleTests {
    private func conditions(_ change: (inout PlayerChromeConditions) -> Void = { _ in }) -> PlayerChromeConditions {
        var conditions = PlayerChromeConditions(
            playing: true, scrubbing: false, panelOpen: false, failed: false, waiting: false, voiceOver: false)
        change(&conditions)
        return conditions
    }

    @Test func controlsHideOnlyWhilePlayingUndisturbed() {
        #expect(conditions().autoHideDelay(pointer: false) == 3)
        #expect(conditions().autoHideDelay(pointer: true) == 2.6)
        #expect(conditions { $0.playing = false }.autoHideDelay(pointer: false) == nil)
        #expect(conditions { $0.scrubbing = true }.autoHideDelay(pointer: false) == nil)
        #expect(conditions { $0.panelOpen = true }.autoHideDelay(pointer: false) == nil)
        #expect(conditions { $0.failed = true }.autoHideDelay(pointer: false) == nil)
        #expect(conditions { $0.waiting = true }.autoHideDelay(pointer: false) == nil)
        #expect(conditions { $0.voiceOver = true }.autoHideDelay(pointer: false) == nil)
    }

    @Test func theSpeedSliderDoublesEvenlyAndCatchesAtNormal() {
        #expect(SpeedScale.position(of: 0.25) == -2)
        #expect(SpeedScale.position(of: 1) == 0)
        #expect(SpeedScale.position(of: 4) == 2)
        #expect(SpeedScale.position(of: 9) == 2)
        #expect(SpeedScale.rate(at: -2) == 0.25)
        #expect(SpeedScale.rate(at: 1) == 2)
        #expect(SpeedScale.rate(at: 2) == 4)
        #expect(SpeedScale.rate(at: 0.079) == 1)
        #expect(SpeedScale.rate(at: -0.079) == 1)
        #expect(SpeedScale.rate(at: 0.1) == 1.05)
        #expect(SpeedScale.rate(at: -0.1) == 0.95)
        #expect(SpeedScale.rate(at: 0.5) == 1.4)
    }

    @Test func speedStepsAndLabels() {
        #expect(SpeedScale.step(from: 1, up: true) == 1.25)
        #expect(SpeedScale.step(from: 1, up: false) == 0.75)
        #expect(SpeedScale.step(from: 1.4, up: true) == 1.5)
        #expect(SpeedScale.step(from: 4, up: true) == 4)
        #expect(SpeedScale.step(from: 0.25, up: false) == 0.25)
        #expect([1, 1.25, 0.5, 2, 1.05].map(SpeedScale.label) == ["1", "1.25", "0.5", "2", "1.05"])
        #expect(SpeedScale.holdRate(current: 1.99) == 2)
        #expect(SpeedScale.holdRate(current: 2) == 3)
    }

    @Test func chaptersSplitTheBar() {
        let starts: [UInt64] = [0, 25_000, 50_000]
        #expect(ChapterMarks.gaps(starts: starts, durationMs: 100_000) == [0.25, 0.5])
        #expect(ChapterMarks.gaps(starts: starts, durationMs: 0) == [])
        #expect(ChapterMarks.index(at: 24_999, starts: starts) == 0)
        #expect(ChapterMarks.index(at: 25_000, starts: starts) == 1)
        #expect(ChapterMarks.index(at: 10, starts: [20]) == nil)
        #expect(ChapterMarks.span(at: 30_000, starts: starts, durationMs: 100_000) == 0.25...0.5)
        #expect(ChapterMarks.span(at: 90_000, starts: starts, durationMs: 100_000) == 0.5...1)
        #expect(ChapterMarks.span(at: 90_000, starts: [], durationMs: 100_000) == nil)
    }

    @Test func theBubbleNamesTheChapterOnce() {
        #expect(ChapterMarks.title(number: 6, name: "退潮", template: "第 %lld 章") == "第 6 章 退潮")
        #expect(ChapterMarks.title(number: 6, name: nil, template: "第 %lld 章") == "第 6 章")
        for name in ["Chapter 6", "chapter 06", "第 6 章", "6", "  "] {
            #expect(ChapterMarks.title(number: 6, name: name, template: "Chapter %lld") == "Chapter 6")
        }
    }

    @Test func theBubbleStaysInsideTheBar() {
        #expect(ChapterMarks.bubbleCenter(x: 0, barWidth: 500, bubbleWidth: 100) == 50)
        #expect(ChapterMarks.bubbleCenter(x: 200, barWidth: 500, bubbleWidth: 100) == 200)
        #expect(ChapterMarks.bubbleCenter(x: 500, barWidth: 500, bubbleWidth: 100) == 450)
        #expect(ChapterMarks.bubbleCenter(x: 10, barWidth: 80, bubbleWidth: 100) == 40)
    }

    @Test func aLostSourceIsABannerUntilPlaybackStops() {
        func notice(connected: Bool = false, waiting: Bool = false, failed: Bool = false) -> PlayerLinkNotice {
            .of(connected: connected, waiting: waiting, failed: failed, positionMs: 10_000, bufferedMs: 48_500)
        }
        #expect(notice() == .banner(seconds: 38))
        #expect(notice(waiting: true) == .stalled)
        #expect(notice(connected: true, waiting: true) == .none)
        #expect(notice(failed: true) == .none)
        #expect(PlayerLinkNotice.of(
            connected: false, waiting: false, failed: false, positionMs: 10_000, bufferedMs: 9_000)
            == .banner(seconds: 0))
    }

    @Test func thePhoneStaysSidewaysUntilItHasBeenTurned() {
        var rotation = PlayerRotation()
        #expect(rotation.allowed == .landscape)
        rotation.deviceTurned(sideways: false)
        #expect(rotation.allowed == .landscape)
        rotation.deviceTurned(sideways: true)
        #expect(rotation.allowed == .free)
        rotation.deviceTurned(sideways: false)
        #expect(rotation.allowed == .free)
        rotation.locked = true
        #expect(rotation.allowed == .held)
        rotation.locked = false
        rotation.videoIsUpright = true
        #expect(rotation.allowed == .app)
    }

    @Test func uprightFilmsAreToldByTheirShownShape() {
        #expect(PlayerRotation.isUpright(width: 1920, height: 1080, rotation: 0) == false)
        #expect(PlayerRotation.isUpright(width: 1080, height: 1920, rotation: 0) == true)
        #expect(PlayerRotation.isUpright(width: 1920, height: 1080, rotation: 90) == true)
        #expect(PlayerRotation.isUpright(width: 1920, height: 1080, rotation: 270) == true)
        #expect(PlayerRotation.isUpright(width: 1920, height: 1080, rotation: 180) == false)
        #expect(PlayerRotation.isUpright(width: 0, height: 0, rotation: 0) == nil)
    }

    @Test func keys() {
        func command(_ key: PlayerKey, panel: Bool = false, fullscreen: Bool = false) -> PlayerCommand? {
            .of(key, panelOpen: panel, fullscreen: fullscreen)
        }
        #expect(command(.space) == .playPause)
        #expect(command(.left) == .back)
        #expect(command(.right) == .forward)
        #expect(command(.up) == .volumeUp)
        #expect(command(.down) == .volumeDown)
        #expect(["m", "F", "s", "[", "]", "o", "N", "x"].map { command(.character($0)) }
            == [.mute, .fullscreen, .nextSubtitle, .slower, .faster, .togglePanel, .next, nil])
        #expect(command(.escape, panel: true, fullscreen: true) == .closePanel)
        #expect(command(.escape, fullscreen: true) == .exitFullscreen)
        #expect(command(.escape) == nil)
    }

    @Test func subtitlesTakeTurnsWithNone() {
        #expect(PlayerCommand.subtitle(after: nil, in: [3, 4]) == 3)
        #expect(PlayerCommand.subtitle(after: 3, in: [3, 4]) == 4)
        #expect(PlayerCommand.subtitle(after: 4, in: [3, 4]) == nil)
        #expect(PlayerCommand.subtitle(after: nil, in: []) == nil)
    }

    @Test func delaysAreSigned() {
        #expect([100, 0, -1500].map { playerDelayText(milliseconds: $0) } == ["+0.1", "0.0", "-1.5"])
    }

    @Test func thePictureMovesOutOfAPanelsWay() {
        #expect(PlayerStage.beside(.none, width: 800, height: 400, aspect: 2, compact: true, rounded: true) == .full)
        // A 2:1 film fills 800 × 400; beside 364 it may be 380 wide.
        let side = PlayerStage.beside(.side(364), width: 800, height: 400, aspect: 2, compact: true, rounded: true)
        #expect(side == PlayerStage(scale: 0.475, offsetX: -166, offsetY: 0, cornerRadius: 16))
        let wide = PlayerStage.beside(.side(340), width: 800, height: 400, aspect: 2, compact: false, rounded: false)
        #expect(wide == PlayerStage(scale: 0.575, offsetX: -170, offsetY: 0, cornerRadius: 0))
        // Upright: the width stays, the picture only moves up.
        let sheet = PlayerStage.beside(.bottom(480), width: 400, height: 800, aspect: 2, compact: true, rounded: true)
        #expect(sheet == PlayerStage(scale: 1, offsetX: 0, offsetY: -240, cornerRadius: 0))
    }
}

@Suite("Fixes of the player page")
struct PlayerFixTests {
    @Test func theChapterListDropsNamesThatOnlyNumber() {
        let names: [String?] = ["Chapter 3", "第 3 章", "", nil, "  Opening  "]
        let shown = names.map { ChapterMarks.name(number: 3, name: $0, template: "章节 %lld") }
        #expect(shown == ["章节 3", "章节 3", "章节 3", "章节 3", "Opening"])
    }

    @Test func aRestingSliderAsksForNothingAgain() {
        // A drag that stays put, crosses 1× and stays put again; the player
        // has not reported back yet.
        var sent: Double?
        var asked: [Double] = []
        for share in [0.75, 0.75, 0.751, 0.5, 0.505, 0.5, 0.75] {
            guard let rate = SpeedScale.change(toShare: share, from: 1, sent: sent) else { continue }
            sent = rate
            asked.append(rate)
        }
        #expect(asked == [2, 1, 2])
        #expect(SpeedScale.change(toShare: 0.5, from: 1, sent: nil) == nil)
    }

    @MainActor private final class Screen: DimmableScreen {
        var brightness: CGFloat = 0.4
    }

    @Test @MainActor func theScreenThatWasChangedIsPutBack() {
        let screen = Screen()
        var memory = BrightnessMemory()
        memory.set(0.9, on: screen)
        memory.set(0.2, on: screen)
        #expect(screen.brightness == 0.2)
        // Nothing hands the screen over again: the page has no window by now.
        memory.restore()
        #expect(screen.brightness == 0.4)
        screen.brightness = 0.7
        memory.restore()
        #expect(screen.brightness == 0.7)
    }

    @Test @MainActor func watchingAgainLeavesOneObserver() {
        let center = NotificationCenter()
        let name = Notification.Name("turned")
        let observer = SingleObserver(center: center, queue: nil)
        var heard = 0
        observer.start(name) { heard += 1 }
        observer.start(name) { heard += 1 }
        center.post(name: name, object: nil)
        #expect(heard == 1)
        observer.stop()
        center.post(name: name, object: nil)
        #expect(heard == 1)
        #expect(!observer.isWatching)
    }
}
