#if os(iOS)
import XCTest

/// The player page held upright, on films opened from the app's own folder.
/// Skipped unless `VELOX_UPRIGHT` is set and that folder holds the test films
/// (`one.mkv`, `wide.mkv`, `tall.mkv`).
final class PlayerUprightUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_UPRIGHT"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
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
            XCTAssertTrue(element(app, identifier).waitForExistence(timeout: 5), identifier)
        }
        let play = element(app, "playerPlayPause")
        let playing = play.label
        play.tap()
        XCTAssertTrue(wait(5) { play.label != playing })

        let fit = element(app, "playerFit")
        XCTAssertEqual(fit.label, "适应")
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "填满" })
        shot("fill")
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "拉伸" })
        fit.tap()
        XCTAssertTrue(wait(5) { fit.label == "适应" })

        element(app, "playerRewind10").tap()
        element(app, "playerForward30").tap()

        for identifier in ["playerSubtitlesAudio", "playerSpeed", "playerMore"] {
            element(app, identifier).tap()
            let panel = element(app, "playerPanel")
            XCTAssertTrue(panel.waitForExistence(timeout: 5), identifier)
            XCTAssertFalse(element(app, "playerFit").exists, "the panel takes the controls' place")
            sleep(1)
            assertPanelBelowPicture(app)
            shot("panel-\(identifier)")
            element(app, "playerPanelClose").tap()
            XCTAssertTrue(element(app, "playerFit").waitForExistence(timeout: 5))
        }

        element(app, "playerLock").tap()
        XCTAssertTrue(element(app, "playerUnlock").waitForExistence(timeout: 5))
        XCTAssertFalse(element(app, "playerTurn").exists)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        XCTAssertGreaterThan(app.frame.height, app.frame.width, "a locked screen stays put")
        shot("locked")
        element(app, "playerUnlock").tap()
        XCUIDevice.shared.orientation = .portrait

        element(app, "playerClose").tap()
        XCTAssertTrue(element(app, "sourceRow-one.mkv").waitForExistence(timeout: 10))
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

        // Once the phone is that way itself, the page follows it again.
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
        XCTAssertTrue(element(app, "playerClose").waitForExistence(timeout: 5))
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
        let app = open("one.mkv", extra: ["-veloxFakeLink", "stalled"], turned: false)
        if !isPad { turnUpright(app) }
        let title = element(app, "playerLostTitle")
        XCTAssertTrue(title.waitForExistence(timeout: 10))
        XCTAssertTrue(element(app, "playerClose").isHittable)
        shot("lost")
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
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        sleep(1)
        assertPanelBelowPicture(app)
        shot("panel")
        element(app, "playerPanelClose").tap()
        XCTAssertTrue(element(app, "playerFit").waitForExistence(timeout: 5))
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

    /// Opens a film through the sources tab. `turned` turns the phone onto its
    /// side once it plays, the way it is held for a wide film.
    @MainActor
    private func open(
        _ film: String, extra: [String] = [], keepControls: Bool = true, turned: Bool = true
    ) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-uiPrefs", "velox.upright.ui",
        ] + (keepControls ? ["-veloxKeepControls"] : []) + extra
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        let tab = (isPad ? app.cells : app.buttons).matching(NSPredicate(format: "label IN {'文件源','Sources'}")).firstMatch
        if isPad && !tab.waitForExistence(timeout: 5) {
            // The sidebar of an iPad is out when it lies down.
            XCUIDevice.shared.orientation = .landscapeLeft
        }
        XCTAssertTrue(tab.waitForExistence(timeout: 30))
        tab.tap()
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'source-'")).firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 20))
        source.tap()
        let folder = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Velox'")).firstMatch
        if folder.waitForExistence(timeout: 5) { folder.tap() }
        let row = element(app, "sourceRow-\(film)")
        XCTAssertTrue(row.waitForExistence(timeout: 60))
        for _ in 0..<6 where !row.isHittable { app.swipeUp() }
        row.tap()
        if isPad { XCUIDevice.shared.orientation = .portrait }
        if turned && !isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        XCTAssertTrue(element(app, "playerSurface").waitForExistence(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitForNonExistence(timeout: 30))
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
