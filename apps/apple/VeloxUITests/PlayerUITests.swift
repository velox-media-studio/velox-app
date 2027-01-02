#if os(iOS)
import XCTest

/// Drives the player page with a local film and takes a screenshot of each state.
/// Skipped unless `VELOX_PLAYER_MEDIA` names a folder holding `chaptered.mkv`,
/// a film of an hour or more with chapters, two audio tracks and subtitles, and
/// `broken.mkv`, which is not a video.
///
/// `test08NextAndTheList` needs `VELOX_LIST` set and `clip-01.mp4` to
/// `clip-04.mp4`, some minutes long, in the app's own folder.
final class PlayerUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func test01ControlsAndPanels() throws {
        let app = try play("-veloxKeepControls")
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height }, "the player lies on its side")
        XCTAssertTrue(element(app, "playerLoading").waitToDisappear(timeout: 30))
        sleep(2)
        shot("controls")
        var buttons = [
            "playerClose", "playerLock", "playerRewind10", "playerPlayPause", "playerForward30",
            "playerSubtitlesAudio", "playerSpeed", "playerMore", "playerProgress",
        ]
        buttons.removeAll { element(app, $0).waitToAppear(timeout: 3) && atLeast44(element(app, $0)) }
        XCTAssertEqual(buttons, [], "missing or smaller than 44 points")

        element(app, "playerSubtitlesAudio").tap()
        XCTAssertTrue(element(app, "playerSubtitleOff").waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        shot("panel-subtitles")
        element(app, "playerSubtitleDelayMore").tap()
        XCTAssertTrue(wait(5) { self.element(app, "playerSubtitleDelay").label.contains("+0.1") })
        element(app, "playerTab-audio").tap()
        XCTAssertTrue(element(app, "playerAudioTrack").waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        shot("panel-audio")
        element(app, "playerTab-list").tap()
        let chapters = app.descendants(matching: .any).matching(identifier: "playerChapter")
        XCTAssertTrue(chapters.firstMatch.waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        chapters.element(boundBy: 2).tap()
        XCTAssertTrue(wait(10) { self.seconds(app, "playerCurrentTime") >= 1700 })
        sleep(1)
        shot("panel-chapters")
        element(app, "playerPanelClose").tap()
        XCTAssertTrue(element(app, "playerPanel").waitToDisappear(timeout: 5))

        element(app, "playerSpeed").tap()
        XCTAssertTrue(element(app, "playerSpeed-1.5").waitToAppear(timeout: 5))
        element(app, "playerSpeed-1.5").tap()
        XCTAssertTrue(wait(5) { self.element(app, "playerSpeed").label.contains("1.5") })
        element(app, "playerPanel").waitUntilStill()
        shot("panel-speed")
        // A tap beside the panel closes it.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.35)).tap()
        XCTAssertTrue(element(app, "playerPanel").waitToDisappear(timeout: 5))
    }

    @MainActor
    func test02Lock() throws {
        try XCTSkipIf(isPad)
        let app = try play("-veloxKeepControls")
        element(app, "playerLock").tap()
        XCTAssertTrue(element(app, "playerUnlock").waitToAppear(timeout: 3))
        XCTAssertTrue(element(app, "playerClose").waitToDisappear(timeout: 2))
        shot("locked")
        XCTAssertTrue(element(app, "playerUnlock").waitToDisappear(timeout: 6))
        drag(app, from: CGVector(dx: 0.3, dy: 0.5), to: CGVector(dx: 0.6, dy: 0.5))
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4)).tap()
        XCTAssertTrue(element(app, "playerUnlock").waitToAppear(timeout: 3))
        element(app, "playerUnlock").tap()
        XCTAssertTrue(element(app, "playerClose").waitToAppear(timeout: 3))
        XCTAssertLessThan(seconds(app, "playerCurrentTime"), 60, "the swipe did not seek while locked")
    }

    @MainActor
    func test03GesturesAndHiding() throws {
        try XCTSkipIf(isPad)
        let app = try play()
        let close = element(app, "playerClose")
        XCTAssertTrue(close.waitToDisappear(timeout: 8), "the controls hide while playing")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35)).tap()
        XCTAssertTrue(close.waitToAppear(timeout: 2), "a tap brings them at once")
        element(app, "playerPlayPause").tap()
        sleep(5)
        XCTAssertTrue(close.exists, "paused, they stay")

        let start = seconds(app, "playerCurrentTime")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.88, dy: 0.4)).doubleTap()
        XCTAssertTrue(wait(8) { self.seconds(app, "playerCurrentTime") >= start + 9 }, "double tap: ten seconds on")
        sleep(1)
        let before = seconds(app, "playerCurrentTime")
        drag(app, from: CGVector(dx: 0.3, dy: 0.5), to: CGVector(dx: 0.55, dy: 0.5))
        sleep(2)
        let moved = seconds(app, "playerCurrentTime") - before
        XCTAssertTrue((110...170).contains(moved), "a quarter of the width is 150 seconds, got \(moved)")

        let speed = element(app, "playerSpeed").label
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.45)).press(forDuration: 1.2)
        sleep(1)
        XCTAssertEqual(element(app, "playerSpeed").label, speed, "the rate is back after the hold")

        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35)).tap()
        XCTAssertTrue(close.waitToDisappear(timeout: 3), "a tap hides them")
    }

    @MainActor
    func test04UprightPhone() throws {
        try XCTSkipIf(isPad)
        let app = try play("-veloxKeepControls")
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        // It stays on its side until the phone has really been turned.
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(2)
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(wait(8) { app.frame.height > app.frame.width }, "then it follows the phone")
        sleep(2)
        shot("upright-controls")
        element(app, "playerSubtitlesAudio").tap()
        XCTAssertTrue(element(app, "playerSubtitleOff").waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        shot("upright-panel")
        element(app, "playerPanelClose").tap()
        element(app, "playerSpeed").tap()
        element(app, "playerPanel").waitUntilStill()
        shot("upright-speed")
        element(app, "playerPanelClose").tap()
        element(app, "playerClose").tap()
        XCTAssertTrue(wait(5) { app.frame.height > app.frame.width })
    }

    @MainActor
    func testPanelsReopenWhereTheyWereLeft() throws {
        var app = try play("-veloxKeepControls")
        func open(_ button: String, _ tab: String) {
            element(app, button).tap()
            XCTAssertTrue(element(app, "playerTab-" + tab).waitToAppear(timeout: 5))
        }
        func close() { element(app, "playerPanelClose").tap() }
        open("playerMore", "list")
        element(app, "playerTab-list").tap()
        element(app, "playerTab-audio").tap()
        close()
        open("playerMore", "list")
        XCTAssertTrue(element(app, "playerTab-list").isSelected, "more: the list again")
        close()
        app.terminate()
        app = try play("-veloxKeepControls", "-veloxKeepPanel")
        open("playerSubtitlesAudio", "audio")
        XCTAssertTrue(element(app, "playerTab-audio").isSelected, "sound again after a restart")
        close()
        open("playerMore", "list")
        XCTAssertTrue(element(app, "playerTab-list").isSelected, "the list again after a restart")
    }

    @MainActor
    func test05States() throws {
        try XCTSkipIf(isPad)
        var app = try play("-veloxKeepControls", "-veloxScrub", "0.42")
        XCTAssertTrue(element(app, "playerBubble").waitToAppear(timeout: 8))
        sleep(1)
        shot("scrubbing")
        app = try play("-veloxFakeLink", "banner", "-veloxKeepControls")
        XCTAssertTrue(element(app, "playerLostBanner").waitToAppear(timeout: 5))
        shot("lost-banner")
        app = try play("-veloxFakeLink", "stalled")
        XCTAssertTrue(element(app, "playerLost").waitToAppear(timeout: 5))
        sleep(1)
        shot("lost-stalled")
        app = launch(["-playFile", try media("broken.mkv"), "-veloxKeepControls"])
        XCTAssertTrue(element(app, "playerRetry").waitToAppear(timeout: 20))
        sleep(1)
        shot("error")
        if element(app, "playerErrorDetails").exists {
            element(app, "playerErrorDetails").tap()
            element(app, "playerPanel").waitUntilStill()
            shot("error-details")
        }
        app = try play("-veloxKeepControls", "-uiAppearance", "light", "-appearance", "light")
        sleep(2)
        shot("light-system")
        app = try play("-veloxKeepControls", "-uiSize", "accessibility5")
        sleep(2)
        shot("largest-text")
        for name in ["playerClose", "playerLock", "playerSpeed", "playerSubtitlesAudio"] {
            XCTAssertTrue(element(app, name).isHittable && atLeast44(element(app, name)), name)
            XCTAssertTrue(app.frame.contains(element(app, name).frame), "\(name) is on screen")
        }
        element(app, "playerSubtitlesAudio").tap()
        element(app, "playerPanel").waitUntilStill()
        shot("largest-text-panel")
    }

    /// Closing the player turns the phone back and leaves the page under it
    /// where it was scrolled.
    @MainActor
    func test06ClosingKeepsThePage() throws {
        try XCTSkipIf(isPad)
        let app = launch(["-uiPage", "detail", "-veloxPlayLater", try media("chaptered.mkv")])
        let button = element(app, "playButton")
        XCTAssertTrue(button.waitToAppear(timeout: 10))
        drag(app, from: CGVector(dx: 0.5, dy: 0.7), to: CGVector(dx: 0.5, dy: 0.58))
        button.waitUntilStill()
        let frame = button.frame
        shot("page-before")
        // The player comes up by itself a few seconds after the launch.
        let surface = element(app, "playerSurface")
        XCTAssertTrue(surface.waitToAppear(timeout: 20))
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        sleep(1)
        let close = element(app, "playerClose")
        if !close.exists { app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.35)).tap() }
        XCTAssertTrue(close.waitToAppear(timeout: 3))
        close.tap()
        XCTAssertTrue(wait(8) { app.frame.height > app.frame.width }, "upright again")
        button.waitUntilStill()
        shot("page-after")
        XCTAssertEqual(button.frame.minY, frame.minY, accuracy: 1, "scrolled where it was")
    }

    @MainActor
    func test07LeavingPausesAndKeepsThePicture() throws {
        let app = try play("-veloxKeepControls")
        let button = element(app, "playerPlayPause")
        // Two taps on the picture above the middle button: play or pause.
        let picture = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25))
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= 3 }, "running before leaving")
        XCTAssertEqual(button.label, "暂停")
        let before = seconds(app, "playerCurrentTime")
        XCUIDevice.shared.press(.home)
        sleep(3)
        app.activate()
        XCTAssertTrue(wait(5) { button.exists && button.label == "播放" }, "paused, not \(button.label)")
        sleep(3)
        let after = seconds(app, "playerCurrentTime")
        XCTAssertLessThanOrEqual(after, before + 2, "did not move while away or since")
        shot("returned-paused")
        picture.doubleTap()
        let plays = wait(10) { self.seconds(app, "playerCurrentTime") >= after + 2 }
        shot("returned-playing")
        XCTAssertTrue(plays, "plays on: \(button.label) at \(seconds(app, "playerCurrentTime")), from \(after)")
    }

    /// A film that takes long to open: the keys work once they are there.
    @MainActor
    func test09KeysAfterSlowOpen() throws {
        let app = try playSlowly("-veloxKeepControls")
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        roundTrips(app, "on its side")

        let before = seconds(app, "playerCurrentTime")
        for _ in 0..<4 { element(app, "playerForward30").tap() }
        XCTAssertTrue(wait(5) { self.seconds(app, "playerCurrentTime") >= before + 120 }, "four times 30 seconds")
        XCTAssertLessThan(seconds(app, "playerCurrentTime"), before + 150)
        XCTAssertTrue(element(app, "playerClose").exists, "the controls stay")

        dragProgress(app, to: 0.4)
        XCTAssertTrue(element(app, "playerPlayPause").waitToAppear(timeout: 5))
        sleep(1)
        roundTrips(app, "after a drag")

        dragProgress(app, to: 1.2)
        let play = element(app, "playerPlayPause")
        XCTAssertTrue(wait(10) { play.label != "暂停" && play.label != "播放" }, "at the end it offers a replay")
        play.tap()
        XCTAssertTrue(wait(8) { play.label == "暂停" && (0..<30).contains(self.seconds(app, "playerCurrentTime")) },
                      "from the start again")
    }

    @MainActor
    func test10KeysAfterControlsComeBack() throws {
        let app = try playSlowly()
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(element(app, "playerClose").waitToDisappear(timeout: 12), "the controls hide")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        XCTAssertTrue(element(app, "playerClose").waitToAppear(timeout: 3))
        roundTrips(app, "shown again")
    }

    @MainActor
    func test11KeysAfterSlowOpenUpright() throws {
        try XCTSkipIf(isPad)
        let app = try playSlowly("-veloxKeepControls")
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(2)
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(wait(8) { app.frame.height > app.frame.width })
        sleep(2)
        roundTrips(app, "upright")
    }

    @MainActor
    func test12KeysWhileBuffering() throws {
        let app = try playSlowly("-veloxKeepControls", "-veloxFakeBuffering")
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        XCTAssertEqual(element(app, "playerPlayPause").value as? String, "正在加载…", "the key shows the spinner")
        shot("buffering")
        roundTrips(app, "while buffering")
        let before = seconds(app, "playerCurrentTime")
        element(app, "playerForward30").tap()
        element(app, "playerForward30").tap()
        XCTAssertTrue(wait(5) { self.seconds(app, "playerCurrentTime") >= before + 60 })
        XCTAssertTrue(element(app, "playerClose").exists, "the controls stay")
        if !isPad {
            XCUIDevice.shared.orientation = .landscapeLeft
            sleep(2)
            XCUIDevice.shared.orientation = .portrait
            XCTAssertTrue(wait(8) { app.frame.height > app.frame.width })
            sleep(2)
            shot("buffering-upright")
        }
    }

    /// Hidden while it buffers, the middle has the spinner; the keys that a tap
    /// brings back in its place work.
    @MainActor
    func test13KeysShownDuringBuffering() throws {
        let app = try playSlowly("-veloxFakeBuffering")
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(wait(8) { app.frame.width > app.frame.height })
        let close = element(app, "playerClose")
        XCTAssertTrue(close.exists, "they stay while it buffers")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        XCTAssertTrue(close.waitToDisappear(timeout: 3))
        XCTAssertTrue(element(app, "playerLoading").waitToAppear(timeout: 3), "the spinner alone")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
        XCTAssertTrue(close.waitToAppear(timeout: 3))
        roundTrips(app, "shown while buffering")
    }

    /// A real finger on the bar: one seek when it lifts, and the buttons that
    /// gave way during the drag take taps again.
    @MainActor
    func test14ButtonsAfterADrag() throws {
        try XCTSkipIf(isPad)
        let app = try play("-veloxKeepControls")
        let bar = element(app, "playerProgress")
        bar.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: bar.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.5)))
        XCTAssertTrue(wait(5) { self.seconds(app, "playerCurrentTime") > 1500 }, "went where it was let go")
        let before = seconds(app, "playerCurrentTime")
        element(app, "playerForward30").tap()
        XCTAssertTrue(wait(5) { self.seconds(app, "playerCurrentTime") >= before + 25 }, "the middle key")
        XCTAssertTrue(element(app, "playerClose").isHittable)
        element(app, "playerLock").tap()
        XCTAssertTrue(wait(5) { !self.element(app, "playerClose").exists }, "the lock button")

        // Held there as a finger would, to see the page sideways and upright.
        let prefs = ["-veloxKeepControls", "-uiPrefs", "velox.uitest.drag"]
        var held = launch(["-playFile", try media("chaptered.mkv"), "-veloxScrub", "0.62"] + prefs)
        XCTAssertTrue(element(held, "playerBubble").waitToAppear(timeout: 20))
        sleep(3)
        shot("drag-sideways")
        held = launch(["-playFile", try media("chaptered.mkv")] + prefs)
        XCTAssertTrue(element(held, "playerTurn").waitToAppear(timeout: 20))
        element(held, "playerTurn").tap()
        sleep(2)
        held = launch(["-playFile", try media("chaptered.mkv"), "-veloxScrub", "0.62", "-uiKeepPrefs"] + prefs)
        XCTAssertTrue(element(held, "playerBubble").waitToAppear(timeout: 20))
        sleep(3)
        shot("drag-upright")
    }

    @MainActor
    func test08NextAndTheList() throws {
        try XCTSkipIf(environment["VELOX_LIST"] == nil, "no clips in the app's folder")
        let app = openClip("clip-01.mp4")
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        let next = element(app, "playerNext")
        XCTAssertTrue(next.waitToAppear(timeout: 20), "the folder has been read")
        XCTAssertEqual(next.label, "下一个")
        next.waitUntilStill()
        shot("list-row")
        next.tap()
        XCTAssertTrue(wait(15) { self.element(app, "playerTitle").label == "clip-02.mp4" })

        element(app, "playerMore").tap()
        // A tap on a panel that is still sliding in misses it.
        element(app, "playerPanel").waitUntilStill()
        element(app, "playerTab-list").tap()
        expectList(app, ["clip-01.mp4", "clip-02.mp4", "clip-03.mp4", "clip-04.mp4"], playing: "clip-02.mp4")
        element(app, "playerPanel").waitUntilStill()
        shot("list-panel")

        listItem(app, "clip-03.mp4").tap()
        XCTAssertTrue(wait(15) { self.element(app, "playerTitle").label == "clip-03.mp4" })
        expectList(app, ["clip-01.mp4", "clip-02.mp4", "clip-03.mp4", "clip-04.mp4"], playing: "clip-03.mp4")

        // The last row, held by its lines, to the top.
        lines(app, "clip-04.mp4")
            .press(forDuration: 0.8, thenDragTo: lines(app, "clip-01.mp4"),
                   withVelocity: .slow, thenHoldForDuration: 0.5)
        expectList(app, ["clip-04.mp4", "clip-01.mp4", "clip-02.mp4", "clip-03.mp4"], playing: "clip-03.mp4")

        let repeatAll = element(app, "playerQueueMode-repeatAll")
        repeatAll.tap()
        XCTAssertTrue(wait(5) { repeatAll.isSelected }, "repeating the list")
        element(app, "playerPanel").waitUntilStill()
        shot("list-repeat")
        repeatAll.tap()
        XCTAssertTrue(wait(5) { !repeatAll.isSelected }, "in order again")

        listItem(app, "clip-02.mp4").press(forDuration: 1.2)
        let remove = app.buttons["从列表里拿掉"]
        XCTAssertTrue(remove.waitToAppear(timeout: 5))
        sleep(2)
        XCTAssertEqual(app.keyboards.count, 0, "no keyboard on the player page")
        shot("list-menu")
        remove.tap()
        expectList(app, ["clip-04.mp4", "clip-01.mp4", "clip-03.mp4"], playing: "clip-03.mp4")
        XCTAssertEqual(element(app, "playerTitle").label, "clip-03.mp4")
    }

    /// Opens a clip of the app's own folder from the sources page.
    @MainActor
    private func openClip(_ name: String) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-memorySecrets", "-muteForTesting",
            "-veloxKeepControls", "-appearance", "dark", "-stillAnimations",
        ]
        app.launch()
        // A tab on the iPhone, a row of the sidebar on the iPad, which lies down.
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        let tab = isPad ? app.cells.staticTexts["文件源"].firstMatch : app.buttons["文件源"].firstMatch
        XCTAssertTrue(tab.waitToAppear(timeout: 30))
        tab.tap()
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'source-'")).firstMatch
        XCTAssertTrue(source.waitToAppear(timeout: 20))
        source.tap()
        // The device's page lists the app's own folder first among its sources.
        let folder = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Velox 文件夹'")).firstMatch
        XCTAssertTrue(folder.waitToAppear(timeout: 20))
        folder.tap()
        let file = element(app, "sourceRow-" + name)
        XCTAssertTrue(file.waitToAppear(timeout: 20))
        file.tap()
        return app
    }

    @MainActor
    private func listItem(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons.matching(identifier: "playerListItem")
            .matching(NSPredicate(format: "label BEGINSWITH %@", name)).firstMatch
    }

    /// The system's lines at the right of a row.
    @MainActor
    private func lines(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND label ENDSWITH '重新排序'", "对" + name))
            .firstMatch
    }

    /// The rows from the top down, and which one is marked as playing.
    @MainActor
    private func expectList(_ app: XCUIApplication, _ names: [String], playing: String) {
        func rows() -> [XCUIElement] {
            app.buttons.matching(identifier: "playerListItem").allElementsBoundByIndex
                .sorted { $0.frame.minY < $1.frame.minY }
        }
        func shown() -> [String] { rows().map { String($0.label.prefix { $0 != "，" }) } }
        XCTAssertTrue(wait(10) { shown() == names }, "the list shows \(shown())")
        XCTAssertEqual(
            rows().filter(\.isSelected).map { String($0.label.prefix { $0 != "，" }) }, [playing])
    }

    // MARK: - Helpers

    /// Opens the film four seconds late and waits for the middle key.
    @MainActor
    private func playSlowly(_ arguments: String...) throws -> XCUIApplication {
        let app = launch(["-playFile", try media("chaptered.mkv"), "-veloxSlowOpen", "4"] + arguments)
        XCTAssertTrue(element(app, "playerSurface").waitToAppear(timeout: 20))
        if arguments.contains("-veloxKeepControls") {
            XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= 2 }, "the film plays")
            XCTAssertTrue(element(app, "playerPlayPause").waitToAppear(timeout: 5))
        } else {
            sleep(6)
        }
        return app
    }

    /// Pause and play, three times over, with the middle key.
    @MainActor
    private func roundTrips(_ app: XCUIApplication, _ when: String) {
        let play = element(app, "playerPlayPause")
        for round in 1...3 {
            play.tap()
            XCTAssertTrue(wait(4) { play.label == "播放" }, "\(when), round \(round): pauses")
            play.tap()
            XCTAssertTrue(wait(4) { play.label == "暂停" }, "\(when), round \(round): plays on")
        }
    }

    @MainActor
    private func dragProgress(_ app: XCUIApplication, to share: Double) {
        let bar = element(app, "playerProgress")
        bar.coordinate(withNormalizedOffset: CGVector(dx: 0.1, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: bar.coordinate(withNormalizedOffset: CGVector(dx: share, dy: 0.5)),
                   withVelocity: .slow, thenHoldForDuration: 0.3)
    }

    private func media(_ name: String) throws -> String {
        guard let folder = environment["VELOX_PLAYER_MEDIA"] else { throw XCTSkip("no film") }
        return folder + "/" + name
    }

    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-memorySecrets", "-muteForTesting",
            // No position kept from an earlier test, which would move the start.
            "-playback.filePositions", "",
        ] + (arguments.contains("-appearance") ? [] : ["-appearance", "dark"]) + arguments
        app.launch()
        return app
    }

    /// Opens the chaptered film and waits until it is playing.
    @MainActor
    private func play(_ arguments: String...) throws -> XCUIApplication {
        let app = launch(["-playFile", try media("chaptered.mkv")] + arguments)
        if arguments.contains("-veloxKeepControls") {
            XCTAssertTrue(wait(20) { self.seconds(app, "playerDuration") > 3000 }, "the film opens")
        } else {
            XCTAssertTrue(element(app, "playerSurface").waitToAppear(timeout: 20))
            sleep(2)
        }
        return app
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    @MainActor
    private func atLeast44(_ element: XCUIElement) -> Bool {
        element.frame.width >= 43.5 && element.frame.height >= 43.5
    }

    /// "1:02:03" or "-12:05" as seconds.
    @MainActor
    private func seconds(_ app: XCUIApplication, _ identifier: String) -> Int {
        let element = element(app, identifier)
        guard element.exists else { return -1 }
        return element.label.trimmingCharacters(in: CharacterSet(charactersIn: "-"))
            .split(separator: ":").reduce(0) { $0 * 60 + (Int($1) ?? 0) }
    }

    @MainActor
    private func drag(_ app: XCUIApplication, from: CGVector, to: CGVector) {
        app.coordinate(withNormalizedOffset: from)
            .press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: to),
                   withVelocity: .slow, thenHoldForDuration: 0.3)
    }

    @MainActor
    private func wait(_ timeout: TimeInterval, until condition: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        repeat {
            if condition() { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        } while Date() < end
        return condition()
    }

    @MainActor
    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let prefix = isPad ? "ipad" : "iphone"
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(prefix)-\(name).png")
        XCTAssertNoThrow(try image.pngRepresentation.write(to: url))
    }
}
#endif
