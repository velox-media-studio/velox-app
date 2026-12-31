#if os(iOS)
import UIKit
import XCTest

/// The search page: where its field and keyboard are, its states on sample
/// data, and a walk through a real share. Screenshots go to `VELOX_SHOTS`.
final class SearchUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    @MainActor private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testPhoneTabBringsFieldAndKeyboard() throws {
        try XCTSkipIf(isPad, "phone only")
        let app = launch("-uiPage", "library")
        let tab = app.tabBars.buttons["搜索"].firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 20))
        shot("tabbar")
        tab.tap()
        let field = app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        let keyboard = app.keyboards.firstMatch.waitForExistence(timeout: 8)
        sleep(1)
        shot("keyboard")
        print("SEARCH-FIELD \(field.frame) keyboard=\(keyboard) window=\(app.windows.firstMatch.frame)")
        XCTAssertTrue(keyboard, "the keyboard did not come up with the tab")
        XCTAssertEqual(app.searchFields.count, 1)
    }

    @MainActor
    func testPhoneStates() throws {
        try XCTSkipIf(isPad, "phone only")
        for appearance in ["dark", "light"] {
            for state in ["results", "recent", "nores", "person"] {
                let app = launch(
                    "-uiPage", "search", "-uiCase", "search-\(state)", "-uiAppearance", appearance)
                let marker = state == "results" ? app.buttons["searchBest"]
                    : state == "recent" ? app.buttons["searchRecent"].firstMatch
                    : state == "person" ? app.staticTexts["personName"]
                    : app.descendants(matching: .any)["searchNone"].firstMatch
                XCTAssertTrue(marker.waitForExistence(timeout: 20), state)
                sleep(1)
                XCTAssertFalse(app.buttons["continueAccessory"].exists, "the resume bar covers search")
                if state == "person" {
                    XCTAssertTrue(app.navigationBars.buttons.firstMatch.exists, "no back button")
                } else if state != "recent" {
                    print("SEARCH-TOP \(state) \(app.searchFields.firstMatch.frame.minY)")
                }
                shot("\(state)-\(appearance)")
                app.terminate()
            }
        }
        let large = launch("-uiPage", "search", "-uiCase", "search-offline", "-uiSize", "ax5", "-uiAppearance", "dark")
        XCTAssertTrue(large.buttons["searchBest"].waitForExistence(timeout: 20))
        sleep(1)
        shot("largest-type")
    }

    @MainActor
    func testPadResultsAndSidebarCategories() throws {
        try XCTSkipIf(!isPad, "iPad only")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch("-uiPage", "search", "-uiCase", "search-results", "-uiAppearance", "dark", "-uiLandscape")
        XCTAssertTrue(app.buttons["searchBest"].waitForExistence(timeout: 20))
        // The keyboard covers most of the results; its key to put it away is
        // the last one of the bottom row.
        if app.keyboards.firstMatch.exists {
            app.keyboards.firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.96, dy: 0.9)).tap()
        }
        sleep(2)
        shot("landscape")
        XCTAssertEqual(app.searchFields.count + app.textFields.matching(identifier: "searchField").count, 1)
        // A category of the sidebar opens the wall showing only that.
        let movies = app.cells.containing(.staticText, identifier: "电影").firstMatch
        XCTAssertTrue(movies.waitForExistence(timeout: 8))
        movies.tap()
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 15))
        sleep(2)
        shot("category")
        XCTAssertTrue(movies.isSelected)
        app.terminate()

        XCUIDevice.shared.orientation = .portrait
        let portrait = launch("-uiPage", "search", "-uiCase", "search-results", "-uiAppearance", "dark")
        XCTAssertTrue(portrait.buttons["searchBest"].waitForExistence(timeout: 20))
        sleep(1)
        // The sidebar left open in landscape comes along; put it away.
        let toggle = portrait.buttons.matching(NSPredicate(
            format: "identifier CONTAINS[c] %@ OR label CONTAINS[c] %@ OR label CONTAINS %@",
            "sidebar", "sidebar", "边栏")).firstMatch
        if portrait.cells.containing(.staticText, identifier: "电影").firstMatch.exists, toggle.exists {
            toggle.tap()
        }
        sleep(2)
        shot("portrait")
        portrait.terminate()

        let empty = launch("-uiPage", "search", "-uiAppearance", "dark")
        XCTAssertTrue(empty.textFields["searchField"].waitForExistence(timeout: 20))
        sleep(2)
        shot("cursor")
        // Typing lands in the field without tapping it.
        empty.typeText("wu")
        XCTAssertTrue(empty.buttons["searchBest"].waitForExistence(timeout: 8))
    }

    @MainActor
    func testSearchesARealShare() throws {
        guard let address = environment["VELOX_DEMO_ADDRESS"],
            let user = environment["VELOX_DEMO_USER"],
            let password = environment["VELOX_DEMO_PASSWORD"]
        else { throw XCTSkip("no demo share") }
        let app = launch()
        add(app, address: address, user: user, password: password)

        go(app, "搜索")
        let field = isPad ? app.textFields["searchField"] : app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        type(app, field, "雾")
        let best = app.buttons["searchBest"]
        XCTAssertTrue(best.waitForExistence(timeout: 120), "the scan never found the title")
        sleep(3)
        shot("live-results")

        // The search key puts the keyboard away and opens nothing.
        field.typeText("\n")
        XCTAssertTrue(app.keyboards.firstMatch.waitForNonExistence(timeout: 8), "the keyboard stayed")
        XCTAssertFalse(app.buttons["backButton"].firstMatch.waitForExistence(timeout: 3), "something opened")
        XCTAssertEqual(field.value as? String, "雾")

        best.tap()
        XCTAssertTrue(app.buttons["backButton"].firstMatch.waitForExistence(timeout: 15))
        shot("live-movie")
        app.buttons["backButton"].firstMatch.tap()
        XCTAssertTrue(best.waitForExistence(timeout: 8), "the results are gone after coming back")

        // Searching from inside a folder puts that folder first.
        go(app, "文件源")
        if !row(app, "电影").waitForExistence(timeout: 5) {
            let source = app.buttons.matching(NSPredicate(format: "label CONTAINS %@", "127.0.0.1")).firstMatch
            XCTAssertTrue(source.waitForExistence(timeout: 10), "no source to open")
            source.tap()
        }
        for folder in ["电影", "雾港 (2025)"] {
            XCTAssertTrue(app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier BEGINSWITH %@", "sourceRow-")).firstMatch.waitForExistence(timeout: 20))
            let entry = row(app, folder)
            for _ in 0..<25 where !(entry.exists && entry.isHittable) { app.swipeUp() }
            XCTAssertTrue(entry.isHittable, folder)
            entry.tap()
        }
        go(app, "搜索")
        let here = app.buttons.matching(
            NSPredicate(format: "identifier == %@ AND label CONTAINS %@", "searchRow-here", "1080p"))
        XCTAssertTrue(here.firstMatch.waitForExistence(timeout: 15), "nothing from the folder")
        let heading = app.staticTexts["在“雾港 (2025)”里"]
        XCTAssertTrue(heading.exists, "the folder group has no heading")
        XCTAssertLessThan(heading.frame.minY, best.frame.minY, "the folder is not first")
        shot("live-here")

        // A video plays at once and closing it comes back to the results.
        here.firstMatch.tap()
        let close = app.buttons["playerClose"]
        if !close.waitForExistence(timeout: 20) { app.windows.firstMatch.tap() }
        XCTAssertTrue(close.waitForExistence(timeout: 8), "the video did not open")
        sleep(2)
        shot("live-player")
        if !close.isHittable { app.windows.firstMatch.tap() }
        close.tap()
        XCTAssertTrue(here.firstMatch.waitForExistence(timeout: 15), "not back at the results")

        here.firstMatch.press(forDuration: 1.3)
        let show = app.buttons["在文件源里显示"]
        XCTAssertTrue(show.waitForExistence(timeout: 8), "no menu")
        shot("live-menu")
        show.tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH %@ AND identifier CONTAINS %@", "sourceRow-", "1080p")
        ).firstMatch.waitForExistence(timeout: 20), "the folder did not open")
        shot("live-folder")

        // An episode opens its show at that episode.
        go(app, "搜索")
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        replace(app, field, "三天后")
        let episode = app.buttons["searchRow-episodes"].firstMatch
        XCTAssertTrue(episode.waitForExistence(timeout: 30), "no episode")
        episode.tap()
        let title = app.staticTexts.matching(
            NSPredicate(format: "identifier BEGINSWITH %@ AND label ENDSWITH %@", "episodeTitle-", "三天后")).firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 15), "the episode is not on the page")
        sleep(1)
        XCTAssertTrue(title.isHittable, "the page did not stop at the episode")
        shot("live-episode")
        app.buttons["backButton"].firstMatch.tap()

        // More than a group holds.
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        replace(app, field, "20")
        let more = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "searchMore-")).firstMatch
        XCTAssertTrue(app.buttons["searchBest"].waitForExistence(timeout: 15))
        if app.keyboards.firstMatch.exists { field.typeText("\n") }
        for _ in 0..<12 where !(more.exists && more.isHittable) { app.swipeUp() }
        XCTAssertTrue(more.isHittable, "no group has more")
        more.tap()
        XCTAssertTrue(app.navigationBars.buttons.firstMatch.waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH %@", "searchRow-")).firstMatch.waitForExistence(timeout: 15))
        sleep(2)
        shot("live-more")
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(more.waitForExistence(timeout: 8), "not back at the results")

        for _ in 0..<12 where !field.isHittable { app.swipeDown() }
        replace(app, field, "江晚渡")
        let person = app.buttons["searchRow-people"].firstMatch
        XCTAssertTrue(person.waitForExistence(timeout: 15))
        person.tap()
        XCTAssertTrue(app.staticTexts["personName"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["searchPoster"].firstMatch.waitForExistence(timeout: 8))
        XCTAssertTrue(app.navigationBars.buttons.firstMatch.exists, "no back button")
        sleep(2)
        shot("live-person")
        app.navigationBars.buttons.firstMatch.tap()

        replace(app, field, "")
        XCTAssertTrue(app.buttons["searchRecent"].firstMatch.waitForExistence(timeout: 8))
        shot("live-recent")
    }

    /// A hardware keyboard on the iPad: Command-F, arrows, Return and Escape.
    @MainActor
    func testPadHardwareKeys() throws {
        try XCTSkipIf(!isPad, "iPad only")
        let app = launch("-uiPage", "library")
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30)
            || app.staticTexts.firstMatch.exists)
        sleep(2)
        app.typeKey("f", modifierFlags: .command)
        let field = app.textFields["searchField"]
        XCTAssertTrue(field.waitForExistence(timeout: 8), "Command-F")
        sleep(1)
        app.typeText("雾")
        XCTAssertTrue(app.buttons["searchBest"].waitForExistence(timeout: 8), "typing after Command-F")
        // Which of these the simulator delivers is written to the log, so one
        // that does not arrive leaves the others to be tried.
        let back = app.buttons["backButton"].firstMatch
        app.typeKey(.downArrow, modifierFlags: [])
        app.typeKey(.return, modifierFlags: [])
        var opened = back.waitForExistence(timeout: 8)
        print("SEARCH-KEYS arrow-then-key-return \(opened)")
        if !opened {
            app.typeKey("f", modifierFlags: .command)
            app.typeKey(.downArrow, modifierFlags: [])
            app.typeText("\n")
            opened = back.waitForExistence(timeout: 8)
            print("SEARCH-KEYS arrow-then-typed-return \(opened)")
        }
        if opened { back.tap() }
        let person = app.buttons["searchRow-people"].firstMatch
        XCTAssertTrue(person.waitForExistence(timeout: 8))
        for _ in 0..<6 where !person.isHittable { app.swipeUp() }
        person.tap()
        XCTAssertTrue(app.staticTexts["personName"].waitForExistence(timeout: 8))
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.staticTexts["personName"].waitForNonExistence(timeout: 8), "Escape on a pushed page")
        app.typeKey("f", modifierFlags: .command)
        sleep(1)
        app.typeKey(.escape, modifierFlags: [])
        XCTAssertTrue(app.buttons["searchRecent"].firstMatch.waitForExistence(timeout: 8)
            || app.staticTexts["searchHint"].exists, "Escape clears the field")
    }

    // MARK: Steps

    /// A tab, in the tab bar or in the iPad's sidebar. The keyboard's own
    /// search key has the same label, so it is left out.
    @MainActor
    private func go(_ app: XCUIApplication, _ name: String) {
        let inBar = app.tabBars.buttons[name].firstMatch
        let tab = inBar.waitForExistence(timeout: 8)
            ? inBar
            : app.buttons.matching(NSPredicate(format: "label == %@ AND identifier != %@", name, "Search")).firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 20), name)
        tab.tap()
    }

    @MainActor
    private func row(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.descendants(matching: .any)["sourceRow-\(name)"].firstMatch
    }

    @MainActor
    private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        var all = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-muteForTesting", "-flatGlass",
        ] + arguments
        // Any `-ui` argument would put the app on sample data.
        all += arguments.isEmpty ? ["-memorySecrets"] : ["-uiLang", "zh-Hans"]
        app.launchArguments = all
        app.launch()
        return app
    }

    @MainActor
    private func type(_ app: XCUIApplication, _ field: XCUIElement, _ text: String) {
        if !app.keyboards.firstMatch.exists { field.tap() }
        field.typeText(text)
        // A field still arriving can lose what was typed into it.
        if (field.value as? String)?.contains(text) != true {
            field.tap()
            field.typeText(text)
        }
    }

    /// Puts `text` in the field in place of what is there.
    @MainActor
    private func replace(_ app: XCUIApplication, _ field: XCUIElement, _ text: String) {
        field.coordinate(withNormalizedOffset: CGVector(dx: 0.8, dy: 0.5)).tap()
        let old = (field.value as? String) ?? ""
        let delete = String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count)
        field.typeText(delete + text)
    }

    @MainActor
    private func add(_ app: XCUIApplication, address: String, user: String, password: String) {
        let share = app.buttons["first.share"]
        if share.waitForExistence(timeout: 15) {
            share.tap()
        } else {
            // Added by an earlier run of this test.
            return
        }
        XCTAssertTrue(app.buttons["addKind-webdav"].waitForExistence(timeout: 8))
        app.buttons["addKind-webdav"].tap()
        let field = app.textFields["addAddress"]
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        field.tap()
        field.typeText(address + "\n")
        app.textFields["addUsername"].typeText(user + "\n")
        app.secureTextFields["addPassword"].typeText(password)
        app.buttons["addConnect"].tap()
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        declineSavePassword(app, then: start)
        if !start.isEnabled {
            let rows = app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
            for index in 0..<rows.count { rows.element(boundBy: index).tap() }
        }
        start.tap()
    }

    @MainActor
    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let device = isPad ? "ipad" : "iphone"
        let version = UIDevice.current.systemVersion.split(separator: ".").first.map(String.init) ?? ""
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(device)\(version)-\(name).png")
        XCTAssertNoThrow(try image.pngRepresentation.write(to: url))
    }
}
#endif
