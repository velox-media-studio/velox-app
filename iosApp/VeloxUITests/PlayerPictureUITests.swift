#if os(iOS)
import XCTest

/// The picture panel on a film opened from the app's own folder. Skipped unless
/// `VELOX_PICTURE` is set and that folder holds `chaptered.mkv`.
final class PlayerPictureUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_PICTURE"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
    }

    @MainActor
    func test01ChangesStayAfterTheAppIsOpenedAgain() throws {
        var app = open(language: "zh-Hans", keep: false)
        XCTAssertEqual(element(app, "playerFit").label, "适应")
        tap(app, "playerFit")
        XCTAssertTrue(wait(5) { self.element(app, "playerFit").label == "填满" })
        shot("fit-button")

        tap(app, "playerMore")
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        XCTAssertTrue(element(app, "playerFit-fill").isSelected)
        XCTAssertFalse(element(app, "playerColourReset").isEnabled)
        shot("panel")
        tap(app, "playerFit-stretch")
        tap(app, "playerAspect-classic")
        XCTAssertTrue(element(app, "playerAspect-classic").isSelected)
        tap(app, "playerRotate")
        XCTAssertEqual(element(app, "playerRotate").label, "旋转画面")
        XCTAssertEqual(element(app, "playerRotate").value as? String, "90 度")
        drag(app, "playerColour-brightness", to: 0.8)
        XCTAssertNotEqual(element(app, "playerColour-brightness").value as? String, "0")
        XCTAssertTrue(element(app, "playerColourReset").isEnabled)
        shot("changed")
        swipePanel(app, up: true)
        swipePanel(app, up: true)
        shot("decoding")
        XCTAssertTrue(element(app, "playerHardwareDecoding").isHittable, "the last row is not covered")
        tap(app, "playerDeinterlace-auto")

        app.terminate()
        app = open(language: "zh-Hans", keep: true)
        XCTAssertEqual(element(app, "playerFit").label, "拉伸")
        tap(app, "playerMore")
        XCTAssertTrue(element(app, "playerAspect-classic").waitForExistence(timeout: 5))
        XCTAssertTrue(element(app, "playerAspect-classic").isSelected)
        XCTAssertEqual(element(app, "playerRotate").value as? String, "90 度")
        XCTAssertNotEqual(element(app, "playerColour-brightness").value as? String, "0")
        tap(app, "playerColourReset")
        XCTAssertEqual(element(app, "playerColour-brightness").value as? String, "0")
        XCTAssertFalse(element(app, "playerColourReset").isEnabled)
    }

    @MainActor
    func test02PinchAndUpright() throws {
        let app = open(language: "en", keep: false)
        let surface = element(app, "playerSurface")
        surface.pinch(withScale: 2, velocity: 2)
        XCTAssertTrue(wait(5) { self.element(app, "playerFit").label == "Fill" })
        shot("pinched-out")
        surface.pinch(withScale: 0.5, velocity: -2)
        XCTAssertTrue(wait(5) { self.element(app, "playerFit").label == "Fit" })
        tap(app, "playerMore")
        shot("en")
        if !isPad {
            XCUIDevice.shared.orientation = .portrait
            sleep(3)
            shot("en-upright")
            tap(app, "playerRotate")
            sleep(2)
            // The picture turns, the screen does not.
            XCTAssertGreaterThan(app.frame.height, app.frame.width)
            shot("en-upright-turned")
            tap(app, "playerPanelClose")
            XCTAssertFalse(element(app, "playerFit").exists, "the upright phone has no fit button")
        }
    }

    /// Opens the film through the sources tab, lying down.
    @MainActor
    private func open(language: String, keep: Bool) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(\(language))", "-AppleLocale", language == "en" ? "en_US" : "zh_CN",
            "-memorySecrets", "-muteForTesting", "-veloxKeepControls", "-uiPrefs", "velox.picture.ui",
        ] + (keep ? ["-uiKeepPrefs"] : [])
        // The sidebar of an iPad is out when it lies down.
        XCUIDevice.shared.orientation = isPad ? .landscapeLeft : .portrait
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
        XCTAssertTrue(element(app, "playerMore").waitForExistence(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitForNonExistence(timeout: 30))
        return app
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Scrolls the panel until the control can be touched.
    @MainActor
    private func reach(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        let target = element(app, identifier)
        XCTAssertTrue(target.waitForExistence(timeout: 5), identifier)
        for up in [true, true, true, false, false, false] where !target.isHittable {
            swipePanel(app, up: up)
        }
        XCTAssertGreaterThanOrEqual(target.frame.height, 43.5, identifier)
        return target
    }

    @MainActor
    private func tap(_ app: XCUIApplication, _ identifier: String) {
        reach(app, identifier).tap()
    }

    @MainActor
    private func drag(_ app: XCUIApplication, _ identifier: String, to share: Double) {
        let slider = reach(app, identifier)
        slider.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: slider.coordinate(
                withNormalizedOffset: CGVector(dx: share, dy: 0.5)))
    }

    /// By the left edge, clear of the sliders.
    @MainActor
    private func swipePanel(_ app: XCUIApplication, up: Bool) {
        let panel = element(app, "playerPanel")
        guard panel.exists else { return }
        panel.coordinate(withNormalizedOffset: CGVector(dx: 0.07, dy: up ? 0.75 : 0.35))
            .press(forDuration: 0.02, thenDragTo: panel.coordinate(
                withNormalizedOffset: CGVector(dx: 0.07, dy: up ? 0.3 : 0.8)))
        sleep(1)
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
