#if os(iOS)
import XCTest

/// Adds a real Jellyfin server and uses it. Simulator only. Skipped unless
/// `VELOX_SERVER_ADDRESS` is set.
///
/// The host passes each value as `TEST_RUNNER_…` to xcodebuild:
///
/// - `VELOX_SERVER_ADDRESS`: a server whose test library has the users `tester`,
///   `empty` (no password) and `disabled`, the libraries `Movies`, `TV Shows`,
///   `Home Videos` and `Music`, a film `Two Tides` in two versions and a film
///   `Long Still` of seven minutes;
/// - `VELOX_SERVER_PASSWORD`, `VELOX_SERVER_OFF_PASSWORD`: the passwords of
///   `tester` and `disabled`;
/// - `VELOX_SHOTS`: a folder for the pictures, `VELOX_DEVICE`: how their names
///   start, `VELOX_LOOK`: `light` or `dark`.
///
/// Before the run the host copies `Car Nine (2017).mkv`, which the server also
/// has, into the app's Documents folder.
///
/// The tests carry on from each other and are meant to run in one go, in order.
final class LiveServerUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }
    private let shared = "Car Nine"

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_SERVER_ADDRESS"] == nil, "VELOX_SERVER_ADDRESS is not set")
        continueAfterFailure = true
        XCUIDevice.shared.orientation = isPad ? .landscapeLeft : .portrait
    }

    // MARK: - Signing in

    @MainActor
    func test01RefusalsSayWhatIsWrong() throws {
        let app = launch()
        openServerForm(app)
        shot("01-form")
        fill(app, user: "tester", password: "not-the-password")
        let error = app.staticTexts["addError"]
        XCTAssertTrue(error.waitForExistence(timeout: 30))
        let wrong = error.label
        print("velox-server wrong password: \(wrong)")
        shot("02-wrong-password")
        app.terminate()

        let again = launch()
        openServerForm(again)
        fill(again, user: "disabled", password: environment["VELOX_SERVER_OFF_PASSWORD"] ?? "")
        let disabled = again.staticTexts["addError"]
        XCTAssertTrue(disabled.waitForExistence(timeout: 30))
        print("velox-server disabled account: \(disabled.label)")
        XCTAssertNotEqual(disabled.label, wrong)
        shot("03-account-disabled")
    }

    @MainActor
    func test02AnEmptyPasswordSignsIn() throws {
        let app = launch()
        openServerForm(app)
        fill(app, user: "empty", password: "")
        XCTAssertTrue(app.buttons["addStartScan"].waitForExistence(timeout: 30))
    }

    // MARK: - Libraries and the media library

    @MainActor
    func test03ChoosesLibrariesAndImports() throws {
        let app = launch()
        openServerForm(app)
        fill(app, user: "tester", password: environment["VELOX_SERVER_PASSWORD"] ?? "")
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        declineSavingThePassword(app, then: start)
        for name in ["Movies", "TV Shows", "Home Videos", "Music"] {
            let row = library(app, name)
            XCTAssertTrue(row.waitForExistence(timeout: 20), name)
            print("velox-server library \(row.label) selected \(row.isSelected) enabled \(row.isEnabled)")
        }
        XCTAssertTrue(library(app, "Movies").isSelected)
        XCTAssertTrue(library(app, "TV Shows").isSelected)
        XCTAssertFalse(library(app, "Home Videos").isSelected)
        XCTAssertFalse(library(app, "Music").isSelected)
        shot("04-libraries")
        start.tap()
        XCTAssertTrue(start.waitForNonExistence(timeout: 30))

        openTab(app, "媒体库")
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 90))
        sleep(20)
        shot("05-library")

        openTitle(app, "Fog Harbor")
        sleep(3)
        shot("06-movie")
        goBack(app)

        openTitle(app, "Two Tides")
        let versions = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'versionRow-'"))
        XCTAssertTrue(scrollTo(app, versions.element(boundBy: 1)), "two versions are listed")
        shot("07-two-versions")
        let quality = app.buttons["qualityButton"]
        if scrollBack(app, quality) {
            quality.tap()
            let options = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'qualityOption-'"))
            XCTAssertTrue(options.firstMatch.waitForExistence(timeout: 5))
            XCTAssertEqual(options.count, 1, "only the original is offered")
            shot("08-quality")
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.08)).tap()
            sleep(1)
        }
        let play = app.buttons["playButton"]
        XCTAssertTrue(scrollBack(app, play))
        play.tap()
        waitForPicture(app)
        shot("09-playing")
        closePlayer(app)
    }

    @MainActor
    func test04PlaybackCarriesOnAfterARelaunch() throws {
        var app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        app.buttons["playButton"].tap()
        waitForPicture(app)
        seek(app, toSeconds: 180)
        sleep(6)
        let left = seconds(app, "playerCurrentTime")
        closePlayer(app)
        sleep(2)
        app.terminate()

        app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        shot("10-carry-on")
        app.buttons["playButton"].tap()
        waitForPicture(app)
        let time = seconds(app, "playerCurrentTime")
        print("velox-server left at \(left), carried on at \(time)")
        XCTAssertTrue((left - 10...left + 40).contains(time), "\(left) \(time)")
        shot("11-resumed")
        closePlayer(app)
    }

    // MARK: - Files and search

    @MainActor
    func test05BrowsesAndSearches() throws {
        let app = launch()
        openTab(app, "文件源")
        let source = serverSource(app)
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        shot("12-sources")
        source.tap()
        XCTAssertTrue(row(app, "Movies").waitForExistence(timeout: 20))
        XCTAssertFalse(row(app, "Music").exists)
        shot("13-server-root")
        row(app, "Movies").tap()
        XCTAssertTrue(app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'sourceRow-Car Nine'")).firstMatch
            .waitForExistence(timeout: 20))
        sleep(3)
        shot("14-server-movies")

        if isPad {
            openTab(app, "搜索")
        } else {
            let tab = app.tabBars.buttons["搜索"].firstMatch
            XCTAssertTrue(tab.waitForExistence(timeout: 20))
            tab.tap()
        }
        let field = isPad ? app.textFields["searchField"] : app.searchFields.firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        field.tap()
        field.typeText(shared)
        sleep(4)
        shot("15-search")
        let files = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'searchRow-' AND label CONTAINS %@", shared + " (2017)"))
        print("velox-server file results: \(files.allElementsBoundByIndex.map(\.label))")
        // The server's copy rather than the one in the app's own folder.
        let found = files.matching(NSPredicate(format: "NOT label CONTAINS 'Velox 文件夹'")).firstMatch
        let target = found.exists ? found : files.firstMatch
        XCTAssertTrue(scrollTo(app, target))
        target.tap()
        waitForPicture(app)
        shot("16-playing-from-search")
        closePlayer(app)
    }

    // MARK: - Settings and removing

    @MainActor
    func test06SettingsThenRemoving() throws {
        let app = launch()
        openTab(app, "媒体库")
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        XCTAssertEqual(count(app, shared), 1, "the file in both sources is listed once")

        let gear = app.buttons["settingsGear"].firstMatch
        let sidebar = app.descendants(matching: .any)["sidebarSettings"].firstMatch
        if isPad && sidebar.exists {
            sidebar.tap()
        } else {
            for _ in 0..<16 where !(gear.exists && gear.isHittable) { app.swipeDown(velocity: .fast) }
            gear.tap()
        }
        let source = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'settingsSource-' AND "
                + "(label CONTAINS '媒体服务器' OR label CONTAINS '127.0.0.1')")
        ).firstMatch
        for identifier in ["settingsSources", "settingsCategory-sources"] {
            let entry = app.buttons[identifier]
            if entry.waitForExistence(timeout: 3) { entry.tap(); break }
        }
        XCTAssertTrue(scrollTo(app, source))
        source.tap()
        XCTAssertTrue(app.staticTexts["Movies"].firstMatch.waitForExistence(timeout: 30), "libraries are named")
        shot("17-source-settings")
        let change = app.buttons["修改在媒体库里的库"].firstMatch
        if change.exists && change.isHittable {
            change.tap()
            XCTAssertTrue(library(app, "Movies").waitForExistence(timeout: 20))
            shot("18-change-libraries")
            app.buttons["addClose"].firstMatch.tap()
        }
        let remove = app.buttons["sourceRemove"]
        XCTAssertTrue(scrollTo(app, remove))
        remove.tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        shot("19-remove")
        alert.buttons.element(boundBy: alert.buttons.count - 1).tap()
        XCTAssertTrue(remove.waitForNonExistence(timeout: 30))
        app.terminate()

        let after = launch()
        openTab(after, "媒体库")
        XCTAssertTrue(after.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        sleep(3)
        XCTAssertEqual(count(after, shared), 1, "the local file stays")
        XCTAssertEqual(count(after, "Two Tides"), 0, "what only the server had is gone")
        shot("20-after-removing")
    }

    // MARK: - Helpers

    @MainActor
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-appearance", environment["VELOX_LOOK"] ?? "light",
            "-muteForTesting", "-veloxKeepControls", "-flatGlass",
        ]
        app.launch()
        return app
    }

    /// A tab on the iPhone, a row of the sidebar on the iPad.
    @MainActor
    private func openTab(_ app: XCUIApplication, _ name: String) {
        let entry = isPad ? app.cells.staticTexts[name].firstMatch : app.buttons[name].firstMatch
        if !entry.waitForExistence(timeout: 5) { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(entry.waitForExistence(timeout: 20), name)
        entry.tap()
    }

    /// The form for a media server, from wherever a fresh launch lands.
    @MainActor
    private func openServerForm(_ app: XCUIApplication) {
        let first = app.buttons["first.server"]
        if first.waitForExistence(timeout: 10) {
            first.tap()
        } else {
            openTab(app, "文件源")
            let add = app.buttons["sourcesAdd"]
            XCTAssertTrue(add.waitForExistence(timeout: 20))
            add.tap()
            XCTAssertTrue(app.buttons["addServer"].waitForExistence(timeout: 8))
            app.buttons["addServer"].tap()
        }
        XCTAssertTrue(app.textFields["addAddress"].waitForExistence(timeout: 10))
    }

    @MainActor
    private func fill(_ app: XCUIApplication, user: String, password: String) {
        let address = app.textFields["addAddress"]
        address.tap()
        address.typeText((environment["VELOX_SERVER_ADDRESS"] ?? "") + "\n")
        let name = app.textFields["addUsername"]
        name.tap()
        name.typeText(user + "\n")
        if !password.isEmpty {
            let field = app.secureTextFields["addPassword"]
            field.tap()
            field.typeText(password)
        }
        let connect = app.buttons["addConnect"]
        if connect.exists && connect.isHittable { connect.tap() }
    }

    /// The system may offer to keep the password, in a panel over the next page.
    @MainActor
    private func declineSavingThePassword(_ app: XCUIApplication, then next: XCUIElement) {
        let inApp = app.buttons["Not Now"]
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Not Now"]
        guard wait(6, { inApp.exists || system.exists }) else { return }
        sleep(1)
        XCTAssertTrue(wait(30) {
            if next.isHittable { return true }
            for button in [inApp, system] where button.exists && button.isHittable {
                button.tap()
                sleep(1)
                break
            }
            return false
        })
    }

    @MainActor
    private func library(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'addFolder-' AND label CONTAINS %@", name)
        ).firstMatch
    }

    @MainActor
    private func serverSource(_ app: XCUIApplication) -> XCUIElement {
        // A server source goes by the server's own name: it is the row that is
        // not this device.
        app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'source-' AND label CONTAINS '媒体服务器'")
        ).firstMatch
    }

    @MainActor
    private func row(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.descendants(matching: .any)["sourceRow-\(name)"].firstMatch
    }

    @MainActor
    private func poster(_ app: XCUIApplication, _ title: String) -> XCUIElement {
        app.buttons.matching(
            NSPredicate(format: "identifier == 'wallPoster' AND label CONTAINS %@", title)
        ).firstMatch
    }

    /// How many posters of the wall carry the title, looked at where it sorts.
    @MainActor
    private func count(_ app: XCUIApplication, _ title: String) -> Int {
        for _ in 0..<12 { app.swipeDown(velocity: .fast) }
        _ = scrollTo(app, poster(app, title), tries: 16)
        return app.buttons.matching(
            NSPredicate(format: "identifier == 'wallPoster' AND label CONTAINS %@", title)
        ).count
    }

    @MainActor
    private func openTitle(_ app: XCUIApplication, _ title: String) {
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        let target = poster(app, title)
        if !(target.exists && target.isHittable) {
            for _ in 0..<12 { app.swipeDown(velocity: .fast) }
        }
        XCTAssertTrue(scrollTo(app, target, tries: 30), "\(title) is on the wall")
        target.tap()
        XCTAssertTrue(app.buttons["playButton"].waitForExistence(timeout: 20), title)
    }

    @MainActor
    private func goBack(_ app: XCUIApplication) {
        let back = app.buttons["backButton"].firstMatch
        if back.exists && back.isHittable { back.tap() }
        sleep(1)
    }

    @discardableResult
    @MainActor
    private func scrollTo(_ app: XCUIApplication, _ element: XCUIElement, tries: Int = 12) -> Bool {
        for _ in 0..<tries {
            if element.waitForExistence(timeout: 1), element.isHittable { return true }
            app.swipeUp()
        }
        return element.exists && element.isHittable
    }

    @MainActor
    private func scrollBack(_ app: XCUIApplication, _ element: XCUIElement) -> Bool {
        for _ in 0..<8 {
            if element.exists, element.isHittable { return true }
            app.swipeDown()
        }
        return element.exists && element.isHittable
    }

    @MainActor
    private func waitForPicture(_ app: XCUIApplication) {
        XCTAssertTrue(app.buttons["playerClose"].waitForExistence(timeout: 20))
        let loading = app.descendants(matching: .any)["playerLoading"].firstMatch
        XCTAssertTrue(wait(60) { !loading.exists && self.seconds(app, "playerCurrentTime") >= 0 })
        let start = seconds(app, "playerCurrentTime")
        XCTAssertTrue(wait(30) { self.seconds(app, "playerCurrentTime") >= start + 2 }, "the picture moves")
    }

    @MainActor
    private func seek(_ app: XCUIApplication, toSeconds target: Int) {
        let bar = app.descendants(matching: .any)["playerProgress"].firstMatch
        XCTAssertTrue(bar.waitForExistence(timeout: 8))
        XCTAssertTrue(wait(20) { self.seconds(app, "playerDuration") > 0 })
        let total = seconds(app, "playerDuration")
        guard total > 0 else { return }
        bar.coordinate(withNormalizedOffset: CGVector(dx: CGFloat(target) / CGFloat(total), dy: 0.5)).tap()
        XCTAssertTrue(wait(30) { abs(self.seconds(app, "playerCurrentTime") - target) <= 40 })
    }

    @MainActor
    private func closePlayer(_ app: XCUIApplication) {
        let onError = app.buttons["playerErrorClose"]
        (onError.exists ? onError : app.buttons["playerClose"]).tap()
        XCTAssertTrue(wait(10) { !app.buttons["playerClose"].exists })
    }

    /// The time a label like `1:05` shows, or -1 when it is not on screen.
    @MainActor
    private func seconds(_ app: XCUIApplication, _ identifier: String) -> Int {
        let label = app.staticTexts[identifier].firstMatch
        guard label.exists else { return -1 }
        return label.label.split(separator: ":").reduce(0) { $0 * 60 + (Int($1.filter(\.isNumber)) ?? 0) }
    }

    private func wait(_ timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        repeat {
            if condition() { return true }
            usleep(300_000)
        } while Date() < deadline
        return false
    }

    @MainActor
    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let device = environment["VELOX_DEVICE"] ?? "ios"
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(device)-\(name).png")
        XCTAssertNoThrow(try image.pngRepresentation.write(to: url))
    }
}
#endif
