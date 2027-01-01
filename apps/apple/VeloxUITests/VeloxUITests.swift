#if os(iOS) // UIKit and device rotation; the Mac build leaves these out.
import XCTest
import UIKit

final class VeloxUITests: XCTestCase {
    @MainActor
    override func setUp() async throws {
        // Other test classes rotate the device and leave it that way.
        XCUIDevice.shared.orientation = .portrait
    }

    @MainActor
    private func launch(_ arguments: [String]) -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchArguments = ["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans"] + arguments
        app.launch()
        return app
    }

    @MainActor
    private func isPad() -> Bool {
        UIDevice.current.userInterfaceIdiom == .pad
    }

    @MainActor
    func testPadLandscapeHidesAndRestoresSidebar() throws {
        guard isPad() else { throw XCTSkip("iPad only") }
        XCUIDevice.shared.orientation = .landscapeLeft
        let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"])
        XCTAssertTrue(app.buttons["playButton"].waitForExistence(timeout: 8))
        let sidebarItem = app.buttons["文件源"].firstMatch
        XCTAssertFalse(sidebarItem.exists, "Sidebar should be hidden on detail screen")
        XCTAssertTrue(app.navigationBars.buttons.firstMatch.exists)
        app.navigationBars.buttons.firstMatch.tap()
        XCTAssertTrue(sidebarItem.waitForExistence(timeout: 8), "Sidebar should be restored after leaving detail")
        XCTAssertTrue(app.buttons["媒体库"].firstMatch.exists || app.staticTexts["libraryTitle"].exists)
    }

    @MainActor
    private func waitForDisappearance(_ element: XCUIElement, timeout: TimeInterval = 4) -> Bool {
        let expectation = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"),
            object: element
        )
        return XCTWaiter().wait(for: [expectation], timeout: timeout) == .completed
    }

    @MainActor
    func testPlayerErrorDetailsExpandAndCopy() throws {
        let cases = [
            (language: "zh-Hans", summary: "找不到这个文件", details: "详细信息", copy: "复制", copied: "已复制"),
            (language: "en", summary: "This file can't be found", details: "Details", copy: "Copy", copied: "Copied"),
        ]
        for text in cases {
            continueAfterFailure = false
            let app = XCUIApplication()
            app.launchArguments = [
                "-AppleLanguages", "(\(text.language))", "-uiLang", text.language,
                "-playFile", "/missing/velox-missing.mp4",
            ]
            app.launch()
            let summary = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", text.summary)).firstMatch
            XCTAssertTrue(summary.waitForExistence(timeout: 10), "\(text.language): missing summary")
            // Past the time the controls would have hidden: the way out stays up
            // and clear of the screen's edges, and nothing covers Retry.
            sleep(4)
            let close = app.buttons["playerClose"]
            XCTAssertTrue(close.isHittable, "\(text.language): no way out")
            // The phone lies down for the player. The island and the corners are
            // then at the sides, and no status bar is above.
            if !isPad() {
                let window = app.windows.firstMatch.frame
                if window.width > window.height {
                    XCTAssertGreaterThanOrEqual(close.frame.minX, 44, "close button is beside the island")
                    XCTAssertLessThanOrEqual(close.frame.maxX, window.width - 44, "close button is beside the island")
                    XCTAssertGreaterThanOrEqual(close.frame.minY, 8, "close button is on the top edge")
                } else {
                    XCTAssertGreaterThanOrEqual(close.frame.minY, 40, "close button is under the status bar")
                }
            }
            XCTAssertTrue(app.buttons["playerRetry"].isHittable)
            XCTAssertFalse(app.buttons["playerPlayPause"].exists)
            let detail = app.staticTexts["File not found."]
            XCTAssertFalse(detail.exists, "\(text.language): details should start collapsed")
            app.buttons[text.details].firstMatch.tap()
            XCTAssertTrue(detail.waitForExistence(timeout: 5), "\(text.language): details did not expand")
            app.buttons[text.copy].firstMatch.tap()
            XCTAssertTrue(app.buttons[text.copied].firstMatch.waitForExistence(timeout: 5), "\(text.language): not copied")
            app.terminate()
        }
    }

    @MainActor
    func testEdgeSwipeBack() throws {
        let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"])
        let play = app.buttons["playButton"]
        XCTAssertTrue(play.waitForExistence(timeout: 8))
        XCTAssertTrue(play.isHittable)
        // Let the push transition settle before driving the edge gesture.
        _ = app.staticTexts["detailTitle"].waitForExistence(timeout: 5)
        let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.01, dy: 0.5))
        let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5))
        start.press(forDuration: 0.08, thenDragTo: end)
        XCTAssertTrue(app.staticTexts["libraryTitle"].waitForExistence(timeout: 8))
    }

    @MainActor
    func testQualityMenuDismissesOutsideAndOnSelection() throws {
        let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"])
        let quality = app.buttons["qualityButton"]
        XCTAssertTrue(quality.waitForExistence(timeout: 8))
        XCTAssertTrue(quality.isHittable)
        quality.tap()
        let option = app.buttons["qualityOption-1080p"]
        XCTAssertTrue(option.waitForExistence(timeout: 5))
        XCTAssertTrue(option.isHittable)
        let window = app.windows.firstMatch.frame
        let menu = app.descendants(matching: .any)["qualityMenu"].frame
        var point = CGPoint(x: window.width * 0.9, y: window.height * 0.5)
        if menu.contains(point) {
            point = CGPoint(x: window.width * 0.1, y: window.height * 0.5)
        }
        app.coordinate(withNormalizedOffset: CGVector(dx: point.x / window.width, dy: point.y / window.height)).tap()
        XCTAssertTrue(waitForDisappearance(option), "Tapping outside should close quality menu")

        quality.tap()
        XCTAssertTrue(option.waitForExistence(timeout: 5))
        XCTAssertTrue(option.isHittable)
        option.tap()
        XCTAssertTrue(waitForDisappearance(option), "Selecting quality should close menu")
    }

    @MainActor
    func testVersionSwitchChangesPlayTime() throws {
        let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"])
        let play = app.buttons["playButton"]
        XCTAssertTrue(play.waitForExistence(timeout: 5))
        XCTAssertTrue((play.value as? String ?? "").contains("1:12:40"))
        app.buttons["versionRow-1002"].tap()
        XCTAssertTrue((play.value as? String ?? "").contains("20:00"), "Expected selected version resume position, got \(play.value ?? "")")
    }

    @MainActor
    func testMarkWatchedAndUndo() throws {
        let app = launch(["-uiPage", "detail", "-uiCase", "unwatched", "-uiAppearance", "dark"])
        XCTAssertTrue(app.buttons["playButton"].waitForExistence(timeout: 5))
        let mark = app.buttons["markWatchedButton"]
        mark.tap()
        XCTAssertTrue(app.buttons["playButton"].waitForExistence(timeout: 3))
        XCTAssertTrue((app.buttons["playButton"].value as? String ?? "").contains("重播"))
        XCTAssertTrue(mark.label.contains("标为没看过"))
        mark.tap()
        XCTAssertTrue((app.buttons["playButton"].value as? String ?? "").contains("播放"))
        XCTAssertTrue(mark.label.contains("标为看过"))
    }

    @MainActor
    func testPhoneScrollThenChangeSeason() throws {
        guard !isPad() else { throw XCTSkip("iPhone only") }
        let app = launch(["-uiPage", "series", "-uiCase", "default", "-uiAppearance", "dark"])
        XCTAssertTrue(app.staticTexts["第七个信号"].firstMatch.waitForExistence(timeout: 5))
        let scroll = app.scrollViews.firstMatch
        scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).press(forDuration: 0.05, thenDragTo: scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)))
        scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).press(forDuration: 0.05, thenDragTo: scroll.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)))
        XCTAssertTrue(app.buttons["navSeasonMenu"].waitForExistence(timeout: 3), "Season menu should appear in navigation bar after scrolling past picker")
        app.buttons["navSeasonMenu"].tap()
        app.buttons["第 2 季"].firstMatch.tap()
        // The label follows the menu closing, which takes a moment on a busy machine.
        let switched = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "label CONTAINS %@", "第 2 季"),
            object: app.buttons["navSeasonMenu"]
        )
        wait(for: [switched], timeout: 5)
    }

    @MainActor
    func testPosterOnlyAndOfflineRules() throws {
        guard !isPad() else { throw XCTSkip("iPhone only") }
        // Poster-only layout: 176x264 centered at the top, title below.
        var app = launch(["-uiPage", "detail", "-uiCase", "noBackdrop", "-uiAppearance", "dark"])
        let poster = app.descendants(matching: .any).matching(identifier: "posterCard").firstMatch
        XCTAssertTrue(poster.waitForExistence(timeout: 6))
        XCTAssertEqual(poster.frame.width, 176, accuracy: 1.5)
        XCTAssertEqual(poster.frame.height, 264, accuracy: 1.5)
        let window = app.windows.firstMatch.frame
        XCTAssertEqual(poster.frame.midX, window.midX, accuracy: 1.5)
        let title = app.descendants(matching: .any).matching(identifier: "detailTitle").firstMatch
        XCTAssertTrue(title.waitForExistence(timeout: 3))
        XCTAssertGreaterThanOrEqual(title.frame.minY, poster.frame.maxY)
        app.terminate()

        // One offline version: cloud row is tappable and shows a toast.
        app = launch(["-uiPage", "detail", "-uiCase", "mixedOffline", "-uiAppearance", "dark"])
        let offlineRow = app.buttons["versionRow-1002"]
        XCTAssertTrue(offlineRow.waitForExistence(timeout: 6))
        offlineRow.tap()
        XCTAssertTrue(app.staticTexts["离线，暂时放不了"].waitForExistence(timeout: 3))
        app.terminate()

        // All movie versions offline: reconnect button, offline note, no from-start, watched still works.
        app = launch(["-uiPage", "detail", "-uiCase", "sourceOffline", "-uiAppearance", "dark"])
        let play = app.buttons["playButton"]
        XCTAssertTrue(play.waitForExistence(timeout: 6))
        XCTAssertTrue((play.value as? String ?? "").contains("重新连接"))
        XCTAssertTrue(app.descendants(matching: .any)["offlineNote"].exists)
        XCTAssertFalse(app.buttons["playFromStartButton"].exists)
        XCTAssertTrue(app.buttons["markWatchedButton"].exists)
        app.terminate()

        // All series episodes offline: reconnect button and episode tap toast; text stays unfaded.
        app = launch(["-uiPage", "series", "-uiCase", "showOffline", "-uiAppearance", "dark"])
        let seriesPlay = app.buttons["seriesPlayButton"]
        XCTAssertTrue(seriesPlay.waitForExistence(timeout: 6))
        XCTAssertTrue((seriesPlay.value as? String ?? "").contains("重新连接"))
        XCTAssertTrue(app.descendants(matching: .any)["offlineNote"].exists)
        let row = app.buttons["episodeRow-102001"]
        XCTAssertTrue(row.waitForExistence(timeout: 4))
        row.tap()
        XCTAssertTrue(app.staticTexts["离线，暂时放不了"].waitForExistence(timeout: 3))
        app.terminate()
    }

    @MainActor
    func testFileInfoAndQualityFollowPageTheme() throws {
        guard !isPad() else { throw XCTSkip("iPhone only") }
        for theme in ["dark", "light"] {
            let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", theme])
            XCTAssertTrue(app.buttons["moreButton"].waitForExistence(timeout: 6))
            app.buttons["moreButton"].tap()
            app.buttons["文件信息"].firstMatch.tap()
            let sheet = app.descendants(matching: .any)["fileInfoSheet"]
            XCTAssertTrue(sheet.waitForExistence(timeout: 4))
            let window = app.windows.firstMatch.frame
            let pixels = ScreenPixels(image: XCUIScreen.main.screenshot().image, screenWidth: window.width)!
            let rect = CGRect(x: window.width * 0.15, y: window.height * 0.55, width: window.width * 0.7, height: window.height * 0.28)
            let lum = pixels.averageLuminance(in: rect)
            if theme == "dark" {
                XCTAssertLessThan(lum, 0.25, "file info sheet should be dark")
            } else {
                XCTAssertGreaterThan(lum, 0.55, "file info sheet should be light")
            }
            app.terminate()

            let qualityApp = launch(["-uiPage", "quality", "-uiCase", "default", "-uiAppearance", theme])
            let menu = qualityApp.descendants(matching: .any)["qualityMenu"]
            XCTAssertTrue(menu.waitForExistence(timeout: 6))
            let frame = menu.frame
            let screen = qualityApp.windows.firstMatch.frame
            let menuPixels = ScreenPixels(image: XCUIScreen.main.screenshot().image, screenWidth: screen.width)!
            let menuLum = menuPixels.averageLuminance(in: frame.insetBy(dx: 8, dy: 8))
            if theme == "dark" {
                XCTAssertLessThan(menuLum, 0.35, "quality menu should be dark")
            } else {
                XCTAssertGreaterThan(menuLum, 0.55, "quality menu should be light")
            }
            qualityApp.terminate()
        }
    }

    @MainActor
    func testFileInfoSheet() throws {
        let app = launch(["-uiPage", "detail", "-uiCase", "default", "-uiAppearance", "dark"])
        XCTAssertTrue(app.buttons["moreButton"].waitForExistence(timeout: 5))
        app.buttons["moreButton"].tap()
        app.buttons["文件信息"].firstMatch.tap()
        XCTAssertTrue(app.staticTexts["雾港"].waitForExistence(timeout: 3) || app.staticTexts["文件名"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.staticTexts["movies"].exists)
    }
}

extension VeloxUITests {
    @MainActor
    func testThousandEpisodesScrollsSmoothly() throws {
        guard !isPad() else { throw XCTSkip("iPhone only") }
        let app = launch(["-uiPage", "series", "-uiCase", "thousandEpisodes", "-uiAppearance", "dark"])
        XCTAssertTrue(app.buttons["seriesPlayButton"].waitForExistence(timeout: 5))
        let scroll = app.scrollViews.firstMatch
        for _ in 0..<6 {
            scroll.swipeUp(velocity: .fast)
        }
        let rows = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'episodeRow-'"))
        XCTAssertTrue(rows.firstMatch.waitForExistence(timeout: 3), "Episode rows should remain responsive after fast scrolling")
    }

    /// Skipping the first-run page is remembered, and adding a source stays a
    /// tap away on the empty library.
    @MainActor
    func testSkippingTheFirstRunPageIsRemembered() {
        let arguments = ["-AppleLanguages", "(zh-Hans)", "-AppleLocale", "zh_CN", "-uiLang", "zh-Hans",
                         "-uiCase", "nosources", "-uiPrefs", "velox.uitest.firstrun"]
        let app = XCUIApplication()
        app.launchArguments = arguments
        app.launch()
        let skip = app.buttons["firstRunSkip"]
        XCTAssertTrue(skip.waitForExistence(timeout: 20))
        skip.tap()
        let empty = app.staticTexts["libraryNoSource"]
        XCTAssertTrue(empty.waitForExistence(timeout: 10))

        app.terminate()
        app.launchArguments = arguments + ["-uiKeepPrefs"]
        app.launch()
        XCTAssertTrue(empty.waitForExistence(timeout: 20))
        XCTAssertFalse(app.staticTexts["firstRunTitle"].exists)
        app.buttons["去添加"].firstMatch.tap()
        let open = app.buttons["sourcesOpenFile"]
        XCTAssertTrue(open.waitForExistence(timeout: 10))
        open.tap()
        XCTAssertTrue(app.buttons["addShare"].firstMatch.waitForExistence(timeout: 10))
    }
}
#endif
