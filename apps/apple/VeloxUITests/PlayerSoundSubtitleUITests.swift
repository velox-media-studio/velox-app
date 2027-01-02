#if os(iOS)
import XCTest

/// The sound and subtitle panels, and subtitles giving way to the controls, on
/// two films. Skipped unless `VELOX_SOUND` names a folder that holds `talk.mkv` and `styled.mkv`.
final class PlayerSoundSubtitleUITests: XCTestCase {
    private var environment: [String: String] { ProcessInfo.processInfo.environment }
    private var isPad: Bool { environment["VELOX_DEVICE"] == "ipad" }

    @MainActor
    override func setUp() async throws {
        try XCTSkipIf(environment["VELOX_SOUND"] == nil)
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func test01SoundIsSetAndStays() throws {
        var app = open("talk.mkv", keep: false)
        openPanel(app, "audio")
        let night = reach(app, "playerNightMode")
        XCTAssertEqual(night.value as? String, "0")
        flip(night)
        XCTAssertTrue(wait(5) { self.element(app, "playerNightMode").value as? String == "1" })
        tap(app, "playerEq-bass")
        XCTAssertTrue(element(app, "playerEq-bass").isSelected)
        XCTAssertFalse(element(app, "playerEq-flat").isSelected)

        let band = reach(app, "playerEqBand-1000")
        XCTAssertEqual(band.label, "1000 赫兹")
        XCTAssertEqual(band.value as? String, "0 分贝")
        let place = band.frame
        band.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: band.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.15)))
        sleep(1)
        XCTAssertEqual(element(app, "playerEqBand-1000").frame.minY, place.minY, accuracy: 1, "the panel stayed")
        let dragged = element(app, "playerEqBand-1000").value as? String
        XCTAssertTrue(dragged?.hasPrefix("加 ") == true, dragged ?? "")
        XCTAssertFalse(element(app, "playerEq-bass").isSelected)
        shot("sound-changed")

        app.terminate()
        app = open("talk.mkv", keep: true)
        openPanel(app, "audio")
        XCTAssertEqual(reach(app, "playerNightMode").value as? String, "1")
        XCTAssertEqual(reach(app, "playerEqBand-1000").value as? String, dragged)
        tap(app, "playerEq-flat")
        XCTAssertEqual(element(app, "playerEqBand-1000").value as? String, "0 分贝")
        flip(reach(app, "playerNightMode"))
    }

    @MainActor
    func test02SubtitlesAreStyledAndSteppedThrough() throws {
        var app = open("talk.mkv", keep: false)
        pause(app)
        openPanel(app, "subtitles")
        XCTAssertEqual(reach(app, "playerSubtitleSize").value as? String, "100%")
        drag(app, "playerSubtitleSize", to: 0.9)
        let size = element(app, "playerSubtitleSize").value as? String
        XCTAssertNotEqual(size, "100%")
        tap(app, "playerSubtitleColor-FFE14D")
        XCTAssertTrue(element(app, "playerSubtitleColor-FFE14D").isSelected)
        XCTAssertEqual(element(app, "playerSubtitleColor-FFE14D").label, "黄色")
        tap(app, "playerSubtitleBacking-translucent")
        XCTAssertTrue(element(app, "playerSubtitleOutline").isEnabled)
        let before = element(app, "playerCurrentTime").label
        tap(app, "playerLineNext")
        XCTAssertTrue(wait(5) { self.element(app, "playerCurrentTime").label != before }, before)
        shot("subtitles-changed")
        tap(app, "playerSubtitleOff")
        XCTAssertFalse(reach(app, "playerLineNext").isEnabled)

        app.terminate()
        app = open("talk.mkv", keep: true)
        openPanel(app, "subtitles")
        XCTAssertEqual(reach(app, "playerSubtitleSize").value as? String, size)
        XCTAssertTrue(reach(app, "playerSubtitleColor-FFE14D").isSelected)
    }

    @MainActor
    func test03AStyledTrackKeepsItsLook() throws {
        let app = open("styled.mkv", keep: false)
        openPanel(app, "subtitles")
        XCTAssertFalse(reach(app, "playerSubtitleColor-FFE14D").isEnabled)
        XCTAssertFalse(element(app, "playerSubtitleOutline").isEnabled)
        XCTAssertTrue(element(app, "playerSubtitleSize").isEnabled)
        XCTAssertTrue(element(app, "playerSubtitlePosition").isEnabled)
        XCTAssertEqual(reach(app, "playerSubtitleNote").label, "这条字幕自带样式，这里只能调大小和位置。")
        shot("subtitles-styled")
    }

    @MainActor
    func test04SubtitlesGiveWayToTheControls() throws {
        let app = open("talk.mkv", keep: false, keepControls: false)
        pause(app)
        openPanel(app, "subtitles")
        tap(app, "playerSubtitleColor-FFE14D")
        tap(app, "playerPanelClose")
        // The pad lies down, as the phone does after opening.
        let wanted = isPad ? 136.0 : 122
        XCTAssertTrue(element(app, "playerProgress").waitForExistence(timeout: 5))
        sleep(2)
        let (up, dimmed) = try subtitle(app, "lift-shown")
        tapPicture(app)
        XCTAssertTrue(element(app, "playerProgress").waitForNonExistence(timeout: 5))
        sleep(2)
        let (down, bright) = try subtitle(app, "lift-hidden")
        print("LIFT landscape: hidden \(down), shown \(up), wanted \(wanted), red \(bright) to \(dimmed)")
        XCTAssertGreaterThanOrEqual(dimmed, bright * 0.8)
        XCTAssertGreaterThanOrEqual(up, wanted)
        // The player places them in steps of 1% of the picture's height.
        let step = min(app.frame.height, app.frame.width * 9 / 16) / 100
        // The app counts the smallest margin under text (`SubtitleLift.marginLines`,
        // the Latin font at large sizes), so at the usual size the text ends a
        // little higher: 129 measured on an iPhone, 393 points high, for 122.
        XCTAssertLessThanOrEqual(up, wanted + step + 4)
        XCTAssertGreaterThanOrEqual(up - down, 20)

        guard !isPad else { return }
        // Held upright and filling the screen, over the lower controls.
        tapPicture(app)
        XCUIDevice.shared.orientation = .portrait
        sleep(3)
        tap(app, "playerMore")
        tap(app, "playerTab-picture")
        tap(app, "playerFit-fill")
        tap(app, "playerPanelClose")
        let title = element(app, "playerTitle")
        XCTAssertTrue(title.waitForExistence(timeout: 5))
        sleep(2)
        let room = app.frame.height - title.frame.minY
        let (upright, uprightDimmed) = try subtitle(app, "lift-upright-shown")
        tapPicture(app)
        XCTAssertTrue(title.waitForNonExistence(timeout: 5))
        sleep(2)
        let (plain, uprightBright) = try subtitle(app, "lift-upright-hidden")
        print("LIFT upright: hidden \(plain), shown \(upright), title top \(room), red \(uprightBright) to \(uprightDimmed)")
        XCTAssertGreaterThanOrEqual(uprightDimmed, uprightBright * 0.8)
        XCTAssertGreaterThanOrEqual(upright, room + 4)
        XCTAssertLessThan(plain, upright - 30)
    }

    @MainActor
    func test05Screens() throws {
        let app = open("talk.mkv", keep: false)
        pause(app)
        for (tab, name) in [("audio", "sound"), ("subtitles", "subtitles")] {
            openPanel(app, tab)
            sleep(1)
            shot("\(name)-landscape")
            XCUIDevice.shared.orientation = .portrait
            sleep(3)
            shot("\(name)-upright")
            XCUIDevice.shared.orientation = .landscapeLeft
            sleep(3)
            swipePanel(app, up: true)
            swipePanel(app, up: true)
            shot("\(name)-landscape-end")
            tap(app, "playerPanelClose")
        }
    }

    /// The shade on a bright picture, to look at.
    @MainActor
    func test06ShadeOnABrightPicture() throws {
        let app = open("bright.mkv", keep: false)
        pause(app)
        shot("shade-sideways")
        guard !isPad else { return }
        XCUIDevice.shared.orientation = .portrait
        sleep(3)
        tap(app, "playerMore")
        tap(app, "playerTab-picture")
        tap(app, "playerFit-fill")
        tap(app, "playerPanelClose")
        sleep(2)
        shot("shade-upright-fill")
    }

    /// Opens one of the test films by its path, lying down.
    @MainActor
    private func open(_ film: String, keep: Bool, keepControls: Bool = true) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN",
            "-memorySecrets", "-muteForTesting", "-appearance", "dark", "-uiPrefs", "velox.sound.ui",
            "-playFile", "\(environment["VELOX_SOUND"] ?? "")/\(film)",
        ] + (keepControls ? ["-veloxKeepControls"] : []) + (keep ? ["-uiKeepPrefs"] : [])
        XCUIDevice.shared.orientation = .portrait
        app.launch()
        XCTAssertTrue(element(app, "playerSurface").waitForExistence(timeout: 30))
        XCTAssertTrue(element(app, "playerLoading").waitForNonExistence(timeout: 30))
        sleep(1)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(2)
        if !element(app, "playerProgress").exists { tapPicture(app) }
        XCTAssertTrue(element(app, "playerMore").waitForExistence(timeout: 30))
        return app
    }

    @MainActor
    private func pause(_ app: XCUIApplication) {
        element(app, "playerPlayPause").tap()
        sleep(1)
    }

    /// A tap clear of the keys in the middle and of the bars.
    @MainActor
    private func tapPicture(_ app: XCUIApplication) {
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.2, dy: 0.3)).tap()
        sleep(1)
    }

    @MainActor
    private func openPanel(_ app: XCUIApplication, _ tab: String) {
        tap(app, "playerMore")
        XCTAssertTrue(element(app, "playerPanel").waitForExistence(timeout: 5))
        tap(app, "playerTab-\(tab)")
    }

    @MainActor
    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Scrolls the panel until the control can be touched.
    @MainActor
    private func reach(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        let target = element(app, identifier)
        XCTAssertTrue(target.waitForExistence(timeout: 5), identifier)
        for up in [true, true, true, true, false, false, false, false] where !target.isHittable {
            swipePanel(app, up: up)
        }
        return target
    }

    @MainActor
    private func tap(_ app: XCUIApplication, _ identifier: String) {
        reach(app, identifier).tap()
    }

    /// The switch is at the end of its row.
    @MainActor
    private func flip(_ toggle: XCUIElement) {
        toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
    }

    @MainActor
    private func drag(_ app: XCUIApplication, _ identifier: String, to share: Double) {
        let slider = reach(app, identifier)
        slider.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.5))
            .press(forDuration: 0.05, thenDragTo: slider.coordinate(
                withNormalizedOffset: CGVector(dx: share, dy: 0.5)))
    }

    /// By the left edge, clear of the sliders.
    @MainActor
    private func swipePanel(_ app: XCUIApplication, up: Bool) {
        let panel = element(app, "playerPanel")
        guard panel.exists else { return }
        panel.coordinate(withNormalizedOffset: CGVector(dx: 0.03, dy: up ? 0.75 : 0.35))
            .press(forDuration: 0.02, thenDragTo: panel.coordinate(
                withNormalizedOffset: CGVector(dx: 0.03, dy: up ? 0.3 : 0.8)))
        sleep(1)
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

    /// Points from the bottom of the screen to the lowest of the yellow text.
    @MainActor
    private func subtitle(_ app: XCUIApplication, _ name: String) throws -> (foot: Double, red: Double) {
        shot(name)
        let image = XCUIScreen.main.screenshot().image
        // Drawn upright, as the page is seen.
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let size = image.size
        let flat = UIGraphicsImageRenderer(size: size, format: format).image { _ in image.draw(at: .zero) }
        let picture = try XCTUnwrap(flat.cgImage)
        let width = picture.width, height = picture.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let context = try XCTUnwrap(CGContext(
            data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.draw(picture, in: CGRect(x: 0, y: 0, width: width, height: height))
        var foot: Int?
        var reds: [Int] = []
        for y in stride(from: height - 1, through: 0, by: -1) {
            if let foot, foot - y > 30 { break }
            var yellow: [Int] = []
            for x in 0..<width {
                let at = (y * width + x) * 4
                // By proportion: the controls dim the picture. The bar's warm
                // white has too much blue to count.
                let red = Int(pixels[at]), green = Int(pixels[at + 1]), blue = Int(pixels[at + 2])
                if red > 110, green > 110, blue * 2 < red, abs(red - green) < 60 { yellow.append(red) }
            }
            guard yellow.count > 1 else { continue }
            foot = foot ?? y
            reds += yellow
        }
        guard let foot else {
            XCTFail("no yellow subtitle on screen: \(name)")
            return (0, 0)
        }
        // The full colour of the letters, not their soft edges.
        return (Double(height - 1 - foot), Double(reds.sorted()[reds.count * 9 / 10]))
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
