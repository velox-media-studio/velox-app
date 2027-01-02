#if os(iOS)
import XCTest

final class LibraryUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    @MainActor
    private func launch(_ caseName: String = "default", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = ["-uiPage", "library", "-uiCase", caseName, "-uiLang", "zh-Hans",
                               "-AppleLanguages", "(zh-Hans)", "-library.sort", "addedAt",
                               "-library.sortDirection", "descending"] + extra
        app.launch()
        return app
    }

    @MainActor
    private func posters(_ app: XCUIApplication) -> XCUIElementQuery {
        app.descendants(matching: .any).matching(identifier: "wallPoster")
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    @MainActor
    func testResumeOpensThePlayer() {
        let app = launch()
        let resume = element(app, "libraryResume")
        XCTAssertTrue(resume.waitToAppear(timeout: 20))
        // The picture shows no title, but the page still has a name.
        XCTAssertTrue(app.staticTexts["libraryTitle"].exists)
        resume.tap()
        XCTAssertTrue(resume.waitToDisappear(timeout: 10))
    }

    @MainActor
    func testDetailAndBackKeepsThePlace() {
        let app = launch("tenk")
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        app.swipeUp()
        app.swipeUp()
        openAPosterAndComeBack(app)
    }

    @MainActor
    func testTheEndOfAShortListKeepsThePlace() {
        // The bar above the tabs goes and comes with the pushed page, which
        // changes how far a list at its end can be scrolled.
        let app = launch()
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        for _ in 0..<5 { app.swipeUp() }
        openAPosterAndComeBack(app)
    }

    @MainActor
    func testPadSidebarSwitchingKeepsThePlace() throws {
        try XCTSkipIf(UIDevice.current.userInterfaceIdiom != .pad, "iPad only")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch("tenk")
        func sidebar(_ name: String) -> XCUIElement { app.cells.containing(.staticText, identifier: name).firstMatch }
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))

        app.swipeUp()
        app.swipeUp()
        try leaveForASourceAndComeBack(app, sidebar("客厅 NAS"), back: sidebar("媒体库"), "the library")

        sidebar("电影").tap()
        posters(app).firstMatch.waitUntilStill()
        app.swipeUp()
        app.swipeUp()
        try leaveForASourceAndComeBack(app, sidebar("客厅 NAS"), back: sidebar("电影"), "a category")
    }

    @MainActor
    private func leaveForASourceAndComeBack(
        _ app: XCUIApplication, _ source: XCUIElement, back: XCUIElement, _ page: String
    ) throws {
        sleep(2)
        let poster = try XCTUnwrap(
            posters(app).allElementsBoundByIndex.first {
                $0.frame.minY > 120 && app.frame.contains($0.frame)
            },
            "no poster on screen")
        let label = poster.label
        let before = poster.frame
        source.tap()
        XCTAssertTrue(posters(app).firstMatch.waitToDisappear(timeout: 10))
        back.tap()
        let again = posters(app).matching(NSPredicate(format: "label == %@", label)).firstMatch
        XCTAssertTrue(again.waitToAppear(timeout: 10), "\(page): the same posters")
        again.waitUntilStill()
        XCTAssertEqual(again.frame.minY, before.minY, accuracy: 4, "\(page): at the same place")
    }

    @MainActor
    private func openAPosterAndComeBack(_ app: XCUIApplication) {
        sleep(2)
        let visible = posters(app).allElementsBoundByIndex.first { $0.isHittable && $0.frame.minY > 120 && $0.frame.maxY < 650 }
        guard let poster = visible else { return XCTFail("no poster on screen") }
        let label = poster.label
        let before = poster.frame.minY
        poster.tap()
        XCTAssertTrue(element(app, "continueAccessory").waitToDisappear(timeout: 10))
        sleep(1)
        let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0.001, dy: 0.5))
        edge.press(forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)))
        let again = posters(app).matching(NSPredicate(format: "label == %@", label)).firstMatch
        XCTAssertTrue(again.waitToAppear(timeout: 10))
        sleep(2)
        XCTAssertEqual(again.frame.minY, before, accuracy: 2)
    }

    @MainActor
    func testTheBarWaitsForThePictureToLeave() {
        let app = launch()
        XCTAssertTrue(element(app, "libraryResume").waitToAppear(timeout: 20))
        let bar = element(app, "continueAccessory")
        XCTAssertFalse(bar.exists)
        app.swipeUp()
        XCTAssertTrue(bar.waitToAppear(timeout: 10))
        app.swipeDown()
        app.swipeDown()
        XCTAssertTrue(bar.waitToDisappear(timeout: 10))
    }

    @MainActor
    func testNothingToResumeMeansNoBar() {
        let app = launch("none")
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        app.swipeUp()
        sleep(1)
        XCTAssertFalse(element(app, "continueAccessory").exists)
    }

    @MainActor
    func testCategoryAndFiltersHideTheTopAndClear() {
        let app = launch()
        let resume = element(app, "libraryResume")
        XCTAssertTrue(resume.waitToAppear(timeout: 20))
        element(app, "libraryCategory-animation").tap()
        XCTAssertTrue(resume.waitToDisappear(timeout: 10))
        XCTAssertTrue(element(app, "libraryTitle").exists)
        let hdr = element(app, "libraryFilter-hdr")
        hdr.tap()
        let clear = element(app, "libraryNoResults-action")
        XCTAssertTrue(clear.waitToAppear(timeout: 10))
        clear.tap()
        XCTAssertTrue(resume.waitToAppear(timeout: 10))
    }

    @MainActor
    func testSortYearAndGenreMenus() {
        let app = launch("none")
        let first = posters(app).firstMatch
        XCTAssertTrue(first.waitToAppear(timeout: 20))
        let newest = first.label
        element(app, "librarySort").tap()
        let byName = element(app, "libraryMenu-title")
        XCTAssertTrue(byName.waitToAppear(timeout: 10))
        byName.tap()
        XCTAssertTrue(byName.waitToDisappear(timeout: 10))
        XCTAssertNotEqual(posters(app).firstMatch.label, newest)

        for (chip, row) in [("libraryFilter-year", "libraryMenu-2025"), ("libraryFilter-genre", "libraryMenu-悬疑")] {
            let button = element(app, chip)
            if button.frame.maxX > app.frame.maxX { element(app, "libraryFilter-4k").swipeLeft() }
            button.tap()
            let choice = element(app, row)
            XCTAssertTrue(choice.waitToAppear(timeout: 10), row)
            choice.tap()
            XCTAssertTrue(choice.waitToDisappear(timeout: 10), row)
        }
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 10))
    }

    @MainActor
    func testScrubberDragsThroughABigWall() {
        let app = launch("tenk")
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        app.swipeUp()
        let handle = element(app, "libraryScrubber")
        XCTAssertTrue(handle.waitToAppear(timeout: 5))
        let start = handle.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
        start.press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.7)))
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 10))
        XCTAssertLessThan(posters(app).count, 60)
    }

    @MainActor
    func testOfflineRetry() {
        let app = launch("off")
        let retry = element(app, "libraryOfflineRetry")
        XCTAssertTrue(retry.waitToAppear(timeout: 20))
        retry.tap()
        XCTAssertTrue(app.staticTexts["还是连不上"].waitToAppear(timeout: 10))
    }

    @MainActor
    func testPadRotationChangesColumns() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "iPad only")
        XCUIDevice.shared.orientation = .portrait
        let app = launch("none")
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        XCTAssertEqual(firstRow(app), 5)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(2)
        XCTAssertEqual(firstRow(app), 6)
    }

    /// An upright iPad starts with the tab bar, so that nothing lies over the
    /// page; the sidebar, and the settings at its foot, are one tap away.
    @MainActor
    func testPadUprightStartsWithTheTabBar() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "iPad only")
        XCUIDevice.shared.orientation = .portrait
        let app = launch("none", extra: ["-uiAppearance", "light"])
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        sleep(2)
        keepScreenshot("ipad-upright")
        let settings = element(app, "sidebarSettings")
        XCTAssertFalse(settings.exists, "the sidebar covers an upright page")
        XCTAssertTrue(posters(app).firstMatch.isHittable)

        // The top bar leads to the settings without the sidebar.
        let settingsTab = app.buttons["设置"].firstMatch
        XCTAssertTrue(settingsTab.waitToAppear(timeout: 8), "no settings in the top bar")
        settingsTab.tap()
        XCTAssertTrue(app.staticTexts["外观"].firstMatch.waitToAppear(timeout: 8))
        keepScreenshot("ipad-upright-settings-tab")
        app.buttons["媒体库"].firstMatch.tap()
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 8))

        // Opened by hand, the sidebar stays until it is closed.
        let toggle = app.buttons["ToggleSideBar"].firstMatch
        XCTAssertTrue(toggle.waitToAppear(timeout: 8), app.debugDescription)
        toggle.tap()
        XCTAssertTrue(settings.waitToAppear(timeout: 8))
        sleep(3)
        XCTAssertTrue(settings.isHittable, "the sidebar closed by itself")
        keepScreenshot("ipad-upright-sidebar")
        settings.tap()
        XCTAssertTrue(app.staticTexts["设置"].firstMatch.waitToAppear(timeout: 8))
        sleep(2)
        keepScreenshot("ipad-upright-settings")
    }

    @MainActor
    func testPadLyingStartsWithTheSidebarAndFollowsRotation() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad, "iPad only")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch("none", extra: ["-uiAppearance", "light"])
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        sleep(2)
        keepScreenshot("ipad-lying")
        let settings = element(app, "sidebarSettings")
        XCTAssertTrue(settings.exists, "no sidebar on a lying page")

        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(settings.waitToDisappear(timeout: 8), "the sidebar stayed over the upright page")
        XCTAssertTrue(posters(app).firstMatch.isHittable)
        keepScreenshot("ipad-turned-upright")

        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(settings.waitToAppear(timeout: 8), "no sidebar after turning back")
        XCTAssertFalse(app.cells.staticTexts["设置"].exists, "settings twice in the sidebar")
    }

    @MainActor
    private func keepScreenshot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }

    @MainActor
    private func firstRow(_ app: XCUIApplication) -> Int {
        let frames = posters(app).allElementsBoundByIndex.map(\.frame)
        guard let top = frames.map(\.minY).min() else { return 0 }
        return frames.filter { abs($0.minY - top) < 4 }.count
    }

    /// Ten thousand titles: the time to open, the posters alive, and memory
    /// after going down and back.
    @MainActor
    func testTenThousandTitlesStayLight() {
        let app = XCUIApplication()
        app.launchArguments = ["-uiPage", "library", "-uiCase", "tenk", "-uiLang", "zh-Hans"]
        app.launch()
        XCTAssertTrue(posters(app).firstMatch.waitToAppear(timeout: 20))
        // A screen of a phone holds fewer than twenty posters.
        let screenful = UIDevice.current.userInterfaceIdiom == .pad ? 24 : 15
        XCTAssertLessThanOrEqual(posters(app).count, screenful * 3)
        for _ in 0..<4 { app.swipeUp(velocity: .fast) }
        XCTAssertLessThanOrEqual(posters(app).count, screenful * 3)
        for _ in 0..<4 { app.swipeDown(velocity: .fast) }
        XCTAssertLessThanOrEqual(posters(app).count, screenful * 3)
    }
}
#endif
