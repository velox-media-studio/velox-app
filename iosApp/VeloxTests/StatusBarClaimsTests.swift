import Testing

@testable import Velox

struct StatusBarClaimsTests {
    /// The page being left goes away only after the new one has appeared.
    @Test func theNewPageKeepsItsSayWhenTheOldOneLeaves() {
        var claims = StatusBarClaims<String>()
        claims.appear(1, "dark")
        claims.appear(2, "light")
        claims.disappear(1)
        #expect(claims.top == "light")
    }

    @Test func goingBackHandsTheSayBack() {
        var claims = StatusBarClaims<String>()
        claims.appear(1, "dark")
        claims.appear(2, "light")
        claims.appear(1, "dark")
        claims.disappear(2)
        #expect(claims.top == "dark")
        claims.disappear(1)
        #expect(claims.top == nil)
    }

    @Test func aPageUnderneathChangingDoesNotTakeOver() {
        var claims = StatusBarClaims<String>()
        claims.appear(1, "dark")
        claims.appear(2, "light")
        claims.change(1, "other")
        #expect(claims.top == "light")
        claims.disappear(2)
        #expect(claims.top == "other")
    }
}
