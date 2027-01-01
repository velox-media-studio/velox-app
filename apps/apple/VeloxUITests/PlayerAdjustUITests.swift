#if os(iOS)
import XCTest

/// The speed and timer panel on a film opened from the app's own folder, so
/// that it has a list. Skipped unless `VELOX_ADJUST` names a folder that holds
/// `chaptered.mkv`, a film of an hour or more. The tests put it into the app's
/// folder themselves, which only a simulator allows.
final class PlayerAdjustUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_ADJUST"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
    }

    @MainActor
    func test01LoopTimerAndClose() throws {
        let app = try open(language: "zh-Hans")
        XCTAssertEqual(element(app, "playerLoopA").label, "设 A 点")
        tap(app, "playerLoopA")
        XCTAssertTrue(wait(5) { self.element(app, "playerLoopA").label.hasPrefix("A ") })
        sleep(2)
        tap(app, "playerLoopB")
        XCTAssertTrue(wait(5) { self.element(app, "playerLoopB").label.hasPrefix("B ") })
        var last = seconds(app)
        XCTAssertTrue(wait(12) {
            let now = self.seconds(app)
            defer { last = now }
            return now < last
        }, "the time goes back to A")
        tap(app, "playerSleep-15")
        XCTAssertTrue(element(app, "playerSleepLeft").waitForExistence(timeout: 5))
        let left = element(app, "playerSleepLeft").label
        XCTAssertTrue(left.hasPrefix("还有 1"), left)
        XCTAssertTrue(wait(5) { self.element(app, "playerSleepLeft").label != left }, "it counts down")
        XCTAssertTrue(element(app, "playerProgress").value.debugDescription.contains("A-B 循环"))
        swipePanel(app, up: false)
        shot("loop-timer")
        swipePanel(app, up: true)
        swipePanel(app, up: true)
        XCTAssertTrue(element(app, "playerAfter-close").isHittable, "the last row is not covered")
        shot("bottom")
        if !isPad {
            XCUIDevice.shared.orientation = .portrait
            sleep(3)
            swipePanel(app, up: true)
            shot("upright-bottom")
            swipePanel(app, up: false)
            shot("upright-loop-timer")
            XCUIDevice.shared.orientation = .landscapeLeft
            sleep(3)
        }

        tap(app, "playerNextFrame")
        sleep(1)
        let still = seconds(app)
        sleep(3)
        XCTAssertLessThanOrEqual(seconds(app) - still, 0, "stepping pauses")
        tap(app, "playerLoopClear")
        XCTAssertTrue(wait(5) { self.element(app, "playerLoopA").label == "设 A 点" })
        XCTAssertEqual(element(app, "playerLoopB").label, "设 B 点")

        // Only the very end leaves no room for B: anywhere else it is put a
        // second after A.
        tap(app, "playerAfter-pause")
        tap(app, "playerPanelClose")
        let line = element(app, "playerProgress")
        XCTAssertTrue(line.waitForExistence(timeout: 5))
        dragToEnd(line)
        sleep(2)
        element(app, "playerSpeed").tap()
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        tap(app, "playerLoopA")
        tap(app, "playerLoopB")
        XCTAssertTrue(app.staticTexts["离 A 点太近"].waitForExistence(timeout: 5))
        XCTAssertEqual(element(app, "playerLoopB").label, "设 B 点")
        shot("loop-too-close")
        tap(app, "playerLoopClear")

        tap(app, "playerAfter-close")
        XCTAssertTrue(wait(5) { self.element(app, "playerAfter-close").isSelected })
        tap(app, "playerPanelClose")
        let bar = element(app, "playerProgress")
        XCTAssertTrue(bar.waitForExistence(timeout: 5))
        // The film stands at its end: play it again before dragging there anew.
        tap(app, "playerPlayPause")
        XCTAssertTrue(wait(10) { self.seconds(app) < 60 }, "it plays from the start")
        sleep(2)
        dragToEnd(bar)
        XCTAssertTrue(bar.waitForNonExistence(timeout: 20), "the page closes by itself")
    }

    @MainActor
    func test02English() throws {
        let app = try open(language: "en")
        tap(app, "playerLoopA")
        sleep(2)
        tap(app, "playerLoopB")
        tap(app, "playerSleep-30")
        swipePanel(app, up: false)
        shot("en")
        swipePanel(app, up: true)
        swipePanel(app, up: true)
        shot("en-bottom")
        if !isPad {
            XCUIDevice.shared.orientation = .portrait
            sleep(3)
            shot("en-upright")
        }
    }

    @MainActor
    private func dragToEnd(_ bar: XCUIElement) {
        bar.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: bar.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 0.5)),
                   withVelocity: .default, thenHoldForDuration: 0.3)
    }

    /// Opens the film through the sources tab and brings up the panel, lying down.
    @MainActor
    private func open(language: String) throws -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(\(language))", "-AppleLocale", language == "en" ? "en_US" : "zh_CN",
            "-memorySecrets", "-muteForTesting", "-veloxKeepControls",
        ]
        // The sidebar of an iPad is out when it lies down.
        if isPad { XCUIDevice.shared.orientation = .landscapeLeft }
        // The app's folder exists once it has run.
        app.launch()
        app.terminate()
        try putFilm()
        app.launch()
        // A tab on the phone, a row of the sidebar on the pad.
        let tab = (isPad ? app.cells : app.buttons).matching(NSPredicate(format: "label IN {'文件源','Sources'}")).firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 30))
        tab.tap()
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'source-'")).firstMatch
        XCTAssertTrue(source.waitForExistence(timeout: 20))
        source.tap()
        let folder = app.buttons.matching(NSPredicate(format: "label BEGINSWITH 'Velox'")).firstMatch
        if folder.waitForExistence(timeout: 5) { folder.tap() }
        let row = element(app, "sourceRow-chaptered.mkv")
        XCTAssertTrue(row.waitForExistence(timeout: 60))
        row.tap()
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(element(app, "playerSpeed").waitForExistence(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitForNonExistence(timeout: 30))
        element(app, "playerSpeed").tap()
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        return app
    }

    /// Copies the film into the app's Documents, found by the bundle it belongs
    /// to among the containers beside the test runner's own.
    private func putFilm() throws {
        let files = FileManager.default
        let film = URL(fileURLWithPath: environment["VELOX_ADJUST"] ?? "").appendingPathComponent("chaptered.mkv")
        let containers = URL(fileURLWithPath: NSHomeDirectory()).deletingLastPathComponent()
        let app = try files.contentsOfDirectory(at: containers, includingPropertiesForKeys: nil).first {
            let about = $0.appendingPathComponent(".com.apple.mobile_container_manager.metadata.plist")
            return NSDictionary(contentsOf: about)?["MCMMetadataIdentifier"] as? String
                == "io.github.veloxmediastudio.velox"
        }
        let target = try XCTUnwrap(app, "the app's folder").appendingPathComponent("Documents/chaptered.mkv")
        if !files.fileExists(atPath: target.path) { try files.copyItem(at: film, to: target) }
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Scrolls the panel until the button can be touched.
    @MainActor
    private func tap(_ app: XCUIApplication, _ identifier: String) {
        let target = element(app, identifier)
        XCTAssertTrue(target.waitForExistence(timeout: 5), identifier)
        for up in [true, true, true, false, false, false] where !target.isHittable {
            swipePanel(app, up: up)
        }
        XCTAssertGreaterThanOrEqual(target.frame.height, identifier == "playerProgress" ? 0 : 43.5, identifier)
        target.tap()
    }

    @MainActor
    private func swipePanel(_ app: XCUIApplication, up: Bool) {
        let panel = element(app, "playerPanel")
        guard panel.exists else { return }
        panel.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: up ? 0.75 : 0.35))
            .press(forDuration: 0.02, thenDragTo: panel.coordinate(
                withNormalizedOffset: CGVector(dx: 0.5, dy: up ? 0.3 : 0.8)))
        sleep(1)
    }

    @MainActor
    private func seconds(_ app: XCUIApplication) -> Int {
        element(app, "playerCurrentTime").label.split(separator: ":").reduce(0) { $0 * 60 + (Int($1) ?? 0) }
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
