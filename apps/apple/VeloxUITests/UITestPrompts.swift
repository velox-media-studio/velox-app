#if os(iOS)
import XCTest

extension XCTestCase {
    /// After a sign in the system may offer to save the password. The offer
    /// comes at no fixed moment and covers the page, so a test that goes on at
    /// once sometimes taps the offer instead of the app. This declines it when
    /// it shows up and returns once `element` can be tapped. The offer has
    /// been seen to come several seconds late, so without one this waits ten
    /// seconds before going on.
    @MainActor
    func declineSavePassword(_ app: XCUIApplication, then element: XCUIElement) {
        let labels = NSPredicate(format: "label IN %@", ["以后再说", "Not Now"])
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let start = Date()
        var declined = false
        while Date().timeIntervalSince(start) < 20 {
            for place in [app, system] {
                let decline = place.buttons.matching(labels).firstMatch
                if decline.exists {
                    decline.tap()
                    _ = decline.waitForNonExistence(timeout: 5)
                    declined = true
                }
            }
            if declined || Date().timeIntervalSince(start) > 10, element.exists, element.isHittable { return }
            Thread.sleep(forTimeInterval: 0.5)
        }
    }
}
#endif
