import Foundation
import Testing
@testable import Velox

@Suite("Where the iPad tabs start")
struct NavigationLayoutTests {
    @Test(arguments: [(1194.0, 834.0), (1366.0, 1024.0), (1133.0, 744.0), (900.0, 600.0)])
    func aWideLyingWindowStartsWithTheSidebar(width: Double, height: Double) {
        #expect(NavigationLayout.startsWithSidebar(width: width, height: height))
    }

    @Test(arguments: [(834.0, 1194.0), (1024.0, 1366.0), (1000.0, 1000.0), (899.0, 600.0), (597.0, 834.0), (0.0, 0.0)])
    func anUprightOrNarrowWindowStartsWithTheTabBar(width: Double, height: Double) {
        #expect(!NavigationLayout.startsWithSidebar(width: width, height: height))
    }
}
