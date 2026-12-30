#if os(iOS)
import XCTest

/// Settings and the first-run page on a phone, against the sample clients.
final class SettingsUITests: XCTestCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments =
            ["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans"] + arguments
        app.launch()
        return app
    }

    @MainActor
    private func tap(_ element: XCUIElement) {
        XCTAssertTrue(element.waitForExistence(timeout: 20), element.description)
        element.tap()
    }

    /// From the library through settings to one source.
    @MainActor
    private func openSource() -> XCUIApplication {
        let app = launch(["-uiCase", "settings", "-uiAppearance", "dark", "-uiPrefs", "velox.uitest.settings"])
        tap(app.buttons["settingsGear"].firstMatch)
        tap(app.buttons["settingsSources"])
        tap(app.buttons["settingsSource-10"])
        XCTAssertTrue(app.buttons["sourceName"].waitForExistence(timeout: 8))
        return app
    }

    @MainActor
    func testRenamingASource() {
        let app = openSource()
        tap(app.buttons["sourceName"])
        let field = app.alerts.textFields.firstMatch
        tap(field)
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: 12) + "  阁楼  ")
        app.alerts.buttons["保存"].tap()
        let title = app.staticTexts["settingsTitle"]
        expectation(for: NSPredicate(format: "label == %@", "阁楼"), evaluatedWith: title)
        waitForExpectations(timeout: 8)
    }

    @MainActor
    func testRemovingASourceReturnsToTheList() {
        let app = openSource()
        tap(app.buttons["sourceRemove"])
        tap(app.alerts.buttons["移除"])
        XCTAssertTrue(app.buttons["settingsAddSource"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["settingsSource-10"].exists)
    }

    @MainActor
    func testFirstRunAddsAShareAndStartsScanning() {
        let app = launch(["-uiCase", "nosources", "-uiAppearance", "dark"])
        XCTAssertTrue(app.buttons["first.share"].waitForExistence(timeout: 20))
        XCTAssertFalse(app.tabBars.firstMatch.exists, "The first-run page stands alone")
        tap(app.buttons["first.share"])
        let field = app.textFields["addAddress"]
        tap(field)
        field.typeText("192.168.1.20\n")
        tap(app.buttons["addConnect"])
        declineSavePassword(app, then: app.buttons["addStartScan"])
        tap(app.buttons["addStartScan"])
        XCTAssertTrue(
            app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", "正在扫描"))
                .firstMatch.waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["first.share"].exists)
    }

    @MainActor
    func testAddingFromSettingsStaysThereUntilTheyAreLeft() {
        let app = launch(["-uiCase", "nosources", "-uiAppearance", "light"])
        tap(app.buttons["settingsGear"].firstMatch)
        tap(app.buttons["settingsSources"])
        tap(app.buttons["settingsAddSource"])
        tap(app.buttons["addShare"])
        let field = app.textFields["addAddress"]
        tap(field)
        field.typeText("192.168.1.20\n")
        tap(app.buttons["addConnect"])
        declineSavePassword(app, then: app.buttons["addStartScan"])
        tap(app.buttons["addStartScan"])
        let added = app.buttons["settingsSource-201"]
        XCTAssertTrue(added.waitForExistence(timeout: 10), "Still in settings")
        declineSavePassword(app, then: added)
        tap(app.buttons["settingsBack"].firstMatch)
        tap(app.buttons["settingsBack"].firstMatch)
        XCTAssertTrue(app.tabBars.firstMatch.waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["first.share"].exists)
    }

    @MainActor
    func testAppearanceIsKeptAcrossLaunches() {
        let prefs = ["-uiPage", "settings", "-uiPrefs", "velox.uitest.appearance"]
        var app = launch(prefs)
        tap(app.buttons["settingsAppearance"])
        tap(app.buttons["浅色"].firstMatch)
        // Kept in the result, to see that the page changed at once.
        sleep(1)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "appearance-light"
        shot.lifetime = .keepAlways
        add(shot)
        app.terminate()
        app = launch(prefs + ["-uiKeepPrefs"])
        let row = app.buttons["settingsAppearance"]
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        XCTAssertEqual(row.value as? String, "浅色")
    }
}
#endif
