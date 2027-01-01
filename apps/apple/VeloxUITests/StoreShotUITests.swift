#if os(iOS)
import XCTest

/// The App Store screenshots and the recording for App Review, on a fresh
/// install against a share on this computer. Simulator only, run by
/// `store/screenshots/capture.sh`. Skipped unless `VELOX_STORE_LANG` is set.
final class StoreShotUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var language: String { environment["VELOX_STORE_LANG"] ?? "en" }
    private var chinese: Bool { language == "zh" }
    private var film: String { chinese ? "雾港" : "Fog Harbor" }
    private var series: String { chinese ? "第七个信号" : "The Seventh Signal" }
    private var nas: String { chinese ? "家里的 NAS" : "Home NAS" }
    // As the app names the track's language, in the interface language.
    private var secondLanguage: String { chinese ? "英" : "Spanish" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_STORE_LANG"] == nil, "VELOX_STORE_LANG is not set")
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testScreenshots() throws {
        let app = launch()
        openChoosePage(app)
        let server = app.buttons["addNearby-" + nas]
        XCTAssertTrue(server.waitForExistence(timeout: 40), "the share is listed")
        XCTAssertTrue(wait(60) { server.label.contains("home-nas.local") }, server.label)
        sleep(3)
        shot("4-sources")

        // The list is pictured with the usual SMB port; the share itself listens
        // on another, typed by hand.
        typeShare(app)
        signIn(app)
        scanEverything(app)
        // Launched again, so no panel of the system is left over the wall. The
        // password is in the keychain.
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 60))
        sleep(5)
        XCTAssertFalse(app.staticTexts["libraryOffline"].exists, "the share is reachable")
        hideSidebar(app)

        open(app, film)
        app.buttons["playButton"].tap()
        waitForPicture(app)
        seek(app, toSeconds: 42 * 60)
        waitForPicture(app)
        // An iPhone plays on its side; upright fills a tall screenshot.
        let turn = app.buttons["playerTurn"]
        if UIDevice.current.userInterfaceIdiom == .phone, turn.exists {
            turn.tap()
            sleep(3)
        }
        app.buttons["playerSubtitlesAudio"].tap()
        let second = app.buttons["playerSecondSubtitle"]
        XCTAssertTrue(second.waitForExistence(timeout: 8))
        second.tap()
        let track = app.buttons.matching(
            NSPredicate(format: "identifier == 'playerSubtitleTrack' AND label CONTAINS %@", secondLanguage)
        ).firstMatch
        XCTAssertTrue(track.waitForExistence(timeout: 8))
        track.tap()
        sleep(4)
        shot("5-panel")
        closePanel(app)
        sleep(3)
        shot("3-player")
        closePlayer(app)
        goBack(app)

        open(app, series)
        XCTAssertTrue(app.buttons["seriesPlayButton"].waitForExistence(timeout: 20))
        sleep(6)
        shot("2-detail")
        goBack(app)

        showPostersOnly(app)
        XCTAssertFalse(app.staticTexts["libraryOffline"].exists, "the share is reachable")
        shot("1-library")
    }

    /// The steps a reviewer cannot try without a NAS. The host records the
    /// screen while this runs.
    @MainActor
    func testReviewRecording() throws {
        let app = launch()
        let share = app.buttons["first.share"]
        XCTAssertTrue(share.waitForExistence(timeout: 30))
        signal("start")
        sleep(3)
        share.tap()
        let kind = app.buttons["addKind-smb"]
        if !kind.waitForExistence(timeout: 3) { app.buttons["addBack"].tap() }
        XCTAssertTrue(kind.waitForExistence(timeout: 8))
        sleep(2)
        typeShare(app)
        signIn(app)
        sleep(2)
        scanEverything(app)
        hideSidebar(app)
        sleep(4)

        open(app, film)
        sleep(2)
        app.buttons["playButton"].tap()
        waitForPicture(app)
        sleep(3)
        seek(app, toSeconds: 20 * 60)
        waitForPicture(app)
        sleep(6)
        closePlayer(app)
        sleep(3)
        goBack(app)
        sleep(3)
        open(app, film)
        sleep(3)
        app.buttons["playButton"].tap()
        waitForPicture(app)
        XCTAssertGreaterThan(seconds(app, "playerCurrentTime"), 19 * 60, "carries on")
        sleep(7)
        closePlayer(app)
        sleep(2)
        signal("stop")
    }

    // MARK: - Steps

    @MainActor
    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", chinese ? "(zh-Hans)" : "(en)", "-AppleLocale", chinese ? "zh_CN" : "en_US",
            "-appearance", "dark", "-muteForTesting", "-veloxKeepControls",
            // Nothing else on the network is listed.
            "-nearbyOnly", "home-nas.local,media-box.local",
        ]
        app.launch()
        return app
    }

    @MainActor
    private func openChoosePage(_ app: XCUIApplication) {
        let share = app.buttons["first.share"]
        XCTAssertTrue(share.waitForExistence(timeout: 30))
        share.tap()
        // It opens on the form; the list of servers is one step back.
        let back = app.buttons["addBack"]
        XCTAssertTrue(back.waitForExistence(timeout: 8))
        back.tap()
    }

    @MainActor
    private func typeShare(_ app: XCUIApplication) {
        // The list of servers reaches the form through "Network Share".
        let kind = app.buttons["addKind-smb"]
        if !kind.waitForExistence(timeout: 2) { app.buttons["addShare"].tap() }
        XCTAssertTrue(kind.waitForExistence(timeout: 8))
        kind.tap()
        let address = app.textFields["addAddress"]
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        address.tap()
        address.typeText("127.0.0.1:14455\n")
    }

    @MainActor
    private func toTop(_ app: XCUIApplication) {
        for _ in 0..<8 { app.swipeDown(velocity: .fast) }
        sleep(2)
    }

    /// The wall scrolled until its first row is at the top: the filters above
    /// it name picture formats that the store texts do not mention.
    @MainActor
    private func showPostersOnly(_ app: XCUIApplication) {
        toTop(app)
        let first = app.buttons["wallPoster"].firstMatch
        XCTAssertTrue(first.waitForExistence(timeout: 10))
        // An iPad's floating tab bar takes the top, so the wall goes under it.
        let distance = first.frame.minY - (UIDevice.current.userInterfaceIdiom == .pad ? 20 : 70)
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8))
        start.press(
            forDuration: 0.05, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -distance)),
            withVelocity: .slow, thenHoldForDuration: 0.5)
        sleep(6)
    }

    @MainActor
    private func signIn(_ app: XCUIApplication) {
        let user = app.textFields["addUsername"]
        user.tap()
        user.typeText("demo\n")
        app.secureTextFields["addPassword"].typeText("lantern-42")
        app.buttons["addConnect"].tap()
        XCTAssertTrue(app.buttons["addStartScan"].waitForExistence(timeout: 40), "signed in")
        declineSavingThePassword(app)
    }

    /// The system may offer to keep the password, in a panel over the next page.
    @MainActor
    private func declineSavingThePassword(_ app: XCUIApplication) {
        let inApp = app.buttons["Not Now"]
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Not Now"]
        guard wait(15, { inApp.exists || system.exists }) else { return }
        sleep(1)
        for button in [inApp, system] where button.exists { button.tap() }
        sleep(1)
    }

    /// An upright iPad lays the sidebar over the wall, dimming it; the first tap
    /// there would only put the sidebar away.
    @MainActor
    private func hideSidebar(_ app: XCUIApplication) {
        guard app.buttons["sidebarSettings"].waitForExistence(timeout: 3) else { return }
        app.buttons["ToggleSidebar"].firstMatch.tap()
        sleep(2)
    }

    @MainActor
    private func scanEverything(_ app: XCUIApplication) {
        let folders = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
        XCTAssertTrue(wait(30) { folders.count >= 2 })
        sleep(1)
        for index in 0..<folders.count where !folders.element(boundBy: index).isSelected {
            folders.element(boundBy: index).tap()
        }
        sleep(1)
        let start = app.buttons["addStartScan"]
        start.tap()
        // The panel can come this late too, and then it took the tap.
        XCTAssertTrue(wait(90) {
            if app.buttons["wallPoster"].firstMatch.exists { return true }
            let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            for button in [app.buttons["Not Now"], system.buttons["Not Now"]] where button.exists {
                button.tap()
                sleep(1)
            }
            if start.exists, start.isHittable { start.tap() }
            sleep(2)
            return false
        })
        let scanning = app.descendants(matching: .any)["libraryScan"].firstMatch
        XCTAssertTrue(wait(400) { !scanning.exists }, "the scan ends")
        sleep(3)
    }

    @MainActor
    private func open(_ app: XCUIApplication, _ title: String) {
        let poster = app.buttons.matching(
            NSPredicate(format: "identifier == 'wallPoster' AND label CONTAINS %@", title)
        ).firstMatch
        XCTAssertTrue(app.buttons["wallPoster"].firstMatch.waitForExistence(timeout: 30))
        // An iPad calls posters that are plainly on screen not hittable, so the
        // frame decides and the tap goes to its middle.
        let screen = app.windows.firstMatch.frame.insetBy(dx: 0, dy: 60)
        var onScreen: Bool { poster.exists && screen.contains(CGPoint(x: poster.frame.midX, y: poster.frame.midY)) }
        // It may be above where the wall was left, so look from the top down.
        if !onScreen { toTop(app) }
        for _ in 0..<20 where !onScreen { app.swipeUp() }
        XCTAssertTrue(onScreen, "\(title) is on the wall")
        poster.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
        XCTAssertTrue(app.buttons["backButton"].waitForExistence(timeout: 20), title)
    }

    @MainActor
    private func goBack(_ app: XCUIApplication) {
        app.buttons["backButton"].firstMatch.tap()
        sleep(1)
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
        // The track is inset from its frame, so a tap lands a little off: aim again.
        var aim = target
        for _ in 0..<3 {
            bar.coordinate(withNormalizedOffset: CGVector(dx: CGFloat(aim) / CGFloat(total), dy: 0.5)).tap()
            sleep(2)
            let off = target - seconds(app, "playerCurrentTime")
            if abs(off) <= total / 100 { break }
            aim += off
        }
    }

    /// A tap on the picture, away from the panel, puts the panel away.
    @MainActor
    private func closePanel(_ app: XCUIApplication) {
        let panel = app.descendants(matching: .any)["playerPanel"].firstMatch
        for point in [CGVector(dx: 0.2, dy: 0.15), CGVector(dx: 0.1, dy: 0.5)] where panel.exists {
            app.coordinate(withNormalizedOffset: point).tap()
            sleep(1)
        }
    }

    @MainActor
    private func closePlayer(_ app: XCUIApplication) {
        app.buttons["playerClose"].tap()
        XCTAssertTrue(wait(10) { !app.buttons["playerClose"].exists })
    }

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

    /// Tells the host where the part worth recording starts and ends.
    private func signal(_ word: String) {
        guard let directory = environment["VELOX_SHOTS"] else { return }
        FileManager.default.createFile(atPath: "\(directory)/\(word)", contents: nil)
    }

    @MainActor
    private func shot(_ name: String) {
        guard let directory = environment["VELOX_SHOTS"] else { return XCTFail("no VELOX_SHOTS") }
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).png")
        XCTAssertNoThrow(try XCUIScreen.main.screenshot().pngRepresentation.write(to: url))
    }
}
#endif
