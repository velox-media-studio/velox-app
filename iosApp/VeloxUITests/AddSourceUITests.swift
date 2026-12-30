#if os(iOS)
import XCTest

/// The add source flow on a phone, against the sample setup client. Its
/// addresses are listed at the top of `SourceSetupSampleClient.swift`.
final class AddSourceUITests: XCTestCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    /// Opens "+", picks the network share and types the address and login.
    @MainActor
    private func fillForm(address: String) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans",
            "-uiPage", "sources", "-uiAppearance", "dark",
        ]
        app.launch()
        let add = app.buttons["sourcesAdd"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
        let share = app.buttons["addShare"]
        XCTAssertTrue(share.waitForExistence(timeout: 8))
        share.tap()
        let field = app.textFields["addAddress"]
        XCTAssertTrue(field.waitForExistence(timeout: 8))
        XCTAssertFalse(app.buttons["addConnect"].isEnabled)
        field.tap()
        // Return moves on to the next field.
        field.typeText(address + "\n")
        app.textFields["addUsername"].typeText("guest\n")
        app.secureTextFields["addPassword"].typeText("secret")
        return app
    }

    @MainActor
    private func connect(_ app: XCUIApplication) {
        let button = app.buttons["addConnect"]
        XCTAssertTrue(button.waitForExistence(timeout: 4))
        XCTAssertTrue(button.isHittable, "Connect has to stay above the keyboard")
        button.tap()
    }

    @MainActor
    func testAddingAShareShowsItInTheList() {
        let app = fillForm(address: "192.168.1.20")
        connect(app)
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 10))
        declineSavePassword(app, then: start)
        // A folder row is a toggle to accessibility, so match it by name only.
        let rows = app.descendants(matching: .any)
        XCTAssertTrue(rows["addFolder-影音/电影"].firstMatch.waitForExistence(timeout: 5))
        let ready = NSPredicate(format: "label == %@", "开始扫描，3 个文件夹")
        expectation(for: ready, evaluatedWith: start)
        waitForExpectations(timeout: 5)
        let photos = rows["addFolder-照片"].firstMatch
        XCTAssertFalse(photos.isSelected)
        photos.tap()
        XCTAssertTrue(photos.isSelected)
        XCTAssertEqual(start.label, "开始扫描，4 个文件夹")
        start.tap()

        let row = app.buttons["source-201"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        declineSavePassword(app, then: row)
        XCTAssertTrue(row.label.contains("Living-NAS"), row.label)
        XCTAssertTrue(row.label.contains("正在"), row.label)
        XCTAssertFalse(app.buttons["addClose"].exists)
    }

    @MainActor
    func testWrongPasswordKeepsWhatWasTyped() {
        let app = fillForm(address: "192.168.1.22")
        connect(app)
        let error = app.staticTexts["addError"]
        XCTAssertTrue(error.waitForExistence(timeout: 10))
        XCTAssertEqual(error.label, "用户名或密码不对。")
        XCTAssertEqual(app.textFields["addAddress"].value as? String, "192.168.1.22")
        XCTAssertEqual(app.textFields["addUsername"].value as? String, "guest")
        XCTAssertEqual((app.secureTextFields["addPassword"].value as? String)?.count, 6)

        // Closing asks first, and keeping on leaves the form as it was.
        app.buttons["addClose"].tap()
        let keep = app.alerts.buttons["继续添加"]
        XCTAssertTrue(keep.waitForExistence(timeout: 4))
        keep.tap()
        XCTAssertEqual(app.textFields["addAddress"].value as? String, "192.168.1.22")
    }

    @MainActor
    func testCancellingWhileConnecting() {
        let app = fillForm(address: "192.168.1.26")
        connect(app)
        let cancel = app.buttons["addCancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 6))
        XCTAssertFalse(app.textFields["addAddress"].isEnabled)
        cancel.tap()
        XCTAssertTrue(app.buttons["addConnect"].waitForExistence(timeout: 4))
        XCTAssertTrue(app.buttons["addConnect"].isEnabled)
        XCTAssertTrue(app.textFields["addAddress"].isEnabled)
        XCTAssertEqual(app.textFields["addAddress"].value as? String, "192.168.1.26")
        XCTAssertFalse(app.staticTexts["addError"].exists)
    }

    @MainActor
    func testTrustingACertificateConnects() {
        let app = fillForm(address: "192.168.1.23")
        connect(app)
        XCTAssertTrue(app.staticTexts["addCertificate"].waitForExistence(timeout: 10))
        XCTAssertTrue(app.staticTexts["3F9A 1C27 B4E8 5D06 A1F2 C93E 7B5D 4082 1E6C 9AF0 3B7D 52C4 E8A1 096F D2B3 5C71"].exists)
        app.buttons["addTrust"].tap()
        XCTAssertTrue(app.buttons["addStartScan"].waitForExistence(timeout: 10))
    }
}
#endif
