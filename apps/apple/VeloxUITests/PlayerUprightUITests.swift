#if os(iOS)
import XCTest

/// The player page held upright. Skipped unless `VELOX_UPRIGHT` names a folder
/// holding the test films (`one.mkv`, `wide.mkv`, `tall.mkv`).
final class PlayerUprightUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_UPRIGHT"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func test01EveryButtonAnswers() throws {
        try XCTSkipIf(isPad)
        let app = open("one.mkv")
        turnUpright(app)
        shot("controls")

        for identifier in ["playerClose", "playerLock", "playerTurn", "playerTitle", "playerRewind10",
                           "playerPlayPause", "playerForward30", "playerSubtitlesAudio", "playerSpeed",
                           "playerFit", "playerMore"] {
            XCTAssertTrue(element(app, identifier).waitToAppear(timeout: 5), identifier)
        }
        let play = element(app, "playerPlayPause")
        let playing = play.label
        play.tap()
        XCTAssertTrue(wait(5) { play.label != playing })

        let fit = element(app, "playerFit")
        XCTAssertEqual(fit.label, "适应")
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "填满" })
        // Paused: the old frame is up until the player draws at the new size.
        shot("fill")
        sleep(1)
        shot("fill-later")
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "拉伸" })
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "适应" })

        element(app, "playerRewind10").tap()
        element(app, "playerForward30").tap()

        for identifier in ["playerSubtitlesAudio", "playerSpeed", "playerMore"] {
            element(app, identifier).tap()
            let panel = element(app, "playerPanel")
            XCTAssertTrue(panel.waitToAppear(timeout: 5), identifier)
            XCTAssertFalse(element(app, "playerFit").exists, "the panel takes the controls' place")
            element(app, "playerPanel").waitUntilStill()
            assertPanelBelowPicture(app)
            shot("panel-\(identifier)")
            element(app, "playerPanelClose").tap()
            XCTAssertTrue(element(app, "playerFit").waitToAppear(timeout: 5))
        }

        element(app, "playerLock").tap()
        XCTAssertTrue(element(app, "playerUnlock").waitToAppear(timeout: 5))
        XCTAssertFalse(element(app, "playerTurn").exists)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        XCTAssertGreaterThan(app.frame.height, app.frame.width, "a locked screen stays put")
        shot("locked")
        // The button goes away by itself; a tap on the page brings it back.
        let unlock = element(app, "playerUnlock")
        if unlock.waitToDisappear(timeout: 6) {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.4)).tap()
        }
        XCTAssertTrue(unlock.waitToAppear(timeout: 5))
        unlock.tap()
        XCUIDevice.shared.orientation = .portrait

        element(app, "playerClose").tap()
        XCTAssertTrue(element(app, "playerClose").waitToDisappear(timeout: 10))
    }

    @MainActor
    func test02TheTurnButtonAndTheDevice() throws {
        try XCTSkipIf(isPad)
        let app = open("one.mkv")
        let turn = element(app, "playerTurn")
        XCTAssertTrue(wait(10) { app.frame.width > app.frame.height }, "a wide film opens sideways")
        XCTAssertEqual(turn.label, "转成竖屏")

        // The button turns the page while the phone is held still.
        turn.tap()
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
        XCTAssertEqual(element(app, "playerTurn").label, "转成横屏")
        element(app, "playerTurn").tap()
        XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
        element(app, "playerTurn").tap()
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })

        // It holds although the phone is still on its side.
        sleep(2)
        XCTAssertGreaterThan(app.frame.height, app.frame.width)

        // Once the phone is that way itself, the page follows it again.
        XCUIDevice.shared.orientation = .portrait
        sleep(2)
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
    }

    @MainActor
    func test03TurningWithTheControlsAway() throws {
        try XCTSkipIf(isPad)
        let app = open("wide.mkv", keepControls: false)
        XCTAssertTrue(wait(20) { !self.element(app, "playerClose").exists })
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
        sleep(2)
        // Compared by eye: the picture is where it is with the controls up.
        shot("hidden")
        element(app, "playerSurface").coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)).tap()
        XCTAssertTrue(element(app, "playerClose").waitToAppear(timeout: 5))
        sleep(1)
        shot("shown")
    }

    @MainActor
    func test04ATallFilmOpensUpright() throws {
        try XCTSkipIf(isPad)
        let app = open("tall.mkv", turned: false)
        XCTAssertGreaterThan(app.frame.height, app.frame.width)
        shot("tall")
    }

    @MainActor
    func test05NoLink() throws {
        // With the link gone there is no turn button; the phone itself is turned.
        let app = open("one.mkv", extra: ["-veloxFakeLink", "stalled"], turned: !isPad)
        if !isPad {
            XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
            turnUpright(app)
        }
        assertLostWordsInSight(app, above: app.frame.height)
        XCTAssertTrue(element(app, "playerClose").isHittable)
        shot("lost")
    }

    @MainActor
    func test07NoLinkWithNoRoomUnderThePicture() throws {
        try XCTSkipIf(isPad)
        var app = open("tall.mkv", extra: ["-veloxFakeLink", "stalled"], turned: false)
        assertLostWordsInSight(app, above: app.frame.height)
        shot("lost-tall")
        app.terminate()

        app = open("one.mkv", extra: ["-veloxFakeLink", "stalled", "-veloxPanel", "picture"], turned: true)
        XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
        turnUpright(app)
        XCTAssertTrue(app.buttons["填满"].waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        assertLostWordsInSight(app, above: element(app, "playerPanel").frame.minY)
        shot("lost-panel")
        app.buttons["填满"].tap()
        element(app, "playerPanelClose").tap()
        sleep(1)
        assertLostWordsInSight(app, above: app.frame.height)
        shot("lost-fill")
    }

    @MainActor
    private func assertLostWordsInSight(_ app: XCUIApplication, above bottom: CGFloat) {
        let title = element(app, "playerLostTitle")
        let message = element(app, "playerLostText")
        XCTAssertTrue(title.waitToAppear(timeout: 10))
        XCTAssertTrue(wait(5) { message.frame.maxY <= bottom && title.frame.minY >= 0 },
                      "\(title.frame) \(message.frame) above \(bottom)")
    }

    @MainActor
    func test06ThePad() throws {
        try XCTSkipUnless(isPad)
        XCUIDevice.shared.orientation = .portrait
        let app = open("one.mkv", turned: false)
        XCTAssertGreaterThan(app.frame.height, app.frame.width)
        XCTAssertFalse(element(app, "playerTurn").exists, "an iPad has no turn button")
        shot("controls")
        element(app, "playerMore").tap()
        XCTAssertTrue(element(app, "playerPanel").waitToAppear(timeout: 5))
        element(app, "playerPanel").waitUntilStill()
        assertPanelBelowPicture(app)
        shot("panel")
        element(app, "playerPanelClose").tap()
        XCTAssertTrue(element(app, "playerFit").waitToAppear(timeout: 5))
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
        shot("sideways")
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
    }

    // MARK: Helpers

    /// The picture of these films is 16:9, the width of the screen and no
    /// higher up than the status bar, so its bottom edge is known.
    @MainActor
    private func assertPanelBelowPicture(_ app: XCUIApplication) {
        let picture = min(app.frame.width * 9 / 16, isPad ? 500 : 340)
        XCTAssertGreaterThanOrEqual(element(app, "playerPanel").frame.minY, 20 + picture)
    }

    @MainActor
    private func turnUpright(_ app: XCUIApplication) {
        XCUIDevice.shared.orientation = .portrait
        if app.frame.width > app.frame.height {
            element(app, "playerTurn").tap()
        }
        XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
        sleep(1)
    }

    /// Opens one of the test films. `turned` turns the phone onto its side
    /// once it plays, the way it is held for a wide film.
    @MainActor
    private func open(
        _ film: String, extra: [String] = [], keepControls: Bool = true, turned: Bool = true
    ) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-appearance", "dark", "-uiPrefs", "velox.upright.ui",
            "-playFile", "\(environment["VELOX_UPRIGHT"] ?? "")/\(film)",
        ] + (keepControls ? ["-veloxKeepControls"] : []) + extra
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        XCTAssertTrue(element(app, "playerSurface").waitToAppear(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitToDisappear(timeout: 30))
        sleep(2)
        if turned && !isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        return app
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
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
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let prefix = isPad ? "ipad" : "iphone"
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(prefix)-\(name).png")
        XCTAssertNoThrow(try XCUIScreen.main.screenshot().pngRepresentation.write(to: url))
    }
}
#endif
