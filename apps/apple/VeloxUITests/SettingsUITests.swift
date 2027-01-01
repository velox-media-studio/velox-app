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

    @MainActor
    func testAboutOpensTheLicenseOfAComponent() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "iPhone only")
        let app = launch(["-uiCase", "settings", "-uiAppearance", "light", "-uiPrefs", "velox.uitest.settings"])
        tap(app.buttons["settingsGear"].firstMatch)
        let licenses = app.buttons["settingsLicenses"]
        XCTAssertTrue(app.buttons["settingsSources"].waitForExistence(timeout: 20))
        for _ in 0..<4 where !licenses.isHittable { app.swipeUp() }
        tap(licenses)
        // The pages further into settings keep the tab bar away.
        let tab = app.tabBars.buttons["媒体库"]
        XCTAssertTrue(app.buttons["license-mpv"].waitForExistence(timeout: 8))
        XCTAssertFalse(tab.exists && tab.isHittable, "tab bar over the list")
        add(attachment("licenses"))
        tap(app.buttons["license-mpv"])
        XCTAssertTrue(app.buttons["licenseLGPL"].waitForExistence(timeout: 8))
        XCTAssertFalse(tab.exists && tab.isHittable, "tab bar over the text")
        add(attachment("license-text"))
        XCTAssertTrue(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'Copyright'"))
            .firstMatch.waitForExistence(timeout: 8))
    }

    @MainActor
    func testTheMovieMenuLeavesOutWhatIsNotMadeYet() {
        let app = launch(["-uiPage", "detail", "-uiCase", "default"])
        tap(app.buttons["moreButton"])
        XCTAssertTrue(app.buttons["文件信息"].firstMatch.waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["改匹配"].exists)
        XCTAssertFalse(app.buttons["在文件源里显示"].exists)
    }

    @MainActor
    private func attachment(_ name: String) -> XCTAttachment {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        return shot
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

    /// The gear of a tab's page opens settings over that tab, and coming back
    /// stays there, however often.
    @MainActor
    func testTheGearOpensSettingsFromEachTab() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "iPhone only")
        let app = launch(["-uiCase", "settings", "-uiAppearance", "dark", "-uiPrefs", "velox.uitest.settings"])
        let tabs = app.tabBars.buttons
        for name in ["文件源", "媒体库"] {
            tap(tabs[name])
            let gear = app.buttons["settingsGear"].firstMatch
            for visit in 1...2 {
                tap(gear)
                XCTAssertTrue(
                    app.buttons["settingsSources"].waitForExistence(timeout: 8), "\(name), visit \(visit)")
                wait(for: [expectation(for: NSPredicate(format: "hittable == false"), evaluatedWith: tabs[name])],
                     timeout: 8)
                // A page further into settings keeps the bar away.
                tap(app.buttons["settingsSources"])
                XCTAssertTrue(app.buttons["settingsSource-10"].waitForExistence(timeout: 8))
                XCTAssertFalse(tabs[name].isHittable)
                app.buttons.matching(identifier: "settingsBack").allElementsBoundByIndex
                    .last { $0.isHittable }?.tap()
                XCTAssertTrue(app.buttons["settingsSource-10"].waitForNonExistence(timeout: 8))
                XCTAssertFalse(tabs[name].isHittable)
                app.buttons.matching(identifier: "settingsBack").allElementsBoundByIndex
                    .last { $0.isHittable }?.tap()
                XCTAssertTrue(app.buttons["settingsSources"].waitForNonExistence(timeout: 8))
                XCTAssertTrue(tabs[name].waitForExistence(timeout: 8))
                XCTAssertTrue(tabs[name].isSelected, "Back on the tab it came from")
                XCTAssertTrue(gear.isHittable)
            }
        }
    }

    @MainActor
    func testRenamingASource() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "iPhone only")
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
    func testRemovingASourceReturnsToTheList() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "iPhone only")
        let app = openSource()
        tap(app.buttons["sourceRemove"])
        tap(app.alerts.buttons["移除"])
        XCTAssertTrue(app.buttons["settingsAddSource"].waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["settingsSource-10"].exists)
    }

    /// On the phone the tab bar is away under a source's settings, down to the
    /// last row, and comes back with the tab's page.
    @MainActor
    func testASourceInSettingsIsClearOfTheTabBar() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .phone, "iPhone only")
        let app = openSource()
        let bar = app.tabBars.buttons["媒体库"]
        let remove = app.buttons["sourceRemove"]
        for _ in 0..<6 { app.swipeUp() }
        sleep(1)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = "source-settings"
        shot.lifetime = .keepAlways
        add(shot)
        XCTAssertFalse(bar.isHittable, "the tab bar is over the page")
        XCTAssertTrue(remove.isHittable)
        XCTAssertLessThanOrEqual(remove.frame.maxY, app.windows.firstMatch.frame.maxY - 20)
        for _ in 0..<3 {
            app.buttons.matching(identifier: "settingsBack").allElementsBoundByIndex
                .last { $0.isHittable }?.tap()
            sleep(1)
        }
        wait(for: [expectation(for: NSPredicate(format: "hittable == true"), evaluatedWith: bar)], timeout: 8)
    }

    @MainActor
    func testTheLaunchCoverGivesWayToTheFirstPage() {
        var app = launch(["-uiCase", "nosources", "-launchCover"])
        XCTAssertTrue(app.buttons["first.share"].waitForExistence(timeout: 20))
        tap(app.buttons["settingsGear"].firstMatch)
        XCTAssertTrue(app.buttons["settingsSources"].waitForExistence(timeout: 5))
        app.terminate()
        app = launch(["-uiCase", "default", "-launchCover"])
        tap(app.buttons["settingsGear"].firstMatch)
        XCTAssertTrue(app.buttons["settingsSources"].waitForExistence(timeout: 5))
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

    @MainActor
    func testPreferredLanguagesAreKeptAcrossLaunches() {
        // A wide window opens on the sources; the category is named for it.
        let prefs = [
            "-uiPage", "settings", "-uiSettings", "playback", "-uiCase", "settings",
            "-uiPrefs", "velox.uitest.languages",
        ]
        var app = launch(prefs + ["-uiAppearance", "light"])
        var audio = app.buttons["settingsAudioLanguage"]
        var subtitle = app.buttons["settingsSubtitleLanguage"]
        XCTAssertTrue(audio.waitForExistence(timeout: 20))
        XCTAssertEqual(audio.value as? String, "原声")
        XCTAssertEqual(subtitle.value as? String, "跟随系统")
        keep("tracks-light")
        tap(subtitle)
        XCTAssertTrue(app.buttons["日本語"].firstMatch.waitForExistence(timeout: 10))
        keep("tracks-menu")
        tap(app.buttons["日本語"].firstMatch)
        tap(audio)
        tap(app.buttons["English"].firstMatch)
        app.terminate()
        app = launch(prefs + ["-uiAppearance", "dark", "-uiKeepPrefs"])
        audio = app.buttons["settingsAudioLanguage"]
        subtitle = app.buttons["settingsSubtitleLanguage"]
        XCTAssertTrue(audio.waitForExistence(timeout: 20))
        XCTAssertEqual(audio.value as? String, "English")
        XCTAssertEqual(subtitle.value as? String, "日本語")
        keep("tracks-dark")
    }

    @MainActor
    private func keep(_ name: String) {
        sleep(1)
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
#endif
