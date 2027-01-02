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
/// The tests carry on from each other, in the order of their numbers, against a
/// server restored to "nothing watched" before the run. The simulator is held
/// for a limited time, so run them in three goes: 01–05; 03 and 10–12; 03,
/// 13–15 and 20. Restore the server after test 14, which changes a password.
///
/// What the server knows is read and changed through its API, as `tester` and
/// `admin`. It needs `VELOX_SERVER_ADMIN_PASSWORD`, the password of `admin`, and
/// `VELOX_SERVER_LOGS`, the folder of the server's logs. `VELOX_ORIENTATION` is
/// `portrait` to turn an iPad upright.
///
/// With `VELOX_SERVER_KIND` set to `emby` the API is spoken as Emby has it, and
/// tests 03, 10 and 20 run unchanged against an Emby server with the same
/// library.
final class LiveServerUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }
    private let shared = "Car Nine"

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_SERVER_ADDRESS"] == nil, "VELOX_SERVER_ADDRESS is not set")
        continueAfterFailure = true
        XCUIDevice.shared.orientation = orientation
    }

    private var orientation: UIDeviceOrientation {
        isPad && environment["VELOX_ORIENTATION"] != "portrait" ? .landscapeLeft : .portrait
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

    // MARK: - Progress, both ways

    @MainActor
    func test10PlayingIsSeenOnTheServer() throws {
        let server = try TestServerAPI(environment)
        let app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        app.buttons["playButton"].tap()
        waitForPicture(app)
        seek(app, toSeconds: 180)
        sleep(15)
        let playing = try server.playing()
        print("velox-server sessions while playing: \(playing)")
        let session = playing.first { $0.title == "Long Still" }
        XCTAssertNotNil(session, "the server shows this device playing")
        XCTAssertTrue((170...240).contains(session?.seconds ?? -1))
        shot("21-playing-reported")
        let left = seconds(app, "playerCurrentTime")
        closePlayer(app)
        let closed = Date()
        var stored = 0
        XCTAssertTrue(wait(15) {
            stored = (try? server.state("Long Still").seconds) ?? -1
            return abs(stored - left) <= 8
        }, "\(left) \(stored)")
        print("velox-server closed at \(left), server has \(stored) after \(Int(Date().timeIntervalSince(closed)))s")
    }

    @MainActor
    func test11MarkingReachesTheServer() throws {
        let server = try TestServerAPI(environment)
        var app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Fog Harbor")
        let mark = app.buttons["markWatchedButton"]
        XCTAssertTrue(scrollTo(app, mark))
        for watched in [true, false] {
            mark.tap()
            let tapped = Date()
            XCTAssertTrue(wait(15) { (try? server.state("Fog Harbor").played) == watched }, "\(watched)")
            print("velox-server movie watched=\(watched) on the server after \(Date().timeIntervalSince(tapped))s")
            shot(watched ? "22-marked" : "23-unmarked")
        }

        // The film page has no tab bar.
        app.terminate()
        app = launch()
        openTab(app, "文件源")
        let source = serverSource(app)
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        source.tap()
        for name in ["TV Shows", "Harbor Clock", "Season 1"] {
            XCTAssertTrue(scrollTo(app, row(app, name)), name)
            row(app, name).tap()
        }
        let episode = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'sourceRow-S01E'")).firstMatch
        XCTAssertTrue(episode.waitForExistence(timeout: 20))
        let file = String(episode.identifier.dropFirst("sourceRow-".count))
        let number = try XCTUnwrap(Int(file.dropFirst(4).prefix(2)), file)
        for (watched, item) in [(true, "标为看过"), (false, "标为没看过")] {
            episode.press(forDuration: 1.2)
            let button = app.buttons[item].firstMatch
            XCTAssertTrue(button.waitForExistence(timeout: 8), item)
            button.tap()
            let tapped = Date()
            XCTAssertTrue(
                wait(15) { (try? server.episode("Harbor Clock", season: 1, number: number).played) == watched },
                "\(file) \(watched)")
            print("velox-server \(file) watched=\(watched) after \(Date().timeIntervalSince(tapped))s")
            shot(watched ? "24-episode-marked" : "25-episode-unmarked")
        }
    }

    @MainActor
    func test12ChangesOnTheServerComeBack() throws {
        let server = try TestServerAPI(environment)
        let app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        let play = app.buttons["playButton"]
        print("velox-server before: \(text(of: play))")

        XCUIDevice.shared.press(.home)
        try server.setPlayed("Fog Harbor", true)
        try server.setPosition("Long Still", seconds: 300)
        sleep(66)
        app.activate()

        XCTAssertTrue(wait(30) { self.text(of: play).contains("5:0") }, text(of: play))
        print("velox-server after return: \(text(of: play))")
        shot("26-carry-on-from-server")
        play.tap()
        waitForPicture(app)
        let time = seconds(app, "playerCurrentTime")
        print("velox-server carried on at \(time)")
        XCTAssertTrue((295...330).contains(time), "\(time)")
        shot("27-playing-from-server-position")
        closePlayer(app)
        goBack(app)
        openTitle(app, "Fog Harbor")
        let mark = app.buttons["markWatchedButton"]
        XCTAssertTrue(scrollTo(app, mark))
        XCTAssertTrue(wait(15) { mark.label == "标为没看过" }, mark.label)
        shot("28-watched-from-server")
    }

    @MainActor
    func test13FinishingCountsAsWatched() throws {
        let server = try TestServerAPI(environment)
        let app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        app.buttons["playButton"].tap()
        waitForPicture(app)
        seek(app, toSeconds: 402)
        sleep(3)
        closePlayer(app)
        XCTAssertTrue(wait(15) {
            guard let state = try? server.state("Long Still") else { return false }
            return state.played && state.seconds == 0
        })
        print("velox-server finished: \(try server.state("Long Still"))")
        let mark = app.buttons["markWatchedButton"]
        XCTAssertTrue(scrollTo(app, mark))
        XCTAssertEqual(mark.label, "标为没看过")
        let play = app.buttons["playButton"]
        XCTAssertTrue(scrollBack(app, play))
        print("velox-server button of a watched film: \(text(of: play))")
        shot("29-finished")

        play.tap()
        waitForPicture(app)
        sleep(70)
        let again = seconds(app, "playerCurrentTime")
        closePlayer(app)
        sleep(8)
        let state = try server.state("Long Still")
        print("velox-server watched again to \(again): \(state)")
        XCTAssertTrue(state.played, "still watched")
        shot("30-watched-again")
    }

    @MainActor
    func test14AChangedPasswordAsksOnce() throws {
        let server = try TestServerAPI(environment)
        let before = try server.refusedLogins()
        try server.changePassword(to: "velox-test-changed")
        // The server has ended every earlier sign-in of this user, this one's too.
        let signedIn = try TestServerAPI(environment)
        var app = launch()
        XCTAssertTrue(wait(30) { (try? server.refusedLogins()) == before + 1 }, "one sign-in was refused")
        openSourceSettings(app)
        let fix = app.buttons["sourceFix"]
        XCTAssertTrue(fix.waitForExistence(timeout: 30))
        XCTAssertTrue(app.staticTexts["Movies"].firstMatch.waitForExistence(timeout: 10), "libraries keep their names")
        shot("31-sign-in-again")
        XCTAssertEqual(try server.refusedLogins(), before + 1)

        app.terminate()
        app = launch()
        openTab(app, "文件源")
        XCTAssertTrue(serverSource(app).waitForExistence(timeout: 30))
        serverSource(app).tap()
        sleep(3)
        shot("32-source-after-relaunch")
        XCUIDevice.shared.press(.home)
        sleep(66)
        app.activate()
        sleep(8)
        print("velox-server refused sign-ins: \(try server.refusedLogins() - before)")
        XCTAssertEqual(try server.refusedLogins(), before + 1, "never tried again by itself")

        app.terminate()
        app = launch()
        openSourceSettings(app)
        app.buttons["sourceFix"].tap()
        let field = app.secureTextFields["addPassword"]
        XCTAssertTrue(field.waitForExistence(timeout: 10))
        // The form moves to the user name once it has opened.
        sleep(2)
        field.tap()
        field.typeText("velox-test-changed")
        let connect = app.buttons["addConnect"]
        if connect.exists && connect.isHittable { connect.tap() } else { field.typeText("\n") }
        XCTAssertTrue(connect.waitForNonExistence(timeout: 30))
        declineSavingThePassword(app, then: app.buttons["sourceName"])
        XCTAssertTrue(app.buttons["sourceFix"].waitForNonExistence(timeout: 30))
        shot("33-signed-in-again")

        app.terminate()
        app = launch()
        openTab(app, "媒体库")
        openTitle(app, "Long Still")
        app.buttons["playButton"].tap()
        waitForPicture(app)
        shot("34-playing-again")
        closePlayer(app)
        let mark = app.buttons["markWatchedButton"]
        XCTAssertTrue(scrollTo(app, mark))
        let watched = mark.label == "标为看过"
        mark.tap()
        XCTAssertTrue(wait(15) {
            do { return try signedIn.state("Long Still").played == watched }
            catch {
                print("velox-server state not read: \(error)")
                return false
            }
        }, "syncs again")
        print("velox-server synced after signing in again: watched=\(watched)")
    }

    @MainActor
    func test15ChangesTheChosenLibraries() throws {
        let app = launch()
        openSourceSettings(app)
        for (step, expected) in [("35-libraries-changed", false), ("36-libraries-restored", true)] {
            let change = app.buttons["sourceFolders"]
            XCTAssertTrue(scrollTo(app, change))
            change.tap()
            let shows = library(app, "TV Shows")
            XCTAssertTrue(shows.waitForExistence(timeout: 20))
            shows.tap()
            XCTAssertEqual(shows.isSelected, expected)
            shot(expected ? "36-pick-libraries" : "35-pick-libraries")
            app.buttons["addStartScan"].tap()
            let confirm = app.alerts.firstMatch
            if confirm.waitForExistence(timeout: 3) {
                confirm.buttons.element(boundBy: confirm.buttons.count - 1).tap()
            }
            XCTAssertTrue(app.buttons["addStartScan"].waitForNonExistence(timeout: 30))
            XCTAssertTrue(app.staticTexts["Movies"].firstMatch.waitForExistence(timeout: 20))
            XCTAssertTrue(wait(20) { app.staticTexts["TV Shows"].exists == expected })
            shot(step)
        }
    }

    // MARK: - Settings and removing

    @MainActor
    func test20SettingsThenRemoving() throws {
        let server = try TestServerAPI(environment)
        let app = launch()
        openTab(app, "媒体库")
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        XCTAssertEqual(count(app, shared), 1, "the file in both sources is listed once")
        openSourceSettings(app)
        XCTAssertTrue(app.staticTexts["Movies"].firstMatch.waitForExistence(timeout: 30), "libraries are named")
        shot("17-source-settings")
        let states = { try ["Long Still", "Fog Harbor", "Two Tides"].map { try server.state($0).description } }
        try server.setPlayed("Two Tides", true)
        let kept = try states()
        let devices = try server.appDevices()
        XCTAssertFalse(devices.isEmpty, "this device is signed in")
        let remove = app.buttons["sourceRemove"]
        XCTAssertTrue(scrollTo(app, remove))
        remove.tap()
        let alert = app.alerts.firstMatch
        XCTAssertTrue(alert.waitForExistence(timeout: 5))
        shot("19-remove")
        alert.buttons.element(boundBy: alert.buttons.count - 1).tap()
        XCTAssertTrue(remove.waitForNonExistence(timeout: 30))
        XCTAssertTrue(wait(15) { (try? server.appDevices().count) == 0 }, "the sign-in is ended")
        XCTAssertEqual(try states(), kept, "removing changes nothing that was watched")
        print("velox-server devices \(devices) then none; states kept \(kept)")
        app.terminate()

        let after = launch()
        openTab(after, "媒体库")
        XCTAssertTrue(after.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        sleep(3)
        XCTAssertEqual(count(after, shared), 1, "the local file stays")
        XCTAssertEqual(count(after, "Two Tides"), 0, "what only the server had is gone")
        shot("20-after-removing")
    }

    // MARK: - A tour, for the pictures of each size and appearance

    @MainActor
    func test30TourOfAddingAndBrowsing() throws {
        let app = launch()
        XCUIDevice.shared.orientation = orientation
        sleep(2)
        let window = app.windows.firstMatch.frame
        XCTAssertEqual(window.width > window.height, orientation.isLandscape, "\(window)")
        openServerForm(app)
        shot("t1-form")
        fill(app, user: "tester", password: environment["VELOX_SERVER_PASSWORD"] ?? "")
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        declineSavingThePassword(app, then: start)
        XCTAssertTrue(library(app, "Movies").waitForExistence(timeout: 20))
        sleep(2)
        shot("t2-libraries")
        start.tap()
        XCTAssertTrue(start.waitForNonExistence(timeout: 30))
        openTab(app, "文件源")
        let source = serverSource(app)
        XCTAssertTrue(source.waitForExistence(timeout: 30))
        source.tap()
        XCTAssertTrue(row(app, "Movies").waitForExistence(timeout: 20))
        row(app, "Movies").tap()
        sleep(4)
        shot("t3-browse")
        openSourceSettings(app)
        XCTAssertTrue(app.staticTexts["Movies"].firstMatch.waitForExistence(timeout: 30))
        sleep(1)
        shot("t4-source-settings")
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

    /// A tab on the iPhone and an upright iPad, a row of the sidebar on a lying one.
    @MainActor
    private func openTab(_ app: XCUIApplication, _ name: String) {
        let sidebar = isPad && orientation.isLandscape
        let entry = sidebar ? app.cells.staticTexts[name].firstMatch : app.buttons[name].firstMatch
        if !entry.waitForExistence(timeout: 5) { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(entry.waitForExistence(timeout: 20), name)
        entry.tap()
    }

    /// The settings page of the server source.
    @MainActor
    private func openSourceSettings(_ app: XCUIApplication) {
        openTab(app, "媒体库")
        let gear = app.buttons["settingsGear"].firstMatch
        let sidebar = app.descendants(matching: .any)["sidebarSettings"].firstMatch
        if isPad && orientation.isPortrait {
            openTab(app, "设置")
        } else if isPad && sidebar.waitForExistence(timeout: 5) {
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

    /// What a button with a fixed label says on screen.
    @MainActor
    private func text(of element: XCUIElement) -> String { element.value as? String ?? "" }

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

/// The server's own API, for the test to look at and change what it knows.
private final class TestServerAPI {
    struct State: CustomStringConvertible {
        let id: String
        let played: Bool
        let seconds: Int
        var description: String { "played=\(played) position=\(seconds)s" }
    }

    /// Changed by the password test, for those after it.
    nonisolated(unsafe) private static var password: String?
    private let base: String
    private let logs: String
    private let user: (id: String, token: String)
    private let adminToken: String
    private let emby: Bool

    init(_ environment: [String: String]) throws {
        base = try XCTUnwrap(environment["VELOX_SERVER_ADDRESS"])
        logs = try XCTUnwrap(environment["VELOX_SERVER_LOGS"])
        emby = environment["VELOX_SERVER_KIND"] == "emby"
        let own = try Self.password ?? XCTUnwrap(environment["VELOX_SERVER_PASSWORD"])
        let admin = try XCTUnwrap(environment["VELOX_SERVER_ADMIN_PASSWORD"])
        user = try Self.signIn(base, "tester", own)
        adminToken = try Self.signIn(base, "admin", admin).token
    }

    private static func signIn(_ base: String, _ name: String, _ password: String) throws -> (id: String, token: String) {
        let answer = try send(base, "POST", "/Users/AuthenticateByName", token: nil, device: name,
                              body: ["Username": name, "Pw": password])
        let object = try XCTUnwrap(answer as? [String: Any])
        return (try XCTUnwrap((object["User"] as? [String: Any])?["Id"] as? String),
                try XCTUnwrap(object["AccessToken"] as? String))
    }

    @discardableResult
    private static func send(
        _ base: String, _ method: String, _ path: String, token: String?, device: String, body: Any? = nil
    ) throws -> Any? {
        var request = URLRequest(url: try XCTUnwrap(URL(string: base + path)), timeoutInterval: 20)
        request.httpMethod = method
        var identity = "MediaBrowser Client=\"VeloxTest\", Device=\"test\", DeviceId=\"test-\(device)\", Version=\"1\""
        if let token { identity += ", Token=\"\(token)\"" }
        request.setValue(identity, forHTTPHeaderField: "Authorization")
        // Emby takes the token from here.
        if let token { request.setValue(token, forHTTPHeaderField: "X-Emby-Token") }
        if let body {
            request.httpBody = try JSONSerialization.data(withJSONObject: body)
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        let done = DispatchSemaphore(value: 0)
        nonisolated(unsafe) var result: Result<(Data, Int), any Error> = .failure(URLError(.timedOut))
        URLSession.shared.dataTask(with: request) { data, response, error in
            if let error { result = .failure(error) }
            else { result = .success((data ?? Data(), (response as? HTTPURLResponse)?.statusCode ?? 0)) }
            done.signal()
        }.resume()
        _ = done.wait(timeout: .now() + 25)
        let (data, status) = try result.get()
        guard (200..<300).contains(status) else {
            throw NSError(domain: "server", code: status, userInfo: [NSLocalizedDescriptionKey: "\(path): \(status)"])
        }
        return data.isEmpty ? nil : try JSONSerialization.jsonObject(with: data)
    }

    private func call(_ method: String, _ path: String, admin: Bool = false, body: Any? = nil) throws -> Any? {
        try Self.send(base, method, path, token: admin ? adminToken : user.token,
                      device: admin ? "admin" : "tester", body: body)
    }

    private func items(_ query: String) throws -> [[String: Any]] {
        let list = emby ? "/Users/\(user.id)/Items?Recursive=true&" : "/Items?userId=\(user.id)&recursive=true&"
        let answer = try call("GET", list + query) as? [String: Any]
        return try XCTUnwrap(answer?["Items"] as? [[String: Any]])
    }

    private func state(of item: [String: Any]) throws -> State {
        let data = try XCTUnwrap(item["UserData"] as? [String: Any])
        return State(
            id: try XCTUnwrap(item["Id"] as? String), played: data["Played"] as? Bool ?? false,
            seconds: Int((data["PlaybackPositionTicks"] as? Int64 ?? 0) / 10_000_000))
    }

    func state(_ film: String) throws -> State {
        let term = film.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? film
        let found = try items("includeItemTypes=Movie&searchTerm=" + term)
        return try state(of: XCTUnwrap(found.first { $0["Name"] as? String == film }, film))
    }

    func episode(_ series: String, season: Int, number: Int) throws -> State {
        let found = try items("includeItemTypes=Episode")
        return try state(of: XCTUnwrap(found.first {
            $0["SeriesName"] as? String == series && $0["ParentIndexNumber"] as? Int == season
                && $0["IndexNumber"] as? Int == number
        }))
    }

    func setPlayed(_ film: String, _ played: Bool) throws {
        let id = try state(film).id
        let path = emby ? "/Users/\(user.id)/PlayedItems/\(id)" : "/UserPlayedItems/\(id)?userId=\(user.id)"
        try call(played ? "POST" : "DELETE", path)
    }

    func setPosition(_ film: String, seconds: Int) throws {
        let id = try state(film).id
        try call("POST", "/UserItems/\(id)/UserData?userId=\(user.id)",
                 body: ["PlaybackPositionTicks": seconds * 10_000_000, "Played": false])
    }

    /// What is being played, as the server's dashboard would list it.
    func playing() throws -> [(title: String, device: String, seconds: Int)] {
        let sessions = try XCTUnwrap(call("GET", "/Sessions", admin: true) as? [[String: Any]])
        return sessions.compactMap { session in
            guard let item = session["NowPlayingItem"] as? [String: Any] else { return nil }
            let ticks = (session["PlayState"] as? [String: Any])?["PositionTicks"] as? Int64 ?? 0
            return (item["Name"] as? String ?? "", session["DeviceName"] as? String ?? "", Int(ticks / 10_000_000))
        }
    }

    /// The devices this app is signed in on as `tester`.
    func appDevices() throws -> [String] {
        let answer = try call("GET", "/Devices", admin: true) as? [String: Any]
        return try XCTUnwrap(answer?["Items"] as? [[String: Any]])
            .filter { ($0["AppName"] as? String)?.hasPrefix("Velox") == true
                && $0["AppName"] as? String != "VeloxTest" && $0["LastUserName"] as? String == "tester" }
            .map { "\($0["AppName"] as? String ?? "") on \($0["Name"] as? String ?? "")" }
    }

    func changePassword(to new: String) throws {
        try call("POST", "/Users/Password?userId=\(user.id)", admin: true, body: ["NewPw": new])
        Self.password = new
    }

    /// Wrong passwords the server has turned away for `tester`, from its log.
    func refusedLogins() throws -> Int {
        try FileManager.default.contentsOfDirectory(atPath: logs).filter { $0.hasSuffix(".log") }
            .reduce(0) { count, name in
                let text = try String(contentsOfFile: logs + "/" + name, encoding: .utf8)
                return count + text.components(separatedBy: "Authentication request for \"tester\" has been denied").count - 1
            }
    }
}
#endif
