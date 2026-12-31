#if os(iOS)
import XCTest

/// Adds a real WebDAV share and plays from it, taking a screenshot of each step.
/// Skipped unless `VELOX_DEMO_ADDRESS` is set.
///
/// The share needs a `Movies` folder holding two videos of at least two minutes
/// and a `Series/Garden Notes/Season 1` folder with a screenful of episodes. The
/// test asks for the server to be stopped, started or given another password by
/// writing a line to `$VELOX_DEMO_CONTROL`; whoever runs it carries that out and
/// deletes the file.
final class LiveShareUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private let first = "Harbor Morning 1080p.mp4"
    private let second = "Mountain Railway 2160p.mp4"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testAddBrowsePlayAndRecover() throws {
        guard let address = environment["VELOX_DEMO_ADDRESS"],
            let user = environment["VELOX_DEMO_USER"],
            let password = environment["VELOX_DEMO_PASSWORD"]
        else { throw XCTSkip("no demo share") }

        let app = launch("-veloxKeepControls")
        add(app, address: address, user: user, password: password)
        open(app, "Movies")
        XCTAssertTrue(row(app, first).waitForExistence(timeout: 15))
        shot("05-folder")

        // Play, then jump to the middle.
        row(app, first).tap()
        waitForPicture(app)
        shot("06-playing")
        // From here a failure does not end the test: the later cases still run.
        continueAfterFailure = true
        seek(app, to: 0.5)
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= 70 })
        waitForPicture(app)
        shot("07-after-seek")

        close(app)
        XCTAssertTrue(row(app, first).waitForExistence(timeout: 10))
        sleep(2)
        shot("08-progress-in-folder")

        row(app, first).tap()
        waitForPicture(app)
        XCTAssertGreaterThanOrEqual(seconds(app, "playerCurrentTime"), 60)
        shot("09-resumed")
        close(app)

        keepsItsPlace(app)

        // The server is down when the video is tapped.
        open(app, "Movies")
        server("stop")
        row(app, first).tap()
        XCTAssertTrue(app.staticTexts["playerErrorTitle"].waitForExistence(timeout: 90))
        shot("11-server-stopped")
        server("start")
        app.buttons["playerRetry"].tap()
        waitForPicture(app)
        shot("12-server-back")
        close(app)

        // The network goes away while a video plays.
        row(app, second).tap()
        waitForPicture(app)
        seek(app, to: 0.5)
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= 70 })
        waitForPicture(app)
        server("stop")
        seek(app, to: 0.85)
        XCTAssertTrue(app.staticTexts["playerErrorTitle"].waitForExistence(timeout: 120))
        shot("13-lost-while-playing")
        server("start")
        if app.buttons["playerRetry"].exists {
            app.buttons["playerRetry"].tap()
            waitForPicture(app)
            XCTAssertGreaterThanOrEqual(seconds(app, "playerCurrentTime"), 70)
            shot("14-back-after-retry")
        }
        close(app)

        // The password changed since the source was added. The folder reads its
        // listing again after the player closes: let that finish first.
        XCTAssertTrue(row(app, first).waitForExistence(timeout: 15))
        sleep(5)
        server("password changed-\(password)")
        row(app, first).tap()
        XCTAssertTrue(app.staticTexts["playerErrorTitle"].waitForExistence(timeout: 90))
        shot("15-password-changed")
        close(app)
        server("password \(password)")
    }

    /// Real touches on the progress bar, with the controls hiding as they do
    /// for a person. After each the film has to go on.
    @MainActor
    func testDragsTheProgressBar() throws {
        guard let address = environment["VELOX_DEMO_ADDRESS"],
            let user = environment["VELOX_DEMO_USER"],
            let password = environment["VELOX_DEMO_PASSWORD"]
        else { throw XCTSkip("no demo share") }

        let app = launch()
        add(app, address: address, user: user, password: password)
        open(app, "Movies")
        row(app, first).tap()
        waitForPicture(app)
        continueAfterFailure = true
        let bar = progressFrame(app)

        // Press, drag and lift.
        drag(app, bar, from: 0.05, to: 0.3)
        goesOn(app, near: 54, "a drag")

        // A tap on the track goes there.
        let spot = point(app, bar, 0.6)
        showControls(app)
        spot.tap()
        goesOn(app, near: 108, "a tap")

        drag(app, bar, from: 0.6, to: 0)
        goesOn(app, near: 0, "a drag to the far left")

        drag(app, bar, from: 0.05, to: 1)
        XCTAssertTrue(wait(10) { self.seconds(app, "playerCurrentTime") == 180 }, "the far right is the end")
        shot("17-dragged-to-the-end")
        drag(app, bar, from: 0.99, to: 0.3)
        sleep(1)
        let play = app.buttons["playerPlayPause"]
        print("velox-check after dragging back from the end: \(play.label)")
        if play.label == "播放" {
            showControls(app)
            play.tap()
        }
        goesOn(app, near: 54, "a drag back from the end")

        // Held for longer than the controls stay up by themselves.
        let (held, release) = (point(app, bar, 0.3), point(app, bar, 0.5))
        later("shot 4 ios-16-held")
        showControls(app)
        held.press(forDuration: 0.2, thenDragTo: release, withVelocity: .default, thenHoldForDuration: 6)
        goesOn(app, near: 90, "a long hold")

        let quick = [(0.5, 0.7), (0.7, 0.2), (0.2, 0.8), (0.8, 0.35), (0.35, 0.45)].map {
            (point(app, bar, $0.0), point(app, bar, $0.1))
        }
        showControls(app)
        for (from, to) in quick {
            from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .fast, thenHoldForDuration: 0)
        }
        goesOn(app, near: 81, "five quick drags")

        let element = app.descendants(matching: .any)["playerProgress"].firstMatch
        print("velox-check progress bar: type \(element.elementType.rawValue) value \(element.value ?? "none")")
        XCTAssertTrue((element.value as? String)?.hasSuffix("，共 3:00") == true)
        showControls(app)
        shot("18-progress-bar")
        close(app)
    }

    @MainActor
    private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-flatGlass",
        ] + arguments
        app.launch()
        return app
    }

    /// A tap on the picture brings the controls up. Hidden controls still look
    /// tappable to the test, so it does not ask first.
    @MainActor
    private func showControls(_ app: XCUIApplication) {
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3)).tap()
    }

    /// A point on the progress bar, `fraction` of the way along. It is worked
    /// out from a frame read earlier: looking the bar up takes long enough for
    /// the controls to hide again.
    @MainActor
    private func point(_ app: XCUIApplication, _ bar: CGRect, _ fraction: CGFloat) -> XCUICoordinate {
        app.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: bar.minX + bar.width * fraction, dy: bar.midY))
    }

    @MainActor
    private func progressFrame(_ app: XCUIApplication) -> CGRect {
        let bar = app.descendants(matching: .any)["playerProgress"].firstMatch
        XCTAssertTrue(bar.waitForExistence(timeout: 5))
        return bar.frame
    }

    @MainActor
    private func drag(_ app: XCUIApplication, _ bar: CGRect, from: CGFloat, to: CGFloat) {
        let start = point(app, bar, from)
        let end = point(app, bar, to)
        showControls(app)
        start.press(forDuration: 0.3, thenDragTo: end)
    }

    /// The time is about where the finger left it, and moves on from there.
    @MainActor
    private func goesOn(_ app: XCUIApplication, near expected: Int, _ step: String) {
        XCTAssertTrue(wait(30) { abs(self.seconds(app, "playerCurrentTime") - expected) <= 12 }, "\(step): near")
        let start = seconds(app, "playerCurrentTime")
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= start + 3 }, "\(step): the time moves on")
        print("velox-check \(step): \(start) -> \(seconds(app, "playerCurrentTime"))")
    }

    /// Asks for something to be done while the test is busy with a gesture.
    private func later(_ command: String) {
        server(command)
    }

    @MainActor
    private func add(_ app: XCUIApplication, address: String, user: String, password: String) {
        // Without a source the first-run page stands where the tabs are. The
        // tabs show for a moment before the list of sources has loaded.
        let tab = app.buttons["文件源"].firstMatch
        let share = app.buttons["first.share"]
        if share.waitForExistence(timeout: 15) {
            share.tap()
        } else {
            tab.tap()
            let add = app.buttons["sourcesAdd"]
            XCTAssertTrue(add.waitForExistence(timeout: 20))
            add.tap()
            XCTAssertTrue(app.buttons["addShare"].waitForExistence(timeout: 8))
            app.buttons["addShare"].tap()
        }
        XCTAssertTrue(app.buttons["addKind-webdav"].waitForExistence(timeout: 8))
        app.buttons["addKind-webdav"].tap()
        let field = app.textFields["addAddress"]
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        field.tap()
        field.typeText(address + "\n")
        app.textFields["addUsername"].typeText(user + "\n")
        app.secureTextFields["addPassword"].typeText(password)
        shot("01-address")
        app.buttons["addConnect"].tap()
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        declineSavingThePassword(app)
        shot("02-folders")
        let rows = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
        // Nothing is picked for some shares: pick what is there.
        if !start.isEnabled {
            for index in 0..<rows.count { rows.element(boundBy: index).tap() }
        }
        start.tap()
        // Adding from the first-run page ends on the library.
        XCTAssertTrue(tab.waitForExistence(timeout: 30))
        tab.tap()
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'source-'")).firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        sleep(3)
        shot("03-source-added")
        source.tap()
        XCTAssertTrue(row(app, "Movies").waitForExistence(timeout: 15))
        shot("04-share-root")
    }

    /// The system may offer to keep the password, in a panel over the next page.
    /// It can still be sliding in at the first tap on it.
    @MainActor
    private func declineSavingThePassword(_ app: XCUIApplication) {
        let inApp = app.buttons["Not Now"]
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Not Now"]
        guard wait(6, { inApp.exists || system.exists }) else {
            return print("velox-check no offer to save the password")
        }
        sleep(1)
        var taps = 0
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(wait(30) {
            if start.isHittable { return true }
            for button in [inApp, system] where button.exists && button.isHittable {
                button.tap()
                taps += 1
                sleep(1)
                break
            }
            return false
        }, "the offer to save the password can be declined")
        print("velox-check declined saving the password, \(taps) taps")
    }

    /// A long folder, scrolled down, is where it was after playing from it.
    @MainActor
    private func keepsItsPlace(_ app: XCUIApplication) {
        app.buttons["sourceBack"].firstMatch.tap()
        open(app, "Series")
        open(app, "Garden Notes")
        open(app, "Season 1")
        let target = row(app, "Garden Notes S01E12.mp4")
        for _ in 0..<4 where !(target.exists && target.isHittable) { app.swipeUp(velocity: .slow) }
        XCTAssertTrue(target.isHittable)
        sleep(1)
        let before = target.frame
        target.tap()
        waitForPicture(app)
        close(app)
        XCTAssertTrue(target.waitForExistence(timeout: 10))
        sleep(2)
        XCTAssertEqual(target.frame.minY, before.minY, accuracy: 1)
        shot("10-same-place")
        for _ in 0..<3 { app.buttons["sourceBack"].firstMatch.tap() }
    }

    @MainActor
    private func row(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.descendants(matching: .any)["sourceRow-\(name)"].firstMatch
    }

    @MainActor
    private func open(_ app: XCUIApplication, _ folder: String) {
        let element = row(app, folder)
        XCTAssertTrue(element.waitForExistence(timeout: 15), folder)
        element.tap()
    }

    /// Waits for the video to move. The controls stay up for the whole test.
    @MainActor
    private func waitForPicture(_ app: XCUIApplication) {
        XCTAssertTrue(app.buttons["playerClose"].waitForExistence(timeout: 10))
        let loading = app.descendants(matching: .any)["playerLoading"].firstMatch
        XCTAssertTrue(wait(60) { !loading.exists && self.seconds(app, "playerCurrentTime") >= 0 })
        let start = seconds(app, "playerCurrentTime")
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= start + 2 })
    }

    @MainActor
    private func seek(_ app: XCUIApplication, to fraction: CGFloat) {
        point(app, progressFrame(app), fraction).tap()
    }

    @MainActor
    private func close(_ app: XCUIApplication) {
        let onError = app.buttons["playerErrorClose"]
        (onError.exists ? onError : app.buttons["playerClose"]).tap()
        XCTAssertTrue(wait(10) { !app.buttons["playerClose"].exists })
    }

    /// The time a label like `1:05` shows, or -1 when it is not on screen.
    @MainActor
    private func seconds(_ app: XCUIApplication, _ identifier: String) -> Int {
        let label = app.staticTexts[identifier].firstMatch
        guard label.exists else { return -1 }
        return label.label.split(separator: ":").reduce(0) { $0 * 60 + (Int($1) ?? 0) }
    }

    private func wait(_ timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        repeat {
            if condition() { return true }
            usleep(300_000)
        } while Date() < deadline
        return false
    }

    private func server(_ command: String) {
        guard let path = environment["VELOX_DEMO_CONTROL"] else {
            return XCTFail("no control file")
        }
        XCTAssertNoThrow(try command.write(toFile: path, atomically: true, encoding: .utf8))
        XCTAssertTrue(wait(30) { !FileManager.default.fileExists(atPath: path) }, command)
        sleep(1)
    }

    @MainActor
    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let url = URL(fileURLWithPath: directory).appendingPathComponent("ios-\(name).png")
        XCTAssertNoThrow(try image.pngRepresentation.write(to: url))
    }
}
#endif
