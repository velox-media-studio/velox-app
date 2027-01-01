#if os(iOS) // UIKit and device rotation; the Mac build leaves these out.
import XCTest
import UIKit

private enum VeloxMetricsForTests {
    static let seriesPortraitHero: CGFloat = 560
}

final class AppearanceUITests: XCTestCase {
    private struct PageConfig {
        let page: String
        let theme: String
        let orientation: UIDeviceOrientation
        let scrolled: Bool
        var name: String {
            let orient = orientation == .portrait ? "port" : "land"
            return "\(page)-\(orient)-\(theme)-\(scrolled ? "scrolled" : "top")"
        }
    }

    private struct Failure {
        let message: String
    }

    @MainActor
    func testAppearanceIOS27Full() throws {
        let major = Int(UIDevice.current.systemVersion.split(separator: ".").first ?? "0") ?? 0
        guard major >= 27 else { throw XCTSkip("iOS 27 only") }
        let isPad = UIDevice.current.userInterfaceIdiom == .pad
        let orientations: [UIDeviceOrientation] = isPad ? [.landscapeLeft, .portrait] : [.portrait]
        var configs: [PageConfig] = []
        for page in ["detail", "series"] {
            for orientation in orientations {
                for theme in ["dark", "light"] {
                    for scrolled in [false, true] {
                        configs.append(PageConfig(page: page, theme: theme, orientation: orientation, scrolled: scrolled))
                    }
                }
            }
        }
        runAudit(configs: configs)
    }

    @MainActor
    func testAppearanceIOS18Subset() throws {
        let major = Int(UIDevice.current.systemVersion.split(separator: ".").first ?? "0") ?? 0
        guard major < 27 else { throw XCTSkip("iOS 18 only") }
        let isPad = UIDevice.current.userInterfaceIdiom == .pad
        let orientations: [UIDeviceOrientation] = isPad ? [.landscapeLeft] : [.portrait]
        var configs: [PageConfig] = []
        for page in ["detail", "series"] {
            for orientation in orientations {
                for scrolled in [false, true] {
                    configs.append(PageConfig(page: page, theme: "light", orientation: orientation, scrolled: scrolled))
                }
            }
        }
        runAudit(configs: configs)
    }


    @MainActor
    private func runAudit(configs: [PageConfig]) {
        continueAfterFailure = true
        var failures: [Failure] = []
        var rows: [String] = []
        for config in configs {
            let outcome = audit(config)
            failures.append(contentsOf: outcome.failures)
            rows.append(contentsOf: outcome.rows)
        }
        print("APPEARANCE_ROWS_BEGIN")
        for row in rows { print(row) }
        print("APPEARANCE_ROWS_END")
        if !failures.isEmpty {
            let summary = failures.map(\.message).joined(separator: "\n")
            XCTFail("Appearance audit failures (\(failures.count)):\n\(summary)")
        }
    }

    @MainActor
    private func launch(_ config: PageConfig) -> XCUIApplication {
        XCUIDevice.shared.orientation = config.orientation
        let app = XCUIApplication()
        app.launchArguments = [
            "-AppleLanguages", "(zh-Hans)",
            "-AppleLocale", "zh_CN",
            "-uiLang", "zh-Hans",
            "-uiPage", config.page,
            "-uiCase", "default",
            "-uiAppearance", config.theme
        ]
        app.launch()
        let title = app.descendants(matching: .any).matching(identifier: "detailTitle").firstMatch
        _ = title.waitForExistence(timeout: 10)
        sleep(1)
        return app
    }

    @MainActor
    private func audit(_ config: PageConfig) -> (failures: [Failure], rows: [String]) {
        let app = launch(config)
        var failures: [Failure] = []
        var rows: [String] = []

        let window = app.windows.firstMatch
        let windowSize = window.frame.size

        if config.scrolled {
            swipeForScroll(app, config: config, windowSize: windowSize)
            sleep(1)
        }

        // Navigation bar buttons: before scrolling only the back button may exist.
        if !config.scrolled {
            let nav = app.navigationBars.firstMatch
            if nav.exists {
                let count = nav.buttons.count
                rows.append("NAV|\(config.name)|buttons|\(count)")
                if count != 1 {
                    failures.append(Failure(message: "[\(config.name)] navigation bar has \(count) buttons, expected 1"))
                }
            } else {
                failures.append(Failure(message: "[\(config.name)] navigation bar missing"))
            }
        }

        let shot = XCUIScreen.main.screenshot()
        guard let pixels = ScreenPixels(image: shot.image, screenWidth: windowSize.width) else {
            failures.append(Failure(message: "[\(config.name)] could not read screenshot pixels"))
            app.terminate()
            return (failures, rows)
        }

        // Status bar time contrast.
        let statusHeight: CGFloat = config.orientation == .portrait ? 54 : 30
        let timeRect = CGRect(x: 8, y: 4, width: min(120, windowSize.width * 0.28), height: statusHeight - 6)
        if let value = pixels.contrast(in: timeRect) {
            rows.append("CONTRAST|\(config.name)|statusTime|\(format(value.ratio))")
            if value.ratio < 3.0 {
                failures.append(Failure(message: "[\(config.name)] statusTime contrast \(format(value.ratio)) < 3.0"))
            }
        } else {
            failures.append(Failure(message: "[\(config.name)] statusTime has no measurable pixels"))
        }

        // Scrolled status bar uniformity in middle 35%-60%.
        let shouldCheckUniform = config.scrolled && (config.orientation == .portrait || config.page == "series")
        if shouldCheckUniform {
            let rect = CGRect(x: windowSize.width * 0.35, y: 0, width: windowSize.width * 0.25, height: config.orientation == .portrait ? 44 : 24)
            let uniformity = pixels.uniformity(in: rect)
            rows.append("UNIFORM|\(config.name)|middle|\(format(uniformity.fraction))")
            if uniformity.fraction < 0.92 {
                failures.append(Failure(message: "[\(config.name)] status bar middle not uniform: \(format(uniformity.fraction)) within tolerance"))
            }
        }

        // Contrast targets.
        var targets: [(id: String, label: String, threshold: Double)] = []
        if config.page == "detail" {
            targets = [
                ("detailTitle", "title", 3.0),
                ("metaLine", "meta", 4.5),
                ("qualityBadges", "specs", 4.5),
                ("playButton", "playButton", 4.5),
                ("playFromStartButton", "playFromStart", 4.5),
                ("markWatchedButton", "markWatched", 4.5),
                ("moreButton", "more", 4.5),
                ("synopsisText", "synopsis", 4.5),
                ("versionTitle", "versionTitle", 4.5),
                ("versionSubtitle", "versionSubtitle", 4.5),
                ("trackRow-detail.audio", "audioRow", 4.5),
                ("trackRow-detail.subtitles", "subtitleRow", 4.5),
                ("castName", "castName", 4.5),
                ("backButton", "backButton", 3.0)
            ]
        } else {
            targets = [
                ("detailTitle", "title", 3.0),
                ("metaLine", "meta", 4.5),
                ("seriesPlayButton", "playButton", 4.5),
                ("seriesMarkWatchedButton", "markWatched", 4.5),
                ("moreButton", "more", 4.5),
                ("synopsisText", "synopsis", 4.5),
                ("seasonPicker", "seasonPicker", 4.5),
                ("backButton", "backButton", 3.0)
            ]
        }

        let occludedBottom: CGFloat = config.scrolled ? (config.orientation == .portrait ? 132 : 104) : 0
        func check(_ id: String, label: String, threshold: Double) {
            let query = app.descendants(matching: .any).matching(identifier: id)
            let elements = query.allElementsBoundByIndex.filter { $0.exists && $0.frame.width > 2 && $0.frame.height > 2 }
            guard let element = elements.first(where: { $0.frame.intersects(CGRect(origin: .zero, size: windowSize)) && $0.frame.minY >= occludedBottom }) else { return }
            var frame = element.frame.insetBy(dx: 1, dy: 1)
            if ["playFromStartButton", "markWatchedButton", "moreButton", "seriesMarkWatchedButton"].contains(id) {
                let dx = min(frame.width * 0.25, 30)
                frame = frame.insetBy(dx: dx, dy: min(8, frame.height * 0.15))
            }
            guard frame.width > 4, frame.height > 4, let value = pixels.contrast(in: frame) else { return }
            rows.append("CONTRAST|\(config.name)|\(label)|\(format(value.ratio))")
            if value.ratio < threshold {
                failures.append(Failure(message: "[\(config.name)] \(label) contrast \(format(value.ratio)) < \(format(threshold)) (bg \(format(value.bg)), text \(format(value.text)))"))
            }
        }

        for target in targets {
            check(target.id, label: target.label, threshold: target.threshold)
        }

        if let back = app.descendants(matching: .any).matching(identifier: "backButton").allElementsBoundByIndex.first(where: { $0.exists && $0.frame.width > 2 }) {
            let frame = back.frame
            rows.append("BACKFRAME|\(config.name)|\(format(frame.minX)),\(format(frame.minY)),\(format(frame.width)),\(format(frame.height))")
            if abs(frame.width - 44) > 1.5 || abs(frame.height - 44) > 1.5 {
                failures.append(Failure(message: "[\(config.name)] back button size \(format(frame.width))x\(format(frame.height)), expected 44x44"))
            }
            if UIDevice.current.userInterfaceIdiom == .pad && config.orientation == .landscapeLeft {
                let major = ProcessInfo.processInfo.operatingSystemVersion.majorVersion
                let visualOffset: CGFloat = major >= 26 ? 18 : 8
                let visualLeft = frame.minX + visualOffset
                rows.append("BACKVISUAL|\(config.name)|\(format(visualLeft))")
                if abs(visualLeft - 27) > 1.5 {
                    failures.append(Failure(message: "[\(config.name)] back button visual leading \(format(visualLeft)), expected 28"))
                }
            }
        }

        // Episode rows: first two visible titles and status lines.
        if config.page == "series" {
            for prefix in ["episodeTitle-", "episodeStatus-"] {
                let predicate = NSPredicate(format: "identifier BEGINSWITH %@", prefix)
                let query = app.staticTexts.matching(predicate)
                let listTop: CGFloat = (UIDevice.current.userInterfaceIdiom == .pad && config.page == "series" && config.orientation == .portrait)
                    ? VeloxMetricsForTests.seriesPortraitHero + 8
                    : (config.scrolled ? occludedBottom : 80)
                let visible = query.allElementsBoundByIndex.filter {
                    $0.exists && $0.frame.width > 2 && $0.frame.height > 2 &&
                    $0.frame.minY > listTop && $0.frame.maxY < windowSize.height - 10
                }.sorted { $0.frame.minY < $1.frame.minY }
                for (index, element) in visible.prefix(2).enumerated() {
                    let frame = element.frame.insetBy(dx: 1, dy: 1)
                    guard let value = pixels.contrast(in: frame) else { continue }
                    let kind = prefix == "episodeTitle-" ? "episodeTitle" : "episodeStatus"
                    let label = "\(kind)\(index + 1)"
                    rows.append("CONTRAST|\(config.name)|\(label)|\(format(value.ratio))")
                    if value.ratio < 4.5 {
                        failures.append(Failure(message: "[\(config.name)] \(label) contrast \(format(value.ratio)) < 4.5"))
                    }
                }
            }
        }

        // First regular action button text aligns with the content left edge on iPad/Mac.
        if UIDevice.current.userInterfaceIdiom == .pad && !config.scrolled {
            let titleQuery = app.descendants(matching: .any).matching(identifier: "detailTitle")
            if let title = titleQuery.allElementsBoundByIndex.first(where: { $0.exists && $0.frame.width > 2 }),
               let action = firstActionButton(app, page: config.page) {
                let spread = abs(action.frame.minX - title.frame.minX)
                rows.append("ALIGN|\(config.name)|firstAction|\(format(spread))")
                if spread > 1.0 {
                    failures.append(Failure(message: "[\(config.name)] first action left \(format(action.frame.minX)) vs title \(format(title.frame.minX))"))
                }
            } else {
                failures.append(Failure(message: "[\(config.name)] first action or title missing for alignment"))
            }
        }

        // Alignment for portrait iPad / narrow Mac-like regular series layout.
        if UIDevice.current.userInterfaceIdiom == .pad && config.page == "series" && config.orientation == .portrait && !config.scrolled {
            let ids = ["detailTitle", "seriesPlayButton", "synopsisText", "seasonPicker"]
            var edges: [(String, CGFloat)] = []
            for id in ids {
                let query = app.descendants(matching: .any).matching(identifier: id)
                if let element = query.allElementsBoundByIndex.first(where: { $0.exists && $0.frame.width > 2 && $0.frame.intersects(CGRect(origin: .zero, size: windowSize)) }) {
                    let inset: CGFloat = id == "seasonPicker" ? 3 : 0
                    edges.append((id, element.frame.minX - inset))
                }
            }
            let rowQuery = app.buttons.matching(NSPredicate(format: "identifier BEGINSWITH 'episodeRow-'"))
            let episodeRows = rowQuery.allElementsBoundByIndex.filter { $0.exists && $0.frame.intersects(CGRect(origin: .zero, size: windowSize)) }.sorted { $0.frame.minY < $1.frame.minY }
            if let firstRow = episodeRows.first {
                edges.append(("firstEpisodeRow", firstRow.frame.minX))
            }
            if edges.count == ids.count + 1 {
                let values = edges.map(\.1)
                let spread = (values.max() ?? 0) - (values.min() ?? 0)
                rows.append("ALIGN|\(config.name)|maxSpread|\(format(spread))")
                if spread > 1.0 {
                    let detail = edges.map { "\($0.0)=\(format($0.1))" }.joined(separator: ", ")
                    failures.append(Failure(message: "[\(config.name)] alignment spread \(format(spread)) > 1pt (\(detail))"))
                }
            } else {
                failures.append(Failure(message: "[\(config.name)] alignment targets missing: found \(edges.map(\.0))"))
            }
        }

        app.terminate()
        return (failures, rows)
    }

    @MainActor
    private func firstActionButton(_ app: XCUIApplication, page: String) -> XCUIElement? {
        let ids = page == "detail"
            ? ["playFromStartButton", "markWatchedButton", "moreButton"]
            : ["seriesMarkWatchedButton", "moreButton"]
        for id in ids {
            let button = app.buttons[id]
            if button.exists && button.frame.width > 2 { return button }
        }
        return nil
    }

    @MainActor
    private func swipeForScroll(_ app: XCUIApplication, config: PageConfig, windowSize: CGSize) {
        if config.orientation == .landscapeLeft {
            if config.page == "series" {
                // Right episode column.
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.78, dy: 0.82))
                let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.78, dy: 0.25))
                start.press(forDuration: 0.05, thenDragTo: end)
            } else {
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.78))
                let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.35))
                start.press(forDuration: 0.05, thenDragTo: end)
            }
        } else if config.page == "detail" {
            let scroll = app.scrollViews.firstMatch
            if scroll.exists { scroll.swipeUp() }
        } else {
            if config.orientation == .portrait && UIDevice.current.userInterfaceIdiom == .pad {
                let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.83))
                let end = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.58))
                start.press(forDuration: 0.05, thenDragTo: end)
            } else {
                let scroll = app.scrollViews.firstMatch
                if scroll.exists {
                    scroll.swipeUp()
                    scroll.swipeUp()
                }
            }
        }
    }

    private func format(_ value: Double) -> String {
        String(format: "%.2f", value)
    }
}

struct ScreenPixels {
    let width: Int
    let height: Int
    let scale: CGFloat
    let bytes: [UInt8]

    init?(image: UIImage, screenWidth: CGFloat) {
        let format = UIGraphicsImageRendererFormat()
        format.scale = image.scale
        format.opaque = true
        let renderer = UIGraphicsImageRenderer(size: image.size, format: format)
        let normalized = renderer.image { _ in
            image.draw(in: CGRect(origin: .zero, size: image.size))
        }
        guard let cg = normalized.cgImage else { return nil }
        let w = cg.width
        let h = cg.height
        var buffer = [UInt8](repeating: 0, count: w * h * 4)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: &buffer,
            width: w,
            height: h,
            bitsPerComponent: 8,
            bytesPerRow: w * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.draw(cg, in: CGRect(x: 0, y: 0, width: w, height: h))
        self.width = w
        self.height = h
        self.scale = screenWidth > 0 ? CGFloat(w) / screenWidth : 1
        self.bytes = buffer
    }

    func contrast(in rect: CGRect) -> (ratio: Double, bg: Double, text: Double)? {
        let minX = max(0, Int(floor(rect.minX * scale)))
        let maxX = min(width, Int(ceil(rect.maxX * scale)))
        let minY = max(0, Int(floor(rect.minY * scale)))
        let maxY = min(height, Int(ceil(rect.maxY * scale)))
        guard maxX > minX + 1, maxY > minY + 1 else { return nil }
        let binCount = 512
        var histogram = [Int](repeating: 0, count: binCount)
        var total = 0
        for y in minY..<maxY {
            let row = y * width * 4
            for x in minX..<maxX {
                let i = row + x * 4
                let r = Double(bytes[i]) / 255
                let g = Double(bytes[i + 1]) / 255
                let b = Double(bytes[i + 2]) / 255
                let l = Self.luminance(r: r, g: g, b: b)
                let bin = min(binCount - 1, max(0, Int(l * Double(binCount - 1))))
                histogram[bin] += 1
                total += 1
            }
        }
        guard total > 0 else { return nil }
        var bgBin = 0
        var bgCount = -1
        for (index, count) in histogram.enumerated() where count > bgCount {
            bgCount = count
            bgBin = index
        }
        let bg = (Double(bgBin) + 0.5) / Double(binCount)
        // Farthest 2% of pixels from the background luminance.
        let sortedBins = histogram.enumerated().filter { $0.element > 0 }.map { (index: $0.offset, count: $0.element, lum: (Double($0.offset) + 0.5) / Double(binCount), distance: abs((Double($0.offset) + 0.5) / Double(binCount) - bg)) }.sorted { $0.distance > $1.distance }
        let targetCount = max(1, Int(Double(total) * 0.02))
        var accumulated = 0
        var weighted = 0.0
        for entry in sortedBins {
            let take = min(entry.count, targetCount - accumulated)
            weighted += entry.lum * Double(take)
            accumulated += take
            if accumulated >= targetCount { break }
        }
        let text = weighted / Double(max(accumulated, 1))
        let ratio = (max(bg, text) + 0.05) / (min(bg, text) + 0.05)
        return (ratio, bg, text)
    }

    func uniformity(in rect: CGRect) -> (fraction: Double, mode: Double) {
        let minX = max(0, Int(floor(rect.minX * scale)))
        let maxX = min(width, Int(ceil(rect.maxX * scale)))
        let minY = max(0, Int(floor(rect.minY * scale)))
        let maxY = min(height, Int(ceil(rect.maxY * scale)))
        guard maxX > minX, maxY > minY else { return (0, 0) }
        let binCount = 256
        var histogram = [Int](repeating: 0, count: binCount)
        var total = 0
        for y in minY..<maxY {
            let row = y * width * 4
            for x in minX..<maxX {
                let i = row + x * 4
                let l = Self.luminance(r: Double(bytes[i]) / 255, g: Double(bytes[i + 1]) / 255, b: Double(bytes[i + 2]) / 255)
                let bin = min(binCount - 1, max(0, Int(l * Double(binCount - 1))))
                histogram[bin] += 1
                total += 1
            }
        }
        guard total > 0 else { return (0, 0) }
        let modeBin = histogram.enumerated().max { $0.element < $1.element }?.offset ?? 0
        let mode = (Double(modeBin) + 0.5) / Double(binCount)
        var within = 0
        for (index, count) in histogram.enumerated() {
            let lum = (Double(index) + 0.5) / Double(binCount)
            if abs(lum - mode) <= 0.06 { within += count }
        }
        return (Double(within) / Double(total), mode)
    }

    func averageLuminance(in rect: CGRect) -> Double {
        let minX = max(0, Int(floor(rect.minX * scale)))
        let maxX = min(width, Int(ceil(rect.maxX * scale)))
        let minY = max(0, Int(floor(rect.minY * scale)))
        let maxY = min(height, Int(ceil(rect.maxY * scale)))
        guard maxX > minX, maxY > minY else { return 0 }
        var sum = 0.0
        var count = 0
        for y in minY..<maxY {
            let row = y * width * 4
            for x in minX..<maxX {
                let i = row + x * 4
                sum += Self.luminance(r: Double(bytes[i]) / 255, g: Double(bytes[i + 1]) / 255, b: Double(bytes[i + 2]) / 255)
                count += 1
            }
        }
        return count > 0 ? sum / Double(count) : 0
    }

    static func luminance(r: Double, g: Double, b: Double) -> Double {
        func linear(_ c: Double) -> Double {
            c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }
}
#endif
