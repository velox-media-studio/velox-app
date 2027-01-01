#if os(iOS)
import XCTest

/// The whole way through the app on a fresh install, against real shares, with a
/// screenshot of each step. Simulator only. Skipped unless `VELOX_WALK` is set.
///
/// The host prepares, and passes each value as `TEST_RUNNER_…` to xcodebuild:
///
/// - two servers registered with `dns-sd -P` (without `-lo`): "客厅 NAS"
///   `_smb._tcp` living-room-nas.local:14455, an SMB server whose share `demo`
///   has a `Movies` folder with videos of at least two minutes, and
///   "老家 WebDAV" `_webdav._tcp` old-home.local:18492 `path=/`, a library of
///   films and shows with artwork and NFO files;
/// - `VELOX_DEMO_USER`, `VELOX_DEMO_PASSWORD`: the account of both;
/// - `VELOX_DEMO_CONTROL`: a file through which the test asks for the WebDAV
///   server to be stopped (`stop`) or started (`start`). Whoever runs the test
///   carries that out and deletes the file;
/// - `VELOX_SHOTS`: a folder for the pictures, `VELOX_DEVICE`: how their names
///   start, such as `iphone` or `ipad`.
///
/// The tests carry on from each other and are meant to run in one go, in order.
/// On an iPad leave out `test02`, `test06`, `test07` and `test08`.
final class LiveLibraryUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }
    private var appearance = "dark"

    private let nasName = "客厅 NAS"
    private let davName = "老家 WebDAV"
    private let film = "雾港"
    private let show = "第七个信号"

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_WALK"] == nil, "VELOX_WALK is not set")
        // A step that fails is reported, and the walk goes on to the rest.
        continueAfterFailure = true
        XCUIDevice.shared.orientation = isPad ? .landscapeLeft : .portrait
    }

    // MARK: - 1. First run and the servers nearby

    @MainActor
    func test01FirstRunFindsAndAddsTheNAS() throws {
        let app = launch()
        XCTAssertTrue(app.staticTexts["firstRunTitle"].waitForExistence(timeout: 30))
        shot("01-first-run")
        openChoosePage(app)
        let nas = nearby(app, nasName)
        let dav = nearby(app, davName)
        XCTAssertTrue(nas.waitForExistence(timeout: 30), "the NAS is listed")
        XCTAssertTrue(dav.waitForExistence(timeout: 30), "the WebDAV server is listed")
        print("velox-walk nearby: \(nas.label) / \(dav.label)")
        XCTAssertTrue(wait(60) { dav.label.contains("old-home.local") }, "WebDAV has an address: \(dav.label)")
        sleep(1)
        shot("02-nearby")
        if isPad {
            dav.tap()
            XCTAssertTrue(app.textFields["addAddress"].waitForExistence(timeout: 8))
            sleep(1)
            shot("03-login")
            return
        }
        nas.tap()
        let address = app.textFields["addAddress"]
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        XCTAssertEqual(address.value as? String, "living-room-nas.local:14455")
        signIn(app)
        shot("03-smb-folders")
        finishAdding(app)
        sleep(3)
        shot("04-smb-added")

        openFiles(app)
        openChoosePage(app)
        XCTAssertTrue(nas.waitForExistence(timeout: 30))
        XCTAssertTrue(wait(20) { nas.label.contains("已经加过了") }, nas.label)
        sleep(1)
        shot("05-nearby-added")
        app.buttons["addClose"].tap()
    }

    // MARK: - 2. SMB: browse, play, carry on

    @MainActor
    func test02SMBPlaysAndCarriesOn() throws {
        let video = "Harbor Morning 1080p.mp4"
        var app = launch()
        openMovies(app)
        XCTAssertTrue(row(app, video).waitForExistence(timeout: 30))
        shot("06-smb-folder")
        row(app, video).tap()
        waitForPicture(app)
        seek(app, toSeconds: 90)
        waitForPicture(app)
        shot("07-smb-playing")
        closePlayer(app)
        sleep(3)
        shot("08-smb-progress")

        app.terminate()
        app = launch()
        openMovies(app)
        XCTAssertTrue(row(app, video).waitForExistence(timeout: 30))
        row(app, video).tap()
        waitForPicture(app)
        XCTAssertGreaterThanOrEqual(seconds(app, "playerCurrentTime"), 75, "carries on after a relaunch")
        shot("09-smb-resumed")
        closePlayer(app)

        // Only videos without a match are in the library now.
        openLibrary(app)
        XCTAssertTrue(app.staticTexts["libraryUnrecognized"].waitForExistence(timeout: 60))
        sleep(2)
        shot("10-state-nothing-recognized")
    }

    // MARK: - 3. Scanning the demo library

    @MainActor
    func test03ScansTheDemoLibrary() throws {
        let app = launch()
        if !isPad {
            removeSources(app)
            sleep(2)
            shot("11-state-sources-removed")
        }
        openFiles(app, allowFirstRun: true)
        openChoosePage(app)
        let dav = nearby(app, davName)
        XCTAssertTrue(dav.waitForExistence(timeout: 30))
        XCTAssertTrue(wait(60) { dav.label.contains("old-home.local") }, dav.label)
        dav.tap()
        let address = app.textFields["addAddress"]
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        XCTAssertEqual(address.value as? String, "http://old-home.local:18492")
        signIn(app)
        // Every folder, so that the loose files are in too.
        let folders = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
        XCTAssertTrue(wait(30) { folders.count >= 3 })
        sleep(1)
        for index in 0..<folders.count where !folders.element(boundBy: index).isSelected {
            folders.element(boundBy: index).tap()
        }
        shot("12-dav-folders")
        finishAdding(app)
        openLibrary(app)
        let scanning = app.descendants(matching: .any)["libraryScan"].firstMatch
        let seen = scanning.waitForExistence(timeout: 20)
        _ = app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30)
        sleep(1)
        shot("13-scanning")
        if seen {
            sleep(6)
            shot("13b-scanning-later")
        } else {
            XCTFail("the scan was over before it could be seen")
        }
        XCTAssertTrue(wait(600) { !scanning.exists }, "the scan ends")
        sleep(8)
        shot("14-wall")
        // Pages opened next time are ordered anew.
        app.terminate()
        app.launch()
        openLibrary(app)
        let all = app.buttons["libraryCategory-all"]
        XCTAssertTrue(all.waitForExistence(timeout: 60) || scrollTo(app, all))
        print("velox-walk all: \(all.label)")
        XCTAssertTrue(all.label.contains("60"), "sixty titles: \(all.label)")
        sleep(8)
        shot("15-wall-top")

        for _ in 0..<14 { app.swipeUp(velocity: .fast) }
        sleep(4)
        shot("16-wall-bottom")
        for _ in 0..<16 { app.swipeDown(velocity: .fast) }
        sleep(2)
        shot("17-wall-back-at-top")
    }

    // MARK: - 3b. Sorting and filtering

    @MainActor
    func test03zSortsAndFilters() throws {
        let app = launch()
        openLibrary(app)
        let sort = app.buttons["librarySort"].firstMatch
        XCTAssertTrue(sort.waitForExistence(timeout: 30) || scrollTo(app, sort))
        sort.tap()
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'libraryMenu-'"))
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 8))
        sleep(1)
        shot("18-sort-menu")
        rows.element(boundBy: 1).tap()
        sleep(3)
        shot("19-sorted")

        let shows = app.buttons["libraryCategory-show"]
        XCTAssertTrue(scrollTo(app, shows))
        shows.tap()
        sleep(2)
        shot("20-only-shows")
        let uhd = app.buttons["libraryFilter-4k"]
        XCTAssertTrue(uhd.waitForExistence(timeout: 8))
        uhd.tap()
        XCTAssertTrue(app.staticTexts["libraryNoResults"].waitForExistence(timeout: 15))
        sleep(1)
        shot("21-state-no-results")
        app.buttons["libraryNoResults-action"].tap()
        XCTAssertTrue(app.staticTexts["libraryNoResults"].waitForNonExistence(timeout: 15))
    }

    // MARK: - 4. A film

    @MainActor
    func test04FilmResumesFromBothPlaces() throws {
        let app = launch()
        openTitle(app, film)
        let play = app.buttons["playButton"]
        sleep(4)
        shot("22-movie")

        let versions = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'versionRow-'"))
        XCTAssertTrue(scrollTo(app, versions.element(boundBy: 1)), "two versions are listed")
        let other = versions.element(boundBy: versions.element(boundBy: 0).isSelected ? 1 : 0)
        other.tap()
        sleep(3)
        XCTAssertFalse(app.buttons["playerClose"].exists, "choosing a version does not play")
        XCTAssertTrue(other.isSelected, "the version is chosen")
        shot("23-movie-version-chosen")

        XCTAssertTrue(scrollBack(app, play))
        play.tap()
        waitForPicture(app)
        shot("24-playing")
        seek(app, toSeconds: 25 * 60)
        waitForPicture(app)
        shot("25-playing-at-25-minutes")
        closePlayer(app)
        XCTAssertTrue(play.waitForExistence(timeout: 10))
        XCTAssertTrue(wait(15) { (play.value as? String)?.contains("接着") == true }, "\(play.value ?? "")")
        sleep(1)
        shot("26-movie-carry-on")

        play.tap()
        expectAbout25Minutes(app, "from the film's page")
        closePlayer(app)

        goBack(app)
        openLibrary(app)
        for _ in 0..<16 { app.swipeDown(velocity: .fast) }
        let resume = app.buttons["libraryResume"]
        XCTAssertTrue(resume.waitForExistence(timeout: 20))
        sleep(3)
        shot("27-wall-with-resume")
        let bar = app.descendants(matching: .any)["continueAccessory"].firstMatch
        for _ in 0..<4 where !(bar.exists && bar.isHittable) { app.swipeUp() }
        XCTAssertTrue(bar.waitForExistence(timeout: 10), "the carry-on bar shows at the bottom of the list")
        sleep(1)
        shot("28-carry-on-bar")
        if bar.exists {
            bar.tap()
            expectAbout25Minutes(app, "from the bar")
            closePlayer(app)
        }
    }

    // MARK: - 5. A show

    @MainActor
    func test05ShowPlaysAndMarks() throws {
        let app = launch()
        openTitle(app, show)
        let main = app.buttons["seriesPlayButton"]
        XCTAssertTrue(main.waitForExistence(timeout: 20))
        sleep(4)
        shot("29-series")
        let episodes = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'episodeRow-'"))
        XCTAssertTrue(scrollTo(app, episodes.firstMatch))
        let before = main.label + " " + "\(main.value ?? "")"
        episodes.firstMatch.tap()
        waitForPicture(app)
        // Under a minute is not kept as started.
        seek(app, toSeconds: 75)
        waitForPicture(app)
        shot("30-episode-playing")
        closePlayer(app)
        XCTAssertTrue(scrollBack(app, main))
        sleep(2)
        let carrying = main.label + " " + "\(main.value ?? "")"
        print("velox-walk series button: \(before) -> \(carrying)")
        XCTAssertNotEqual(before, carrying, "the main button follows the playing")
        shot("31-series-carry-on")

        let mark = app.buttons["seriesMarkWatchedButton"]
        XCTAssertTrue(scrollTo(app, mark))
        let unmarked = mark.label
        mark.tap()
        XCTAssertTrue(wait(10) { mark.label != unmarked }, "marked as watched")
        sleep(2)
        let watched = main.label + " " + "\(main.value ?? "")"
        XCTAssertNotEqual(watched, carrying, "the main button follows the mark")
        shot("32-series-watched")
        mark.tap()
        XCTAssertTrue(wait(10) { mark.label == unmarked }, "the mark is taken back")
        sleep(2)
        print("velox-walk series button: \(watched) -> \(main.label) \(main.value ?? "")")
        XCTAssertNotEqual(main.label + " " + "\(main.value ?? "")", watched)
        shot("33-series-unmarked")
        goBack(app)
    }

    // MARK: - Light

    @MainActor
    func test05zLightPages() throws {
        appearance = "light"
        let app = launch()
        openLibrary(app)
        sleep(6)
        shot("14-wall")
        if isPad { return }
        openTitle(app, film)
        sleep(4)
        shot("22-movie")
        goBack(app)
        openTitle(app, show)
        sleep(4)
        shot("29-series")
        goBack(app)
        openFiles(app)
        openChoosePage(app)
        XCTAssertTrue(nearby(app, davName).waitForExistence(timeout: 30))
        XCTAssertTrue(wait(60) { self.nearby(app, self.davName).label.contains("old-home.local") })
        sleep(1)
        shot("02-nearby")
    }

    // MARK: - iPad upright

    @MainActor
    func test05zzUpright() throws {
        try XCTSkipUnless(isPad, "for the iPad")
        XCUIDevice.shared.orientation = .portrait
        let app = launch()
        openLibrary(app)
        sleep(5)
        shot("portrait-14-wall")
        openTitle(app, film)
        sleep(4)
        shot("portrait-22-movie")
    }

    // MARK: - 7. Titles that lack something

    @MainActor
    func test06TitlesThatLackSomething() throws {
        let app = launch()
        for (title, name) in [("第九节车厢没有灯", "34-no-poster"), ("慢半拍合唱团", "35-no-backdrop"),
                              ("驯风的人", "36-bare")] {
            openTitle(app, title)
            sleep(4)
            shot(name)
            goBack(app)
        }
        openSources(app)
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'settingsSource-'")).firstMatch
        source.tap()
        sleep(3)
        shot("37-state-partly-recognized")
    }

    // MARK: - 6. The server goes away

    @MainActor
    func test07ServerGoesAwayAndComesBack() throws {
        // First as it normally happens: the server is gone, the pictures are kept.
        server("stop")
        var app = launch()
        openLibrary(app)
        let banner = app.staticTexts["libraryOffline"]
        XCTAssertTrue(banner.waitForExistence(timeout: 90) || scrollTo(app, banner), "the wall says it is offline")
        sleep(6)
        shot("37b-offline-wall-pictures-kept")
        app.terminate()
        server("start")
        app = launch()
        openLibrary(app)
        sleep(5)
        // Then with the pictures dropped, so that some are missing while offline.
        openSettings(app)
        let cache = app.buttons["settingsCache"]
        XCTAssertTrue(scrollTo(app, cache))
        cache.tap()
        XCTAssertTrue(app.alerts.firstMatch.waitForExistence(timeout: 5))
        app.alerts.firstMatch.buttons.element(boundBy: app.alerts.firstMatch.buttons.count - 1).tap()
        app.terminate()

        server("stop")
        app = launch()
        openLibrary(app)
        let offline = app.staticTexts["libraryOffline"]
        XCTAssertTrue(offline.waitForExistence(timeout: 90) || scrollTo(app, offline), "the wall says it is offline")
        sleep(4)
        shot("38-offline-wall")
        openTitle(app, film)
        sleep(3)
        shot("39-offline-movie")
        goBack(app)
        openTitle(app, show)
        sleep(3)
        shot("40-offline-series")
        goBack(app)
        for _ in 0..<16 { app.swipeDown(velocity: .fast) }
        sleep(2)
        shot("41-offline-resume")
        let resume = app.buttons["libraryResume"]
        if resume.exists {
            resume.tap()
            sleep(12)
            shot("42-offline-tap-resume")
            if app.buttons["playerErrorClose"].exists || app.buttons["playerClose"].exists { closePlayer(app) }
        }

        // A rescan that cannot succeed.
        openSources(app)
        app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'settingsSource-'")).firstMatch.tap()
        let scan = app.buttons["sourceScan"]
        XCTAssertTrue(scrollTo(app, scan))
        if scan.isEnabled { scan.tap() }
        sleep(15)
        shot("43-state-scan-failed")

        // The server comes back while the app shows the wall: the button reconnects.
        app.terminate()
        app = launch()
        openLibrary(app)
        let retry = app.buttons["libraryOfflineRetry"]
        XCTAssertTrue(retry.waitForExistence(timeout: 90) || scrollTo(app, retry))
        server("start")
        retry.tap()
        XCTAssertTrue(app.staticTexts["libraryOffline"].waitForNonExistence(timeout: 90), "online again")
        sleep(10)
        shot("44-back-online")
    }

    // MARK: - 8. Everything removed

    @MainActor
    func test08RemovingEverything() throws {
        let app = launch()
        removeSources(app)
        sleep(3)
        shot("45-state-all-removed")
    }

    // MARK: - Getting around

    @MainActor
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-appearance", appearance,
            "-muteForTesting", "-veloxKeepControls", "-flatGlass",
            "-nearbyOnly", "living-room-nas.local,old-home.local",
        ]
        app.launch()
        return app
    }

    /// A tab on the iPhone, a row of the sidebar on the iPad.
    @MainActor
    private func tab(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        isPad ? app.cells.staticTexts[name].firstMatch : app.buttons[name].firstMatch
    }

    @MainActor
    private func openLibrary(_ app: XCUIApplication) {
        let entry = tab(app, "媒体库")
        // A title's page has neither the sidebar nor the tabs.
        if !entry.waitForExistence(timeout: 3), app.buttons["backButton"].exists { goBack(app) }
        // Upright, the sidebar is away and the wall is what is open.
        if isPad, !entry.waitForExistence(timeout: 3), app.buttons["wallPoster"].firstMatch.exists { return }
        // The tab bar shrinks on a scrolled page.
        if !entry.waitForExistence(timeout: 5) { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(entry.waitForExistence(timeout: 30))
        entry.tap()
    }

    @MainActor
    private func openFiles(_ app: XCUIApplication, allowFirstRun: Bool = false) {
        if allowFirstRun, app.staticTexts["firstRunTitle"].waitForExistence(timeout: 8) { return }
        let entry = tab(app, "文件源")
        // The tab bar shrinks on a scrolled page.
        if !entry.waitForExistence(timeout: 5) { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(entry.waitForExistence(timeout: 30))
        entry.tap()
    }

    /// The page that lists the servers nearby.
    @MainActor
    private func openChoosePage(_ app: XCUIApplication) {
        let share = app.buttons["first.share"]
        if share.waitForExistence(timeout: 5) {
            // From the first page it opens on the form; the list is one step back.
            share.tap()
            let back = app.buttons["addBack"]
            XCTAssertTrue(back.waitForExistence(timeout: 8))
            back.tap()
            return
        }
        for _ in 0..<4 where !(app.buttons["sourcesAdd"].exists && app.buttons["sourcesAdd"].isHittable) {
            let back = app.buttons["sourceBack"].firstMatch
            if back.exists && back.isHittable { back.tap() } else { openFiles(app) }
            sleep(1)
        }
        app.buttons["sourcesAdd"].tap()
    }

    @MainActor
    private func openMovies(_ app: XCUIApplication) {
        openFiles(app)
        let source = app.buttons.matching(
            NSPredicate(format: "identifier BEGINSWITH 'source-' AND label CONTAINS %@", nasName)
        ).firstMatch
        for _ in 0..<4 where !source.waitForExistence(timeout: 3) {
            let back = app.buttons["sourceBack"].firstMatch
            if back.exists { back.tap() }
        }
        if !source.exists {
            shot("debug-sources")
            return XCTFail("the NAS is not among the sources")
        }
        source.tap()
        // The share may stand between the server and its folders.
        if !row(app, "Movies").waitForExistence(timeout: 10) {
            app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier ==[c] 'sourceRow-demo'")).firstMatch.tap()
        }
        XCTAssertTrue(row(app, "Movies").waitForExistence(timeout: 20))
        row(app, "Movies").tap()
    }

    /// Finds a poster on the wall, scrolling as far as it takes.
    @MainActor
    private func openTitle(_ app: XCUIApplication, _ title: String) {
        openLibrary(app)
        _ = app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30)
        let poster = app.buttons.matching(
            NSPredicate(format: "identifier == 'wallPoster' AND label CONTAINS %@", title)
        ).firstMatch
        if !(poster.exists && poster.isHittable) {
            for _ in 0..<16 { app.swipeDown(velocity: .fast) }
        }
        XCTAssertTrue(scrollTo(app, poster, tries: 40), "\(title) is on the wall")
        poster.tap()
        XCTAssertTrue(app.buttons["backButton"].waitForExistence(timeout: 20), title)
    }

    @MainActor
    private func goBack(_ app: XCUIApplication) {
        let back = app.buttons["backButton"].firstMatch
        if back.exists && back.isHittable {
            back.tap()
        } else {
            // Scrolled down, the button is gone: swipe from the edge.
            let edge = app.coordinate(withNormalizedOffset: CGVector(dx: isPad ? 0.3 : 0.01, dy: 0.5))
            edge.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.5)))
        }
        sleep(1)
    }

    @MainActor
    private func openSettings(_ app: XCUIApplication) {
        openLibrary(app)
        let gear = app.buttons["settingsGear"].firstMatch
        let sidebar = app.descendants(matching: .any)["sidebarSettings"].firstMatch
        if isPad && sidebar.exists { return sidebar.tap() }
        for _ in 0..<16 where !(gear.exists && gear.isHittable) { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(gear.waitForExistence(timeout: 20))
        gear.tap()
    }

    /// The settings, scrolled to the list of sources.
    @MainActor
    private func openSources(_ app: XCUIApplication) {
        openSettings(app)
        let source = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'settingsSource-'")).firstMatch
        // One column has a row that leads to the list; two have a category.
        for identifier in ["settingsSources", "settingsCategory-sources"] {
            let entry = app.buttons[identifier]
            if entry.waitForExistence(timeout: 3) { entry.tap(); break }
        }
        XCTAssertTrue(scrollTo(app, source))
    }

    @MainActor
    private func removeSources(_ app: XCUIApplication) {
        openSources(app)
        let sources = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'settingsSource-'"))
        for _ in 0..<4 where sources.firstMatch.waitForExistence(timeout: 5) {
            sources.firstMatch.tap()
            let remove = app.buttons["sourceRemove"]
            XCTAssertTrue(scrollTo(app, remove))
            remove.tap()
            let alert = app.alerts.firstMatch
            XCTAssertTrue(alert.waitForExistence(timeout: 5))
            alert.buttons.element(boundBy: alert.buttons.count - 1).tap()
            XCTAssertTrue(remove.waitForNonExistence(timeout: 20))
            sleep(2)
        }
        // Back out of the list, then out of the settings.
        for _ in 0..<3 {
            let back = app.buttons.matching(identifier: "settingsBack").allElementsBoundByIndex.last { $0.isHittable }
            guard let back else { break }
            back.tap()
            sleep(1)
        }
    }

    @MainActor
    private func signIn(_ app: XCUIApplication) {
        let user = environment["VELOX_DEMO_USER"] ?? ""
        let password = environment["VELOX_DEMO_PASSWORD"] ?? ""
        app.textFields["addUsername"].tap()
        app.textFields["addUsername"].typeText(user + "\n")
        app.secureTextFields["addPassword"].typeText(password)
        shot("login-\(app.textFields["addAddress"].value.map { "\($0)".contains("http") ? "dav" : "smb" } ?? "")")
        app.buttons["addConnect"].tap()
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30), "signed in")
        declineSavePassword(app, then: app.buttons["addClose"])
    }

    @MainActor
    private func finishAdding(_ app: XCUIApplication) {
        let start = app.buttons["addStartScan"]
        if !start.isEnabled {
            let folders = app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
            for index in 0..<folders.count { folders.element(boundBy: index).tap() }
        }
        start.tap()
        XCTAssertTrue(start.waitForNonExistence(timeout: 30))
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
        for _ in 0..<12 {
            if element.exists, element.isHittable { return true }
            app.swipeDown()
        }
        return element.exists && element.isHittable
    }

    // MARK: - The player

    @MainActor
    private func row(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.descendants(matching: .any)["sourceRow-\(name)"].firstMatch
    }

    @MainActor
    private func nearby(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons["addNearby-" + name]
    }

    /// Waits for the video to move. The controls stay up for the whole test.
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
        // The track is inset from its frame, so a tap lands a little off: aim again.
        let slack = max(10, total / 100)
        var aim = target
        for _ in 0..<3 {
            bar.coordinate(withNormalizedOffset: CGVector(dx: CGFloat(aim) / CGFloat(total), dy: 0.5)).tap()
            sleep(2)
            let off = target - seconds(app, "playerCurrentTime")
            if abs(off) <= slack { break }
            aim += off
        }
        XCTAssertTrue(wait(30) { abs(self.seconds(app, "playerCurrentTime") - target) <= max(10, total / 40) },
                      "jumped to \(target) of \(total): \(seconds(app, "playerCurrentTime"))")
    }

    @MainActor
    private func expectAbout25Minutes(_ app: XCUIApplication, _ place: String) {
        waitForPicture(app)
        let time = seconds(app, "playerCurrentTime")
        print("velox-walk carried on \(place) at \(time) s")
        XCTAssertTrue((1350...1700).contains(time), "\(place): \(time)")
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

    private func server(_ command: String) {
        guard let path = environment["VELOX_DEMO_CONTROL"] else { return XCTFail("no control file") }
        XCTAssertNoThrow(try command.write(toFile: path, atomically: true, encoding: .utf8))
        XCTAssertTrue(wait(30) { !FileManager.default.fileExists(atPath: path) }, command)
        sleep(1)
    }

    @MainActor
    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let device = environment["VELOX_DEVICE"] ?? (isPad ? "ipad" : "iphone")
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(device)-\(appearance)-\(name).png")
        XCTAssertNoThrow(try image.pngRepresentation.write(to: url))
    }
}
#endif
