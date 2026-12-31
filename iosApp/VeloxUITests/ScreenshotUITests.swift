#if os(iOS) // UIKit and device rotation; the Mac build leaves these out.
import XCTest

final class ScreenshotUITests: XCTestCase {
    @MainActor
    private func shoot(_ name: String, arguments: [String], orientation: UIDeviceOrientation? = nil, after: ((XCUIApplication) -> Void)? = nil) {
        XCUIDevice.shared.orientation = orientation ?? .portrait
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans", "-flatGlass"] + arguments
        app.launch()
        sleep(2)
        if let after {
            after(app)
            sleep(1)
        }
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        app.terminate()
    }

    /// Settings and the first-run page on an iPad, both ways up.
    @MainActor
    func testSettingsPadScreenshots() throws {
        try XCTSkipUnless(UIDevice.current.userInterfaceIdiom == .pad)
        let settings = ["-uiPage", "settings", "-uiCase", "settings"]
        let empty = ["-uiPage", "library", "-uiCase", "nosources"]
        // The sidebar lies over a portrait window until something else is tapped.
        let closeSidebar: (XCUIApplication) -> Void = { app in
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.95)).tap()
        }
        for theme in ["dark", "light"] {
            let look = ["-uiAppearance", theme]
            shoot("pad-sources-\(theme)", arguments: settings + look, orientation: .landscapeLeft)
            shoot("pad-source-\(theme)", arguments: settings + ["-uiSettings", "source:10"] + look,
                  orientation: .landscapeLeft)
            shoot("pad-empty-\(theme)", arguments: empty + look, orientation: .landscapeLeft)
            shoot("port-empty-\(theme)", arguments: empty + look, after: closeSidebar)
            shoot("port-source-\(theme)", arguments: settings + ["-uiSettings", "source:10"] + look,
                  after: closeSidebar)
        }
    }

    @MainActor
    func testMobileScreenshots() {
        for theme in ["dark", "light"] {
            shoot("detail-phone-\(theme)", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", theme])
            shoot("series-phone-\(theme)", arguments: ["-uiPage", "series", "-uiCase", "default", "-uiAppearance", theme])
        }
        shoot("quality-phone-dark", arguments: ["-uiPage", "quality", "-uiCase", "default", "-uiAppearance", "dark"])

        shoot("case-long-title", arguments: ["-uiPage", "detail", "-uiCase", "longTitle", "-uiAppearance", "dark"])
        shoot("case-english-long-title", arguments: ["-uiPage", "detail", "-uiCase", "englishLongTitle", "-uiAppearance", "dark"])
        shoot("case-color-title", arguments: ["-uiPage", "detail", "-uiCase", "colorTitle", "-uiAppearance", "dark"])
        shoot("case-max-text", arguments: ["-uiPage", "detail", "-uiCase", "unwatched", "-uiAppearance", "dark", "-uiSize", "accessibility5"])
        shoot("case-sixty-episodes-open", arguments: ["-uiPage", "series", "-uiCase", "sixtyEpisodes", "-uiAppearance", "dark"])
        shoot("case-sixty-episodes-scrolled", arguments: ["-uiPage", "series", "-uiCase", "sixtyEpisodes", "-uiAppearance", "dark"]) { app in
            app.scrollViews.firstMatch.swipeUp()
            app.scrollViews.firstMatch.swipeUp()
        }
        shoot("case-twelve-seasons", arguments: ["-uiPage", "series", "-uiCase", "twelveSeasons", "-uiAppearance", "dark"])
        shoot("case-no-backdrop-has-poster", arguments: ["-uiPage", "detail", "-uiCase", "noBackdrop", "-uiAppearance", "dark"])
        shoot("case-no-backdrop-no-poster", arguments: ["-uiPage", "detail", "-uiCase", "noArtwork", "-uiAppearance", "dark"])
        shoot("case-mixed-offline", arguments: ["-uiPage", "detail", "-uiCase", "mixedOffline", "-uiAppearance", "dark"]) { app in
            app.scrollViews.firstMatch.swipeUp()
        }
        shoot("case-show-offline", arguments: ["-uiPage", "series", "-uiCase", "showOffline", "-uiAppearance", "dark"])
        shoot("case-all-watched", arguments: ["-uiPage", "series", "-uiCase", "allWatched", "-uiAppearance", "dark"])
        shoot("case-original-only", arguments: ["-uiPage", "detail", "-uiCase", "originalOnly", "-uiAppearance", "dark"])
        shoot("case-phone-light-scrolled", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "light"]) { app in
            app.scrollViews.firstMatch.swipeUp()
        }
        shoot("case-file-info", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"]) { app in
            app.buttons["moreButton"].tap()
            app.buttons["文件信息"].firstMatch.tap()
        }
        shoot("case-one-season", arguments: ["-uiPage", "series", "-uiCase", "singleSeason", "-uiAppearance", "dark"])
        shoot("case-specials", arguments: ["-uiPage", "series", "-uiCase", "specials", "-uiAppearance", "dark"])
        shoot("case-rewatch", arguments: ["-uiPage", "detail", "-uiCase", "rewatch", "-uiAppearance", "dark"])
        shoot("case-duplicate-cast", arguments: ["-uiPage", "detail", "-uiCase", "duplicateCast", "-uiAppearance", "dark"]) { app in
            app.scrollViews.firstMatch.swipeUp()
        }
    }

    @MainActor
    func testPadScreenshots() {
        for theme in ["dark", "light"] {
            shoot("detail-pad-\(theme)", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", theme], orientation: .landscapeLeft)
            shoot("series-pad-\(theme)", arguments: ["-uiPage", "series", "-uiCase", "default", "-uiAppearance", theme], orientation: .landscapeLeft)
            shoot("detail-port-\(theme)", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", theme], orientation: .portrait)
            shoot("series-port-\(theme)", arguments: ["-uiPage", "series", "-uiCase", "default", "-uiAppearance", theme], orientation: .portrait)
        }
        shoot("quality-pad-dark", arguments: ["-uiPage", "quality", "-uiCase", "default", "-uiAppearance", "dark"], orientation: .landscapeLeft)
        shoot("case-series-light-pad-scrolled", arguments: ["-uiPage", "series", "-uiCase", "default", "-uiAppearance", "light"], orientation: .landscapeLeft) { app in
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.78, dy: 0.82))
            let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.78, dy: 0.25))
            start.press(forDuration: 0.05, thenDragTo: end)
        }
    }

    @MainActor
    func testIOS18PhoneScreenshots() {
        shoot("ios18-detail-phone-light", arguments: ["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "light"])
    }

    @MainActor
    func testIOS18PadScreenshots() {
        shoot("ios18-series-pad-landscape", arguments: ["-uiPage", "series", "-uiCase", "default", "-uiAppearance", "dark"], orientation: .landscapeLeft)
    }
}
#endif
