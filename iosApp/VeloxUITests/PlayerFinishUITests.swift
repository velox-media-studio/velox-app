#if os(iOS)
import XCTest

/// Cutting black bars, an added audio file, pinching over buttons and the dark
/// over a bright film. Skipped unless `VELOX_FINISH` names a folder that holds
/// the test films.
final class PlayerFinishUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }
    private var folder: String { environment["VELOX_FINISH"] ?? "" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_FINISH"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
    }

    @MainActor
    func test01CuttingBarsAndTheRealShape() throws {
        for film in ["lb", "pb"] {
            let app = open("\(film).mp4")
            shot("\(film)-before")
            upright(app, "\(film)-upright-before")
            turnCropOn(app)
            sleep(2)
            shot("\(film)-panel")
            tap(app, "playerPanelClose")
            sleep(1)
            shot("\(film)-after")
            upright(app, "\(film)-upright-after")
            app.terminate()
        }
        for film in ["rot", "ana"] {
            let app = open("\(film).mp4")
            upright(app, "\(film)-upright")
            tap(app, "playerMore")
            sleep(2)
            shot("\(film)-beside-panel")
            app.terminate()
        }
    }

    @MainActor
    func test02NothingToCutIsSaid() throws {
        let app = open("plain.mp4")
        turnCropOn(app)
        XCTAssertTrue(app.staticTexts["这部片没有自带的黑边"].waitForExistence(timeout: 10))
        shot("no-bars")
    }

    @MainActor
    func test03AnAddedAudioFile() throws {
        var app = open("voiced.mp4", arguments: ["-veloxAddAudio", "\(folder)/dub.m4a"])
        tap(app, "playerMore")
        tap(app, "playerTab-audio")
        let tracks = app.descendants(matching: .any).matching(identifier: "playerAudioTrack")
        XCTAssertTrue(wait(10) { tracks.count == 2 && tracks.element(boundBy: 1).isSelected })
        XCTAssertTrue(element(app, "playerAddAudio").exists)
        shot("audio-added")
        element(app, "playerAddAudio").tap()
        sleep(4)
        shot("audio-picker")
        app.terminate()

        for (file, words) in [("silent.mp4", "这个文件里没有声音"), ("broken.m4a", "打不开这个文件")] {
            app = open("voiced.mp4", arguments: ["-veloxAddAudio", "\(folder)/\(file)"], settle: false)
            XCTAssertTrue(app.staticTexts[words].waitForExistence(timeout: 30), words)
            tap(app, "playerMore")
            tap(app, "playerTab-audio")
            XCTAssertEqual(app.descendants(matching: .any).matching(identifier: "playerAudioTrack").count, 1)
            app.terminate()
        }
    }

    @MainActor
    func test04FileInformationFromThePanel() throws {
        let app = open("lb.mp4")
        tap(app, "playerMore")
        tap(app, "playerFileInfo")
        XCTAssertTrue(element(app, "playerPanel").waitForNonExistence(timeout: 5))
        XCTAssertTrue(element(app, "playerInfo").waitForExistence(timeout: 5))
        shot("info")
        // On the card, two fingers do nothing.
        let fit = element(app, "playerFit").exists ? element(app, "playerFit").label : ""
        element(app, "playerInfo").pinch(withScale: 2, velocity: 2)
        sleep(1)
        XCTAssertEqual(element(app, "playerFit").label, fit)
    }

    @MainActor
    func test05PinchingOverAButton() throws {
        let app = open("lb.mp4")
        let play = element(app, "playerPlayPause")
        let said = play.label
        shot("pinch-before")
        // Both fingers on the key.
        play.pinch(withScale: 3, velocity: 3)
        XCTAssertTrue(wait(5) { self.element(app, "playerFit").label == "填满" })
        XCTAssertEqual(play.label, said, "the key under the fingers is not pressed")
        shot("pinch-after")
        // A pinch-in on the whole surface starts in opposite screen corners, which
        // iPadOS keeps for itself; over the middle button both fingers reach the page.
        play.pinch(withScale: 0.4, velocity: -2)
        XCTAssertTrue(wait(5) { self.element(app, "playerFit").label == "适应" })

        tap(app, "playerMore")
        element(app, "playerPanel").pinch(withScale: 2, velocity: 2)
        sleep(1)
        XCTAssertTrue(element(app, "playerFit-fit").isSelected, "no pinch over the panel")
        tap(app, "playerPanelClose")

        tap(app, "playerLock")
        sleep(1)
        element(app, "playerSurface").pinch(withScale: 2, velocity: 2)
        sleep(1)
        shot("pinch-locked")
        // The button stays for three seconds only.
        element(app, "playerSurface").tap()
        element(app, "playerUnlock").tap()
        XCTAssertEqual(element(app, "playerFit").label, "适应", "no pinch while locked")
    }

    @MainActor
    func test06ABrightFilm() throws {
        let app = open("bright.mkv")
        sleep(2)
        shot("bright-sideways")
        if !isPad {
            upright(app, "bright-upright")
            tap(app, "playerMore")
            tap(app, "playerFit-fill")
            tap(app, "playerPanelClose")
            upright(app, "bright-upright-fill")
        } else {
            XCUIDevice.shared.orientation = .portrait
            sleep(3)
            shot("bright-upright")
        }
    }

    /// Opens a film by its path, lying down.
    @MainActor
    private func open(_ film: String, arguments: [String] = [], settle: Bool = true) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-veloxKeepControls", "-veloxLongToasts", "-uiPrefs", "velox.finish.ui",
            "-playFile", "\(folder)/\(film)",
        ] + arguments
        XCUIDevice.shared.orientation = isPad ? .landscapeLeft : .portrait
        app.launch()
        XCTAssertTrue(element(app, "playerSurface").waitForExistence(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitForNonExistence(timeout: 30))
        if settle { sleep(1) }
        XCUIDevice.shared.orientation = .landscapeLeft
        XCTAssertTrue(element(app, "playerMore").waitForExistence(timeout: 30))
        return app
    }

    @MainActor
    private func turnCropOn(_ app: XCUIApplication) {
        tap(app, "playerMore")
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        // Not while the panel is still coming in.
        sleep(1)
        // The switch is at the end of the row.
        reach(app, "playerCropBars").coordinate(withNormalizedOffset: CGVector(dx: 0.93, dy: 0.5)).tap()
    }

    /// A shot of the phone held upright; the pad stays as it is.
    @MainActor
    private func upright(_ app: XCUIApplication, _ name: String) {
        guard !isPad else { return }
        XCUIDevice.shared.orientation = .portrait
        sleep(3)
        shot(name)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Scrolls the panel until the control can be touched.
    @MainActor
    private func reach(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        let target = element(app, identifier)
        XCTAssertTrue(target.waitForExistence(timeout: 10), identifier)
        let panel = element(app, "playerPanel")
        for _ in 0..<5 where panel.exists && !target.isHittable {
            panel.coordinate(withNormalizedOffset: CGVector(dx: 0.07, dy: 0.75))
                .press(forDuration: 0.02, thenDragTo: panel.coordinate(
                    withNormalizedOffset: CGVector(dx: 0.07, dy: 0.3)))
            sleep(1)
        }
        return target
    }

    @MainActor
    private func tap(_ app: XCUIApplication, _ identifier: String) {
        reach(app, identifier).tap()
    }

    @MainActor
    private func wait(_ timeout: TimeInterval, until condition: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        repeat {
            if condition() { return true }
            RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        } while Date() < end
        return condition()
    }

    @MainActor
    private func shot(_ name: String) {
        guard let directory = environment["VELOX_SHOTS"] else { return }
        let prefix = isPad ? "ipad" : "iphone"
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(prefix)-\(name).png")
        XCTAssertNoThrow(try XCUIScreen.main.screenshot().pngRepresentation.write(to: url))
    }
}
#endif
