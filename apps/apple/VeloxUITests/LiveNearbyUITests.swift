#if os(iOS)
import XCTest

/// The real app: a video put into Velox's folder, and servers found on the
/// network. Simulator only, on a freshly installed app, and only when the host
/// has prepared for it. Each value is passed as `TEST_RUNNER_…` to xcodebuild:
///
/// - `VELOX_DEMO_VIDEO`: a short video to copy into the app.
/// - `VELOX_SIGNALS`: a folder on the host. The host registers two servers with
///   `dns-sd -P`: "客厅 NAS" `_smb._tcp` 445 living-room-nas.local, and
///   "老家 WebDAV" `_webdav._tcp` 18491 old-home.local `path=/` with a WebDAV
///   server behind it. It ends the first one when `stop-nas` appears there.
/// - `VELOX_DAV_USER`, `VELOX_DAV_PASSWORD`: the account of that server.
final class LiveNearbyUITests: XCTestCase {
    private var copied: URL?

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    override func tearDown() async throws {
        if let copied { try? FileManager.default.removeItem(at: copied) }
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    func testFolderVideoShowsPlaysAndLeaves() throws {
        let video = try URL(fileURLWithPath: value("VELOX_DEMO_VIDEO"))
        let app = launch()
        XCTAssertTrue(app.staticTexts["firstRunTitle"].waitForExistence(timeout: 30))
        shoot("live-first-run")

        try put(video)
        XCTAssertTrue(app.staticTexts["firstRunTitle"].waitForNonExistence(timeout: 30))

        openFiles(app)
        // The device's folders are one row, with Velox's among them.
        let device = app.buttons["source-local"]
        XCTAssertTrue(device.waitForExistence(timeout: 20))
        sleep(2)
        shoot("live-files-home")
        device.tap()
        let folder = app.buttons
            .matching(NSPredicate(format: "identifier BEGINSWITH 'source-' AND label CONTAINS 'Velox'"))
            .firstMatch
        XCTAssertTrue(folder.waitForExistence(timeout: 20))
        sleep(1)
        shoot("live-velox-folder")
        folder.tap()
        let row = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'sourceRow-Demo'"))
            .firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        sleep(2)
        shoot("live-folder")

        row.tap()
        let close = app.buttons["playerClose"]
        XCTAssertTrue(close.waitForExistence(timeout: 20))
        let time = app.staticTexts["playerCurrentTime"].firstMatch
        XCTAssertTrue(wait(30) { time.exists && time.label.contains { "123456789".contains($0) } })
        shoot("live-playing")
        XCTAssertFalse(app.staticTexts["playerErrorTitle"].exists)
        close.tap()

        XCTAssertTrue(row.waitForExistence(timeout: 10))
        try FileManager.default.removeItem(at: XCTUnwrap(copied))
        XCTAssertTrue(row.waitForNonExistence(timeout: 30))
        sleep(2)
        shoot("live-after-delete")
    }

    @MainActor
    func testServerIsFoundAndAdded() throws {
        let video = try URL(fileURLWithPath: value("VELOX_DEMO_VIDEO"))
        let signals = try URL(fileURLWithPath: value("VELOX_SIGNALS"))
        let user = try value("VELOX_DAV_USER")
        let password = try value("VELOX_DAV_PASSWORD")
        let app = launch()
        // Without content the first-run page stands where the tabs are.
        try put(video)
        openFiles(app)
        openAddPage(app)
        let nas = nearby(app, "客厅 NAS")
        let webdav = nearby(app, "老家 WebDAV")
        XCTAssertTrue(nas.waitForExistence(timeout: 20))
        XCTAssertTrue(webdav.waitForExistence(timeout: 20))
        XCTAssertFalse(webdav.label.contains("已经加过了"))
        sleep(2)
        shoot("live-nearby-dark")

        app.terminate()
        let light = launch("light")
        openFiles(light)
        openAddPage(light)
        XCTAssertTrue(nearby(light, "客厅 NAS").waitForExistence(timeout: 20))
        XCTAssertTrue(nearby(light, "老家 WebDAV").waitForExistence(timeout: 20))
        sleep(2)
        shoot("live-nearby-light")
        light.terminate()
        app.launch()
        openFiles(app)
        openAddPage(app)
        XCTAssertTrue(webdav.waitForExistence(timeout: 20))

        webdav.tap()
        let address = app.textFields["addAddress"]
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        XCTAssertEqual(address.value as? String, "http://old-home.local:18491")
        app.textFields["addUsername"].tap()
        app.textFields["addUsername"].typeText(user + "\n")
        app.secureTextFields["addPassword"].typeText(password)
        shoot("live-form")
        app.buttons["addConnect"].tap()
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(start.waitForExistence(timeout: 30))
        declineSavingThePassword(app)
        if !start.isEnabled {
            app.descendants(matching: .any)
                .matching(NSPredicate(format: "identifier BEGINSWITH 'addFolder-'"))
                .firstMatch.tap()
        }
        shoot("live-folders")
        start.tap()
        XCTAssertTrue(start.waitForNonExistence(timeout: 30))
        sleep(3)
        shoot("live-added")

        backToSources(app)
        openAddPage(app)
        XCTAssertTrue(webdav.waitForExistence(timeout: 20))
        XCTAssertTrue(wait(10) { webdav.label.contains("已经加过了") }, webdav.label)
        XCTAssertTrue(nas.waitForExistence(timeout: 20))
        XCTAssertFalse(nas.label.contains("已经加过了"))
        sleep(1)
        shoot("live-nearby-added")

        try Data().write(to: signals.appending(path: "stop-nas"))
        XCTAssertTrue(nas.waitForNonExistence(timeout: 30))
        XCTAssertTrue(webdav.exists)
        shoot("live-nearby-gone")
    }

    @MainActor
    func testServersInLandscape() throws {
        let video = try URL(fileURLWithPath: value("VELOX_DEMO_VIDEO"))
        _ = try value("VELOX_SIGNALS")
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch()
        try put(video)
        openFiles(app)
        openAddPage(app)
        XCTAssertTrue(nearby(app, "客厅 NAS").waitForExistence(timeout: 20))
        XCTAssertTrue(nearby(app, "老家 WebDAV").waitForExistence(timeout: 20))
        sleep(2)
        shoot("live-nearby-landscape")
    }

    @MainActor
    private func launch(_ appearance: String = "dark") -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-memorySecrets", "-muteForTesting",
            "-veloxKeepControls", "-flatGlass", "-appearance", appearance,
        ]
        app.launch()
        return app
    }

    @MainActor
    private func openFiles(_ app: XCUIApplication) {
        // A tab on the iPhone, a row of the sidebar on the iPad.
        let entry = UIDevice.current.userInterfaceIdiom == .pad
            ? app.cells.staticTexts["文件源"].firstMatch : app.buttons["文件源"].firstMatch
        XCTAssertTrue(entry.waitForExistence(timeout: 30))
        entry.tap()
    }

    @MainActor
    private func openAddPage(_ app: XCUIApplication) {
        let add = app.buttons["sourcesAdd"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
    }

    /// Adding leaves the app on the new source; go up to the list of sources.
    @MainActor
    private func backToSources(_ app: XCUIApplication) {
        let add = app.buttons["sourcesAdd"]
        for _ in 1...4 where !(add.exists && add.isHittable) {
            let back = app.buttons["sourceBack"].firstMatch
            if back.exists && back.isHittable {
                back.tap()
            } else {
                openFiles(app)
            }
            sleep(1)
        }
    }

    @MainActor
    private func nearby(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons["addNearby-" + name]
    }

    @MainActor
    private func declineSavingThePassword(_ app: XCUIApplication) {
        let inApp = app.buttons["Not Now"]
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Not Now"]
        guard wait(10, { inApp.exists || system.exists }) else { return }
        sleep(1)
        let start = app.buttons["addStartScan"]
        XCTAssertTrue(wait(30) {
            if start.isHittable { return true }
            for button in [inApp, system] where button.exists && button.isHittable {
                button.tap()
                sleep(1)
                break
            }
            return false
        }, "the offer to save the password can be declined")
    }

    @MainActor
    private func wait(_ timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        repeat {
            if condition() { return true }
            usleep(300_000)
        } while Date() < deadline
        return false
    }

    private func value(_ name: String) throws -> String {
        let value = ProcessInfo.processInfo.environment[name]
        try XCTSkipIf(value == nil, "\(name) is not set")
        return value ?? ""
    }

    /// Copies the video into the app's Documents, as the Files app would.
    private func put(_ video: URL) throws {
        let data = try XCTUnwrap(ProcessInfo.processInfo.environment["SIMULATOR_SHARED_RESOURCES_DIRECTORY"])
        let containers = URL(fileURLWithPath: data).appending(path: "Containers/Data/Application")
        let app = try XCTUnwrap(
            FileManager.default.contentsOfDirectory(at: containers, includingPropertiesForKeys: nil)
                .first { container in
                    let file = container.appending(path: ".com.apple.mobile_container_manager.metadata.plist")
                    let metadata = NSDictionary(contentsOf: file)
                    return metadata?["MCMMetadataIdentifier"] as? String == "io.github.veloxmediastudio.velox"
                })
        let target = app.appending(path: "Documents/Demo Clip.\(video.pathExtension)")
        try? FileManager.default.removeItem(at: target)
        try FileManager.default.copyItem(at: video, to: target)
        copied = target
    }

    @MainActor
    private func shoot(_ name: String) {
        let shot = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
#endif
