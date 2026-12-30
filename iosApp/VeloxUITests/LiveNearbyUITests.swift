#if os(iOS)
import XCTest

/// The real app: a video put into Velox's folder, and servers really published
/// on the network. Simulator only, on a freshly installed app, and only when a
/// video to copy is given:
/// `TEST_RUNNER_VELOX_DEMO_VIDEO=/path/to/clip.mp4 xcodebuild test …`
final class LiveNearbyUITests: XCTestCase, NetServiceDelegate {
    private nonisolated(unsafe) var outcomes: [String: String] = [:]
    private var published: [NetService] = []
    private var copied: URL?

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = false
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .dark
    }

    @MainActor
    override func tearDown() async throws {
        published.forEach { $0.stop() }
        published = []
        if let copied { try? FileManager.default.removeItem(at: copied) }
        XCUIDevice.shared.orientation = .portrait
        XCUIDevice.shared.appearance = .light
    }

    @MainActor
    func testAVideoPutInTheFolderShowsUpPlaysAndLeaves() throws {
        let video = try demoVideo()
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
        let folder = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'source-' AND label CONTAINS 'Velox'"))
            .firstMatch
        XCTAssertTrue(folder.waitForExistence(timeout: 20))
        shoot("live-local-folders")
        folder.tap()
        let row = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'sourceRow-Demo'"))
            .firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 20))
        shoot("live-folder")

        row.tap()
        let close = app.buttons["playerClose"]
        XCTAssertTrue(close.waitForExistence(timeout: 20))
        sleep(3)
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
    func testPublishedServersAreListedAndFillTheForm() throws {
        let video = try demoVideo()
        publish("_smb._tcp.", "书房 NAS", port: 445)
        publish("_webdavs._tcp.", "Living Room", port: 8443, path: "/dav")
        publish("_webdav._tcp.", "Attic", port: 8080)
        // The simulator shares this computer's name, so its services would
        // count as this device's own.
        let app = launch("-nearbyIncludeSelf")
        try put(video)
        openFiles(app)

        for appearance in ["dark", "light"] {
            XCUIDevice.shared.appearance = appearance == "dark" ? .dark : .light
            openAddPage(app)
            XCTAssertTrue(nearby(app, "书房 NAS").waitForExistence(timeout: 20))
            XCTAssertTrue(nearby(app, "Living Room").waitForExistence(timeout: 20))
            sleep(2)
            shoot("live-nearby-" + appearance)
            // Same machine, both kinds of WebDAV: the encrypted one stands.
            XCTAssertFalse(nearby(app, "Attic").exists)
            app.terminate()
            app.launch()
            openFiles(app)
        }

        openAddPage(app)
        XCTAssertTrue(nearby(app, "书房 NAS").waitForExistence(timeout: 20))
        nearby(app, "书房 NAS").tap()
        let address = app.textFields["addAddress"]
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        let smb = try XCTUnwrap(address.value as? String)
        XCTAssertTrue(smb.hasSuffix(".local"), smb)

        app.terminate()
        app.launch()
        openFiles(app)
        openAddPage(app)
        XCTAssertTrue(nearby(app, "Living Room").waitForExistence(timeout: 20))
        nearby(app, "Living Room").tap()
        XCTAssertTrue(address.waitForExistence(timeout: 8))
        XCTAssertEqual(address.value as? String, "https://" + smb + ":8443/dav")

        XCUIDevice.shared.orientation = .landscapeLeft
        app.terminate()
        app.launch()
        openFiles(app)
        openAddPage(app)
        XCTAssertTrue(nearby(app, "书房 NAS").waitForExistence(timeout: 20))
        sleep(2)
        shoot("live-nearby-landscape")
    }

    @MainActor
    private func launch(_ arguments: String...) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-memorySecrets", "-muteForTesting",
            "-veloxKeepControls",
        ] + arguments
        app.launch()
        return app
    }

    @MainActor
    private func openFiles(_ app: XCUIApplication) {
        let tab = app.buttons["文件源"].firstMatch
        XCTAssertTrue(tab.waitForExistence(timeout: 30))
        tab.tap()
    }

    @MainActor
    private func openAddPage(_ app: XCUIApplication) {
        let add = app.buttons["sourcesAdd"]
        XCTAssertTrue(add.waitForExistence(timeout: 20))
        add.tap()
    }

    @MainActor
    private func nearby(_ app: XCUIApplication, _ name: String) -> XCUIElement {
        app.buttons["addNearby-" + name]
    }

    @MainActor
    private func publish(_ type: String, _ name: String, port: Int32, path: String? = nil) {
        let service = NetService(domain: "local.", type: type, name: name, port: port)
        if let path {
            service.setTXTRecord(NetService.data(fromTXTRecord: ["path": Data(path.utf8)]))
        }
        service.delegate = self
        service.publish()
        published.append(service)
        let deadline = Date().addingTimeInterval(10)
        while outcomes[name] == nil, Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        XCTAssertEqual(outcomes[name], "published", "the test's own service")
    }

    nonisolated func netServiceDidPublish(_ sender: NetService) {
        outcomes[sender.name] = "published"
    }

    nonisolated func netService(_ sender: NetService, didNotPublish errorDict: [String: NSNumber]) {
        outcomes[sender.name] = "\(errorDict)"
    }

    private func demoVideo() throws -> URL {
        let path = ProcessInfo.processInfo.environment["VELOX_DEMO_VIDEO"]
        try XCTSkipIf(path == nil, "no video to copy")
        return URL(fileURLWithPath: path ?? "")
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
