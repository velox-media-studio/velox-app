// The file source pages on iPhone and iPad.
#if os(iOS)
import XCTest

/// The Sources tab on the sample sources.
final class SourcesUITests: XCTestCase {
    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        continueAfterFailure = false
        // Earlier tests can leave the phone on its side; these are written for upright.
        if UIDevice.current.userInterfaceIdiom == .phone { XCUIDevice.shared.orientation = .portrait }
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans", "-uiPage", "sources",
        ] + arguments
        app.launch()
        return app
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
    }

    @MainActor
    private func row(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        element(app, "sourceRow-" + name)
    }

    @MainActor
    private func wait(_ element: XCUIElement, _ predicate: String, _ argument: String, _ what: String) {
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: predicate, argument), object: element
        )
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: 8), .completed, what)
    }

    /// The phone's folder title is a menu whose label starts with the name.
    @MainActor
    private func expectPage(_ app: XCUIApplication, _ name: String, _ what: String) {
        let title = app.buttons["sourceTitle"].firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 8), what)
        wait(title, "label BEGINSWITH %@", name, what + " (title is " + title.label + ")")
    }

    @MainActor
    private func disappears(_ element: XCUIElement) -> Bool {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == false"), object: element)
        return XCTWaiter().wait(for: [expectation], timeout: 8) == .completed
    }

    @MainActor
    private func drag(_ app: XCUIApplication, from: CGVector, to: CGVector, velocity: XCUIGestureVelocity = .default) {
        app.coordinate(withNormalizedOffset: from).press(
            forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: to), withVelocity: velocity,
            thenHoldForDuration: velocity.rawValue <= XCUIGestureVelocity.slow.rawValue ? 0.4 : 0
        )
    }

    @MainActor
    private func skipUnlessPhone() throws {
        guard UIDevice.current.userInterfaceIdiom == .phone else { throw XCTSkip("phone only") }
    }

    @MainActor
    func testBrowsingAndGoingBack() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        let nas = element(app, "source-10")
        XCTAssertTrue(nas.waitForExistence(timeout: 10))
        nas.tap()
        row(app, "影音").tap()
        row(app, "电影").tap()
        expectPage(app, "电影", "three levels down")

        app.buttons["sourceBack"].tap()
        expectPage(app, "影音", "the back button goes up one level")
        row(app, "电影").tap()
        expectPage(app, "电影", "down again")

        // Scroll a little, open a folder, come back: the row has not moved.
        let folder = row(app, "导演讲解")
        XCTAssertTrue(folder.waitForExistence(timeout: 8))
        drag(app, from: CGVector(dx: 0.5, dy: 0.7), to: CGVector(dx: 0.5, dy: 0.62), velocity: .slow)
        let before = folder.frame
        folder.tap()
        expectPage(app, "导演讲解", "into the folder")

        drag(app, from: CGVector(dx: 0.01, dy: 0.5), to: CGVector(dx: 0.3, dy: 0.5), velocity: .slow)
        sleep(1)
        expectPage(app, "导演讲解", "half a swipe goes nowhere")

        drag(app, from: CGVector(dx: 0.01, dy: 0.5), to: CGVector(dx: 0.9, dy: 0.5))
        expectPage(app, "电影", "one swipe goes up exactly one level")
        sleep(1)
        expectPage(app, "电影", "and no further")
        XCTAssertEqual(folder.frame.minY, before.minY, accuracy: 2, "scroll position is kept")

        if #available(iOS 26.0, *) {
            drag(app, from: CGVector(dx: 0.25, dy: 0.5), to: CGVector(dx: 0.95, dy: 0.5), velocity: .fast)
            expectPage(app, "影音", "a swipe from the middle of the page")
            row(app, "电影").tap()
            expectPage(app, "电影", "down again")
        }

        app.buttons["sourceTitle"].tap()
        app.buttons["影音"].firstMatch.tap()
        expectPage(app, "影音", "the title menu jumps up")
        app.buttons["sourceTitle"].tap()
        app.buttons["全部文件源"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["sourcesTitle"].waitForExistence(timeout: 8))
    }

    /// A finger that moves slowly and lifts without stopping.
    @MainActor
    private func slowSwipe(_ app: XCUIApplication, from: CGVector, to: CGVector) {
        app.coordinate(withNormalizedOffset: from).press(
            forDuration: 0.05, thenDragTo: app.coordinate(withNormalizedOffset: to), withVelocity: 250,
            thenHoldForDuration: 0
        )
    }

    @MainActor
    private func openMovies(_ app: XCUIApplication) {
        let nas = element(app, "source-10")
        XCTAssertTrue(nas.waitForExistence(timeout: 10))
        nas.tap()
        row(app, "影音").tap()
        row(app, "电影").tap()
        expectPage(app, "电影", "three levels down")
    }

    @MainActor
    private func backIntoMovies(_ app: XCUIApplication) {
        row(app, "电影").tap()
        expectPage(app, "电影", "down again")
    }

    @MainActor
    func testSwipeFromMiddleEveryTime() throws {
        try skipUnlessPhone()
        guard #available(iOS 26.0, *) else { throw XCTSkip("needs iOS 26") }
        let app = launch(["-uiCase", "default"])
        openMovies(app)
        for round in 1...10 {
            if round.isMultiple(of: 2) {
                slowSwipe(app, from: CGVector(dx: 0.3, dy: 0.5), to: CGVector(dx: 0.95, dy: 0.5))
            } else {
                drag(app, from: CGVector(dx: 0.3, dy: 0.5), to: CGVector(dx: 0.95, dy: 0.5), velocity: .fast)
            }
            expectPage(app, "影音", "swipe from the middle, round \(round)")
            backIntoMovies(app)
        }
    }

    @MainActor
    func testSwipeFromEdgeEveryTime() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        openMovies(app)
        for round in 1...10 {
            drag(app, from: CGVector(dx: 0.01, dy: 0.5), to: CGVector(dx: 0.9, dy: 0.5))
            expectPage(app, "影音", "swipe from the edge, round \(round)")
            backIntoMovies(app)
        }
    }

    /// How far a slow swipe has to travel is the system's choice and differs
    /// between widths, so only the two ends are checked.
    @MainActor
    private func nudgesAndLongSwipes(_ app: XCUIApplication) {
        for round in 1...5 {
            let start = round.isMultiple(of: 2) ? 0.3 : 0.01
            drag(app, from: CGVector(dx: start, dy: 0.5), to: CGVector(dx: start + 0.08, dy: 0.5), velocity: 80)
            sleep(1)
            expectPage(app, "电影", "a nudge springs back, round \(round)")
            drag(app, from: CGVector(dx: start, dy: 0.5), to: CGVector(dx: start + 0.65, dy: 0.5))
            expectPage(app, "影音", "a long swipe goes back, round \(round)")
            row(app, "电影").tap()
            expectPage(app, "电影", "down again, round \(round)")
        }
    }

    @MainActor
    func testANudgeStaysAndALongSwipeGoesBack() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        openMovies(app)
        nudgesAndLongSwipes(app)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(2)
        nudgesAndLongSwipes(app)
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testOtherDragsDoNotGoBack() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        openMovies(app)
        for _ in 1...5 {
            // Mostly upward and downward, drifting to the right.
            drag(app, from: CGVector(dx: 0.4, dy: 0.7), to: CGVector(dx: 0.55, dy: 0.35), velocity: .fast)
            drag(app, from: CGVector(dx: 0.4, dy: 0.35), to: CGVector(dx: 0.55, dy: 0.7), velocity: .fast)
            // Along the scroll rail's side of the page.
            drag(app, from: CGVector(dx: 0.9, dy: 0.5), to: CGVector(dx: 0.99, dy: 0.5), velocity: .fast)
        }
        expectPage(app, "电影", "still in the same folder")
    }

    @MainActor
    func testSortAndGridAreRemembered() throws {
        try skipUnlessPhone()
        let preferences = ["-uiCase", "folder", "-uiPrefs", "velox.uitest.sources"]
        var app = launch(preferences)
        let fog = "Fog.Harbor.2025.2160p.BluRay.REMUX.DV.TrueHD.7.1.mkv"
        let sea = "A.Third.Of.The.Sea.2023.1080p.BluRay.x264.DTS.mkv"
        XCTAssertTrue(row(app, fog).waitForExistence(timeout: 10))
        app.buttons["sourceOptions"].tap()
        app.buttons["按大小"].firstMatch.tap()
        app.buttons["sourceOptions"].tap()
        app.buttons["网格"].firstMatch.tap()
        app.terminate()

        app = launch(preferences + ["-uiKeepPrefs"])
        let half = app.windows.firstMatch.frame.width / 2
        XCTAssertTrue(row(app, fog).waitForExistence(timeout: 10))
        XCTAssertLessThan(row(app, fog).frame.width, half, "still a grid")
        // By size the largest file comes first, right after the two folders.
        XCTAssertLessThan(row(app, fog).frame.minY, row(app, "导演讲解").frame.maxY + 40, "still by size")
        XCTAssertFalse(row(app, sea).exists && row(app, sea).frame.minY < row(app, fog).frame.minY)

        app.buttons["sourceTitle"].tap()
        app.buttons["全部文件源"].firstMatch.tap()
        element(app, "source-11").tap()
        let list = row(app, "电影")
        XCTAssertTrue(list.waitForExistence(timeout: 8))
        XCTAssertGreaterThan(list.frame.width, half, "the other source is still a list")
    }

    @MainActor
    func testLongPressMenus() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        element(app, "source-10").tap()

        // The first page is one step back, well within the time undo is offered.
        let folder = row(app, "影音")
        XCTAssertTrue(folder.waitForExistence(timeout: 10))
        folder.press(forDuration: 1)
        app.buttons["固定到最前"].firstMatch.tap()
        app.buttons["sourceBack"].tap()
        let pin = element(app, "sourcePin-影音")
        XCTAssertTrue(pin.waitForExistence(timeout: 8), "pinned folders are on the first page")
        app.buttons["toastUndo"].tap()
        XCTAssertTrue(disappears(pin), "undo takes it off again")

        element(app, "source-10").tap()
        row(app, "影音").tap()
        let shows = row(app, "剧集")
        XCTAssertTrue(shows.waitForExistence(timeout: 8))
        wait(shows, "label CONTAINS %@", "在媒体库里", "in the library to begin with")
        shows.press(forDuration: 1)
        app.buttons["移出媒体库"].firstMatch.tap()
        wait(shows, "NOT (label CONTAINS %@)", "在媒体库里", "removed")
        app.buttons["toastUndo"].tap()
        wait(shows, "label CONTAINS %@", "在媒体库里", "and back")

        row(app, "电影").tap()
        let video = row(app, "Last.Ferry.2023.1080p.BluRay.x264.DTS-HD.MA.5.1.mkv")
        XCTAssertTrue(video.waitForExistence(timeout: 8))
        XCTAssertFalse(video.label.contains("看过"))
        video.press(forDuration: 1)
        XCTAssertFalse(app.buttons["从头放"].exists, "nothing to resume, so only play")
        app.buttons["标为看过"].firstMatch.tap()
        wait(video, "label CONTAINS %@", "看过", "marked watched")

        video.press(forDuration: 1)
        app.buttons["文件信息"].firstMatch.tap()
        let info = element(app, "sourceFileInfo")
        XCTAssertTrue(info.waitForExistence(timeout: 8))
        drag(app, from: CGVector(dx: 0.5, dy: 0.55), to: CGVector(dx: 0.5, dy: 0.99), velocity: .fast)
        XCTAssertTrue(disappears(info), "the panel closes")
    }

    @MainActor
    func testOfflineAndCachedContent() throws {
        try skipUnlessPhone()
        var app = launch(["-uiCase", "offline"])
        let banner = element(app, "sourceOfflineBanner")
        XCTAssertTrue(banner.waitForExistence(timeout: 10))
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'sourceRow-' AND identifier ENDSWITH '.mkv'"))
            .firstMatch.tap()
        XCTAssertTrue(app.staticTexts["离线，暂时放不了"].waitForExistence(timeout: 5))
        app.buttons["sourceRetry"].tap()
        XCTAssertTrue(app.staticTexts["还是连不上"].waitForExistence(timeout: 8), "retry answers")
        app.terminate()

        app = launch(["-uiCase", "slowcached"])
        let first = row(app, "导演讲解")
        XCTAssertTrue(first.waitForExistence(timeout: 10))
        let end = Date().addingTimeInterval(2.5)
        repeat {
            XCTAssertFalse(element(app, "sourceOfflineBanner").exists, "cached content is not offline")
        } while Date() < end
    }

    @MainActor
    func testScrollRailOfALargeFolder() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "big"])
        let rail = element(app, "sourceRail")
        XCTAssertTrue(rail.waitForExistence(timeout: 15))
        rail.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.05)).press(
            forDuration: 0.1, thenDragTo: rail.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 1.05))
        )
        XCTAssertTrue(element(app, "sourceRailBubble").exists, "the bubble says where the list is")
        XCTAssertTrue(row(app, lastRecording()).waitForExistence(timeout: 8), "the last file is reachable")
        let rows = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'sourceRow-'"))
        XCTAssertLessThanOrEqual(rows.count, 80)
    }

    @MainActor
    func testTabsKeepTheFolderAndThePlace() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "folder"])
        let anchor = row(app, "Echo.Well.2022.1080p.WEB-DL.H.264.AAC.mkv")
        XCTAssertTrue(anchor.waitForExistence(timeout: 15))
        app.swipeUp(velocity: .slow)
        sleep(2)
        let rows = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'sourceRow-'"))
        let kept = rows.element(boundBy: rows.count / 2)
        let name = kept.identifier
        let place = kept.frame.minY
        // Scrolling down folds the tab bar into the one button on screen.
        app.tabBars.buttons["文件源"].tap()
        app.tabBars.buttons["媒体库"].tap()
        XCTAssertTrue(anchor.waitForNonExistence(timeout: 5))
        app.tabBars.buttons["文件源"].tap()
        let back = element(app, name)
        XCTAssertTrue(back.waitForExistence(timeout: 8), "the same folder")
        XCTAssertEqual(back.frame.minY, place, accuracy: 4, "at the same place")
    }

    @MainActor
    func testTheSidebarReturnsToTheFolderOfASource() throws {
        try XCTSkipIf(UIDevice.current.userInterfaceIdiom != .pad)
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-uiCase", "folder"])
        func sidebar(_ name: String) -> XCUIElement { app.cells.containing(.staticText, identifier: name).firstMatch }
        let film = row(app, "Echo.Well.2022.1080p.WEB-DL.H.264.AAC.mkv")
        XCTAssertTrue(film.waitForExistence(timeout: 15))
        sidebar("媒体库").tap()
        XCTAssertTrue(film.waitForNonExistence(timeout: 5))
        sidebar("客厅 NAS").tap()
        XCTAssertTrue(film.waitForExistence(timeout: 8), "still in the folder it was in")
        // Away and offline, the sample's other source says so.
        let offline = app.staticTexts["sourceOfflineBanner"]
        sidebar("老家 WebDAV").tap()
        XCTAssertTrue(offline.waitForExistence(timeout: 5))
        sidebar("客厅 NAS").tap()
        XCTAssertTrue(offline.waitForNonExistence(timeout: 8))
        XCTAssertTrue(film.waitForExistence(timeout: 8), "back in the folder after another source")
        sidebar("客厅 NAS").tap()
        sleep(2)
        XCTAssertTrue(film.exists, "picking the one shown changes nothing")
    }

    /// The list of a long folder: an empty file says why it cannot be played, and
    /// the last line can be tapped to show the rest. The sample screens have no
    /// player, so coming back to a row is checked by `SourceSpeedTests`.
    @MainActor
    func testEmptyFileAndHiddenFilesOfALongFolder() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "notes"])
        let empty = row(app, "VID_00000000_000000.mp4")
        XCTAssertTrue(empty.waitForExistence(timeout: 15))
        empty.tap()
        XCTAssertTrue(
            app.staticTexts.matching(NSPredicate(format: "label CONTAINS '空文件，放不了'")).firstMatch
                .waitForExistence(timeout: 5))
        XCTAssertFalse(element(app, "playerClose").exists, "an empty file does not open the player")

        let rail = element(app, "sourceRail")
        rail.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 0.05)).press(
            forDuration: 0.1, thenDragTo: rail.coordinate(withNormalizedOffset: CGVector(dx: 0.6, dy: 1.05))
        )
        let last = row(app, lastRecording())
        XCTAssertTrue(last.waitForExistence(timeout: 8))
        let hint = app.buttons["sourceHiddenHint"]
        XCTAssertTrue(hint.waitForExistence(timeout: 5), "the end of the list says what is left out")

        hint.tap()
        XCTAssertTrue(hint.waitForNonExistence(timeout: 8), "all files are shown")
    }

    /// The 2000th file of the sample recordings, named as the sample makes it.
    private func lastRecording() -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let first = calendar.date(from: DateComponents(year: 2008, month: 2, day: 3))!
        let date = first.addingTimeInterval(1999 * 81.2 * 3600 + Double((2000 * 7919) % 600) * 60)
        let c = calendar.dateComponents([.year, .month, .day, .hour, .minute, .second], from: date)
        return String(
            format: "VID_%04d%02d%02d_%02d%02d%02d.mp4", c.year!, c.month!, c.day!, c.hour!, c.minute!, c.second!
        )
    }

    @MainActor
    func testAddOpensTheFilePanel() throws {
        try skipUnlessPhone()
        let app = launch(["-uiCase", "default"])
        let add = app.buttons["sourcesAdd"]
        XCTAssertTrue(add.waitForExistence(timeout: 10))
        add.tap()
        let cancel = app.buttons.matching(NSPredicate(format: "label IN {'取消', '关闭', 'Cancel', 'Close'}")).firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 10), "the system's file panel")
        cancel.tap()
        XCTAssertTrue(disappears(cancel))
        XCTAssertTrue(add.isHittable)
    }

    @MainActor
    func testPadBackKeepsSelectionAndPosition() throws {
        guard UIDevice.current.userInterfaceIdiom == .pad else { throw XCTSkip("iPad only") }
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-uiCase", "default"])
        let nas = element(app, "source-10")
        XCTAssertTrue(nas.waitForExistence(timeout: 10))
        nas.tap()
        row(app, "影音").tap()
        row(app, "电影").tap()
        let folder = row(app, "导演讲解")
        XCTAssertTrue(folder.waitForExistence(timeout: 8))
        let top = folder.frame.minY
        drag(app, from: CGVector(dx: 0.6, dy: 0.7), to: CGVector(dx: 0.6, dy: 0.62), velocity: .slow)
        let before = folder.frame
        XCTAssertLessThan(before.minY, top - 20, "the list scrolled")
        folder.tap()
        app.buttons["source-historyBack"].tap()
        XCTAssertTrue(folder.waitForExistence(timeout: 8))
        XCTAssertEqual(folder.frame.minY, before.minY, accuracy: 2, "scroll position is kept")
        XCTAssertTrue(folder.isSelected, "the folder just visited is selected")
    }
}
#endif
