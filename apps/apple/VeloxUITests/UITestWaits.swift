import XCTest

extension XCUIElement {
    /// `waitForExistence` first looks after a second, even when the element is
    /// already there. This one looks at once.
    @MainActor
    func waitToAppear(timeout: TimeInterval) -> Bool {
        exists || waitForExistence(timeout: timeout)
    }

    /// The same for `waitForNonExistence`.
    @MainActor
    func waitToDisappear(timeout: TimeInterval) -> Bool {
        !exists || waitForNonExistence(timeout: timeout)
    }

    /// Waits until the element is there and has stopped moving, as a panel
    /// that slides in or a page that was dragged does.
    @MainActor
    @discardableResult
    func waitUntilStill(timeout: TimeInterval = 5) -> Bool {
        let end = Date().addingTimeInterval(timeout)
        var last = CGRect.null
        repeat {
            if exists {
                let now = frame
                if now == last { return true }
                last = now
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        } while Date() < end
        return false
    }
}
