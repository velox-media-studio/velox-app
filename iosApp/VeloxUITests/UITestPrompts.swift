#if os(iOS)
import XCTest

extension XCTestCase {
    /// After a sign in the system may offer to save the password. The offer
    /// comes at no fixed moment and covers the page, so a test that goes on at
    /// once sometimes taps the offer instead of the app. This declines it when
    /// it shows up, and returns once it has had its chance and `element` can be
    /// tapped.
    @MainActor
    func declineSavePassword(_ app: XCUIApplication, then element: XCUIElement) {
        let labels = NSPredicate(format: "label IN %@", ["以后再说", "Not Now"])
        let system = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let start = Date()
        while Date().timeIntervalSince(start) < 20 {
            for place in [app, system] {
                let decline = place.buttons.matching(labels).firstMatch
                if decline.exists {
                    decline.tap()
                    _ = decline.waitForNonExistence(timeout: 5)
                }
            }
            if Date().timeIntervalSince(start) > 3, element.exists, element.isHittable { return }
            Thread.sleep(forTimeInterval: 0.5)
        }
    }
}
#endif
