#if os(iOS)
import XCTest

/// Finding servers on the network and what the pages say when they cannot.
final class NearbyUITests: XCTestCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func shoot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    /// Sample sources, with a search the system refuses.
    @MainActor
    private func sample(_ appearance: String, _ extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans",
            "-uiPage", "sources", "-uiAppearance", appearance,
        ] + extra
        app.launch()
        return app
    }

    @MainActor
    func testWithoutPermissionTheAddPageSaysSo() {
        for appearance in ["dark", "light"] {
            let app = sample(appearance, ["-uiNearbyDenied"])
            let add = app.buttons["sourcesAdd"]
            XCTAssertTrue(add.waitForExistence(timeout: 20))
            add.tap()
            XCTAssertTrue(app.staticTexts["addLocalNetwork"].waitForExistence(timeout: 8))
            XCTAssertTrue(app.buttons["addOpenSettings"].isHittable)
            sleep(1)
            shoot("permission-" + appearance)
            app.terminate()
        }
    }

    @MainActor
    func testADeniedFolderOffersAnotherAccount() {
        let app = sample("dark")
        let nas = app.descendants(matching: .any).matching(identifier: "source-10").firstMatch
        XCTAssertTrue(nas.waitForExistence(timeout: 20))
        sleep(1)
        shoot("files-home")
        nas.tap()
        let folder = app.descendants(matching: .any).matching(identifier: "sourceRow-备份").firstMatch
        XCTAssertTrue(folder.waitForExistence(timeout: 8))
        folder.tap()
        let other = app.buttons["sourceMessage-switchAccount"]
        XCTAssertTrue(other.waitForExistence(timeout: 8))
        sleep(1)
        shoot("folder-denied")
        other.tap()
        let username = app.textFields["addUsername"]
        XCTAssertTrue(username.waitForExistence(timeout: 8))
        XCTAssertEqual(username.value as? String, "guest")
        expectation(for: NSPredicate(format: "hasKeyboardFocus == true"), evaluatedWith: username)
        waitForExpectations(timeout: 5)
    }
}
#endif
