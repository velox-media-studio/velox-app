import Testing
@testable import Velox

@MainActor
struct PlayerMessagePlaceTests {
    @Test func theLaterPillTakesThePlace() {
        let page = PlayerPageState()
        page.flash(PlayerHUD(icon: "play.fill", text: "播放"))
        page.say("字幕：中文")
        #expect(page.hud == nil)
        #expect(page.toast?.kind == .plain)
        page.flash(PlayerHUD(icon: "play.fill", text: "播放"))
        #expect(page.toast == nil)
        #expect(page.hud != nil)
    }
}
