#if os(iOS)
import XCTest

/// The badges under the title, the file information card and the buffering
/// line. Skipped unless `VELOX_INFO` names a folder holding `hdr10.mkv` (HEVC,
/// 10 bit, six channels) and `sdr.mkv`.
final class PlayerInfoUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_INFO"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
    }

    @MainActor
    func test01BadgesOpenTheCard() throws {
        let app = open("hdr10.mkv", sideways: true, "-veloxKeepControls")
        let tags = element(app, "playerTags")
        XCTAssertTrue(tags.waitForExistence(timeout: 8))
        XCTAssertGreaterThanOrEqual(tags.frame.height, 43.5, "\(tags.frame)")
        XCTAssertTrue(tags.label.contains("打开文件信息"), tags.label)
        tags.tap()
        XCTAssertTrue(element(app, "playerInfo").waitForExistence(timeout: 5))
        for (row, part) in [("video", "HEVC"), ("resolution", "1920 × 1080"), ("fps", "24 帧/秒"),
                            ("hdr", "HDR10"), ("audio", "5.1"), ("decoder", "硬件|软件"),
                            ("file", "Matroska")] {
            let value = element(app, "playerInfo.\(row)")
            XCTAssertTrue(value.waitForExistence(timeout: 5), row)
            XCTAssertNotNil(value.label.range(of: part, options: .regularExpression), "\(row): \(value.label)")
        }
        // On a phone held sideways the middle keys make way for the card.
        let rewind = element(app, "playerRewind10")
        XCTAssertTrue(isPad ? rewind.exists : rewind.waitForNonExistence(timeout: 3))
        element(app, "playerInfoClose").tap()
        XCTAssertTrue(rewind.waitForExistence(timeout: 5))
        tags.tap()
        XCTAssertTrue(element(app, "playerInfo").waitForExistence(timeout: 5))
        // A panel and the card are never both open.
        element(app, "playerSubtitlesAudio").tap()
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        XCTAssertTrue(element(app, "playerInfo").waitForNonExistence(timeout: 3))
        element(app, "playerPanelClose").tap()
        XCTAssertTrue(tags.waitForExistence(timeout: 5))
        tags.tap()
        XCTAssertTrue(element(app, "playerInfo").waitForExistence(timeout: 5))
        element(app, "playerInfoClose").tap()
        XCTAssertTrue(element(app, "playerInfo").waitForNonExistence(timeout: 3))
    }

    @MainActor
    func test02TheCardStaysWhenTheControlsHide() throws {
        let app = open("sdr.mkv", sideways: true, "-veloxInfo")
        XCTAssertTrue(element(app, "playerInfo").waitForExistence(timeout: 8))
        XCTAssertTrue(element(app, "playerClose").waitForNonExistence(timeout: 12), "the controls hide")
        XCTAssertTrue(element(app, "playerInfo").exists)
        let range = element(app, "playerInfo.hdr")
        XCTAssertTrue(range.label.contains("SDR"), range.label)
    }

    @MainActor
    func test03TheBufferingLineLeavesTheKeysAlone() throws {
        let app = open(
            "sdr.mkv", sideways: true, "-veloxKeepControls", "-veloxFakeBuffering", "-veloxFakeNet", "320000")
        let line = element(app, "playerNetwork")
        XCTAssertTrue(line.waitForExistence(timeout: 10))
        XCTAssertEqual(line.label, "正在缓冲，网速 320 KB/s")
        let play = element(app, "playerPlayPause")
        XCTAssertLessThan(line.frame.maxY, play.frame.midY, "over the spinner")
        XCTAssertTrue(element(app, "playerRewind10").isHittable)
        XCTAssertTrue(element(app, "playerForward30").isHittable)
        if !isPad {
            XCUIDevice.shared.orientation = .portrait
            XCTAssertTrue(wait(10) { app.frame.height > app.frame.width })
            XCTAssertTrue(wait(5) { line.frame.minY > play.frame.midY }, "under the spinner")
        }
    }

    /// Screenshots of every state, held both ways.
    @MainActor
    func test04Pictures() throws {
        let many = "uhd4k,dolbyVision,dolbyAtmos,surround71,fps60"
        let few = "uhd4k,dolbyVision,dolbyAtmos"
        let states: [(String, String, [String])] = [
            ("lit", "hdr10.mkv", ["-veloxFakeBadges", few, "-veloxFakeOutput", "hdr"]),
            ("to-sdr", "hdr10.mkv", ["-veloxFakeBadges", few, "-veloxFakeOutput", "sdr"]),
            ("plain", "sdr.mkv", []),
            ("many", "hdr10.mkv", ["-veloxFakeBadges", many, "-veloxFakeOutput", "hdr"]),
            ("card", "hdr10.mkv", ["-veloxInfo"]),
            ("slow", "sdr.mkv", ["-veloxFakeBuffering", "-veloxFakeNet", "320000"]),
        ]
        for (name, film, arguments) in states {
            let app = open(film, sideways: false, arguments: ["-veloxKeepControls"] + arguments)
            // Sideways first: the page opens turned for a wide film, and only a
            // change of the device's way turns it back.
            for way in ["sideways", "upright"] {
                XCUIDevice.shared.orientation = way == "upright" ? .portrait : .landscapeLeft
                XCTAssertTrue(wait(10) { (app.frame.height > app.frame.width) == (way == "upright") })
                sleep(3)
                shot("\(way)-\(name)")
            }
            app.terminate()
        }
    }

    // MARK: Helpers

    @MainActor
    private func open(_ film: String, sideways: Bool, _ arguments: String...) -> XCUIApplication {
        open(film, sideways: sideways, arguments: arguments)
    }

    @MainActor
    private func open(_ film: String, sideways: Bool, arguments: [String]) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-uiPrefs", "velox.info.ui",
            "-playFile", "\(environment["VELOX_INFO"] ?? "")/\(film)",
        ] + arguments
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        XCTAssertTrue(element(app, "playerSurface").waitForExistence(timeout: 30))
        sleep(2)
        if sideways {
            XCUIDevice.shared.orientation = .landscapeLeft
            XCTAssertTrue(wait(10) { app.frame.width > app.frame.height })
        }
        return app
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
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
