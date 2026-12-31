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

        let tab = app.tabBars.buttons["搜索"].firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 20))
        tab.tap()
        let field = isPad ? app.textFields["searchField"] : app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        type(app, field, "雾")
        let best = app.buttons["searchBest"]
        XCTAssertTrue(best.waitForExistence(timeout: 120), "the scan never found the title")
        sleep(3)
        shot("live-results")
        best.tap()
        XCTAssertTrue(app.buttons["backButton"].firstMatch.waitForExistence(timeout: 15))
        shot("live-movie")
        app.buttons["backButton"].firstMatch.tap()
        XCTAssertTrue(best.waitForExistence(timeout: 8), "the results are gone after coming back")
        XCTAssertEqual(field.value as? String, "雾")

        // A folder opens among the sources.
        let row = app.buttons.matching(
            NSPredicate(format: "identifier == %@ AND label BEGINSWITH %@", "searchRow-files", "雾港 (2025)")).firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 30), "the folder never showed up")
        row.tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH %@", "sourceRow-")).firstMatch.waitForExistence(timeout: 20))
        shot("live-folder")

        // Back to search from inside that folder: its contents come first.
        tab.tap()
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        replace(app, field, "江晚渡")
        let person = app.buttons["searchRow-people"].firstMatch
        XCTAssertTrue(person.waitForExistence(timeout: 15))
        person.tap()
        XCTAssertTrue(app.staticTexts["personName"].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["searchPoster"].firstMatch.waitForExistence(timeout: 8))
        sleep(2)
        shot("live-person")
        app.navigationBars.buttons.firstMatch.tap()

        replace(app, field, "")
        XCTAssertTrue(app.buttons["searchRecent"].firstMatch.waitForExistence(timeout: 8))
        shot("live-recent")
    }

    // MARK: Steps

    @MainActor
    private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        var all = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-muteForTesting",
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
