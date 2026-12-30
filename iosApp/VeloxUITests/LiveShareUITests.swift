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

        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-veloxKeepControls",
        ]
        app.launch()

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

        // The password changed since the source was added.
        server("password changed-\(password)")
        row(app, first).tap()
        XCTAssertTrue(app.staticTexts["playerErrorTitle"].waitForExistence(timeout: 90))
        shot("15-password-changed")
        close(app)
        server("password \(password)")
    }

    @MainActor
    private func add(_ app: XCUIApplication, address: String, user: String, password: String) {
        let tab = app.buttons["文件源"].firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 30))
        tab.tap()
        let add = app.buttons["sourcesAdd"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        XCTAssertTrue(app.buttons["addShare"].waitForExistence(timeout: 8))
        app.buttons["addShare"].tap()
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
        sleep(1)
        shot("02-folders")
        let rows = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
        // Nothing is picked for some shares: pick what is there.
        if !start.isEnabled {
            for index in 0..<rows.count { rows.element(boundBy: index).tap() }
        }
        // The sheet is still settling right after the folders arrive.
        XCTAssertTrue(wait(20) { start.isHittable }, "the scan button can be tapped")
        start.tap()
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'source-'")).firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        sleep(3)
        shot("03-source-added")
        source.tap()
        XCTAssertTrue(row(app, "Movies").waitForExistence(timeout: 15))
        shot("04-share-root")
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
        let bar = app.sliders["playerProgress"]
        XCTAssertTrue(bar.waitForExistence(timeout: 5))
        bar.adjust(toNormalizedSliderPosition: fraction)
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
