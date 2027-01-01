import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

struct SubtitleRuleTests {
    @Test func theDefaultLookIsThePlayersOwn() {
        let style = SubtitleChoice()
        #expect(style.position == 0)
        #expect(style.size == 100)
        #expect(style.color == 0xFFFFFF)
        #expect(abs(style.playerOutline - 1.65) < 0.000_1)
        #expect(style.backing == .none)
        #expect(style.face.family == nil)
    }

    @Test func sizeStepsByFiveWithinItsRange() {
        #expect(SubtitleRules.size(atShare: 0) == 60)
        #expect(SubtitleRules.size(atShare: 1) == 180)
        #expect(SubtitleRules.size(atShare: SubtitleRules.share(ofSize: 135)) == 135)
        #expect(SubtitleRules.size(atShare: 0.34) == 100)
    }

    @Test(arguments: ["ass", "ssa", "hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle", "xsub"])
    func tracksWithTheirOwnLookTakeNoStyle(codec: String) {
        #expect(SubtitleRules.keepsOwnStyle(codec: codec))
    }

    @Test(arguments: [nil, "subrip", "webvtt", "mov_text", "text"])
    func textTracksTakeTheStyle(codec: String?) {
        #expect(!SubtitleRules.keepsOwnStyle(codec: codec))
    }

    private let phone = CGSize(width: 874, height: 402)

    @Test func subtitlesOnAFullScreenPictureGoAboveTheControls() {
        let lift = SubtitleLift.percent(
            window: phone, picture: CGRect(origin: .zero, size: phone), controls: 122)
        // The margin is 402 × 34 / 720 and the rest of the way is the share.
        let margin = 402.0 * 34 / 720
        let bottom = margin + (402 - margin) * lift / 100
        #expect(bottom >= 122 && bottom < 122.5)
    }

    @Test func aBarUnderThePictureCountsTowardsTheRoom() {
        let picture = CGRect(x: 0, y: 40, width: 874, height: 322)
        let barred = SubtitleLift.percent(window: phone, picture: picture, controls: 122)
        let filled = SubtitleLift.percent(
            window: phone,
            picture: SubtitleLift.seen(window: phone, fitted: picture.size, fit: .fill, stage: .full),
            controls: 122)
        #expect(barred > 0 && barred < filled)
        let margin = 322.0 * 34 / 720
        #expect(40 + margin + (322 - margin) * barred / 100 >= 122)
    }

    @Test func wideBarsNeedNoLift() {
        let picture = CGRect(x: 0, y: 300, width: 390, height: 219)
        let window = CGSize(width: 390, height: 844)
        #expect(SubtitleLift.percent(window: window, picture: picture, controls: 136) == 0)
    }

    @Test func noControlsNoLift() {
        let picture = CGRect(origin: .zero, size: phone)
        #expect(SubtitleLift.percent(window: phone, picture: picture, controls: 0) == 0)
        #expect(SubtitleLift.percent(window: phone, picture: .zero, controls: 122) == 0)
    }

    @Test func aStyledTrackIsLiftedAsIfItHadNoMargin() {
        let picture = CGRect(origin: .zero, size: phone)
        let styled = SubtitleLift.percent(
            window: phone, picture: picture, controls: 122, styled: true)
        #expect(styled == (122 / 402 * 1000.0).rounded(.up) / 10)
    }

    @Test func largerTextHasALargerMarginAndSoNeedsLessLift() {
        let picture = CGRect(origin: .zero, size: phone)
        let usual = SubtitleLift.percent(window: phone, picture: picture, controls: 122)
        let large = SubtitleLift.percent(
            window: phone, picture: picture, controls: 122, scale: 1.8)
        let margin = 402.0 * 34 / 720 * 1.8
        #expect(large < usual)
        #expect(margin + (402 - margin) * large / 100 >= 122)
    }

    @Test func theStyleIsRememberedAndBroughtBackIntoRange() throws {
        let name = "velox.subtitle.tests"
        let defaults = try #require(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        defer { defaults.removePersistentDomain(forName: name) }
        #expect(SubtitleStore(defaults: defaults).choice == SubtitleChoice())
        let store = SubtitleStore(defaults: defaults)
        store.choice.color = 0xFFE14D
        store.choice.backing = .black
        store.choice.outline = 5
        #expect(SubtitleStore(defaults: defaults).choice == store.choice)
        store.choice.size = 10
        #expect(SubtitleStore(defaults: defaults).choice.size == 60)
    }

    @Test func aSettingThatWasNotStoredLeavesTheOthers() throws {
        let stored = Data(#"{"position":20,"size":130,"color":16769357,"outline":5,"backing":"black"}"#.utf8)
        let read = try JSONDecoder().decode(SubtitleChoice.self, from: stored)
        #expect(read.position == 20 && read.size == 130 && read.outline == 5)
        #expect(read.color == 0xFFE14D)
        #expect(read.backing == .black)
        #expect(read.face == SubtitleChoice().face)
    }

    /// The dark `points` above the bottom edge.
    private func dark(_ stops: [SubtitleShade.Stop], _ points: Double, _ height: Double) -> Double {
        let location = 1 - points / height
        guard let next = stops.firstIndex(where: { $0.location >= location }), next > 0 else { return stops[0].opacity }
        let (from, to) = (stops[next - 1], stops[next])
        return from.opacity + (to.opacity - from.opacity) * (location - from.location) / (to.location - from.location)
    }

    @Test(arguments: SubtitleShade.Layout.allCases) func withNoSubtitleTheShadeIsTheDesigns(layout: SubtitleShade.Layout) {
        #expect(SubtitleShade.stops(height: 700, foot: nil, layout: layout) == SubtitleShade.plain(layout))
    }

    @Test func theShadeStaysLightOverTheTextAndTurnsDarkUnderIt() {
        let cases: [(SubtitleShade.Layout, Double, Double, Double, Double)] = [
            // layout, window height, foot, progress bar, times
            (.sideways, 402, 122, 96, 76), (.pad, 834, 136, 105, 83),
            (.pad, 1210, 136, 105, 83), (.mac, 760, 116, 92, 72),
        ]
        for (layout, height, foot, bar, times) in cases {
            let stops = SubtitleShade.stops(height: height, foot: foot, layout: layout)
            for above in stride(from: foot, through: foot + 70, by: 5) {
                #expect(dark(stops, above, height) <= 0.2)
            }
            #expect(dark(stops, bar, height) >= 0.35)
            #expect(dark(stops, times, height) >= 0.48)
            noEdge(stops, height: height)
            #expect(stops.last?.opacity == SubtitleShade.plain(layout).last?.opacity)
            darkens(stops)
        }
    }

    @Test func theUprightShadeReachesTheTitle() {
        let (height, foot) = (874.0, 300.0)
        let stops = SubtitleShade.stops(height: height, foot: foot, layout: .upright)
        #expect(dark(stops, foot, height) <= 0.2)
        #expect(dark(stops, foot + 70, height) <= 0.2)
        #expect(dark(stops, foot - 36, height) >= 0.35)
        #expect(dark(stops, foot - 90, height) >= 0.68)
        noEdge(stops, height: height)
        #expect(stops.last?.opacity == 0.88)
        darkens(stops)
    }

    /// Nowhere from the clear middle down does the dark grow fast enough, or
    /// change its pace sharply enough, to be seen as a line.
    private func noEdge(_ stops: [SubtitleShade.Stop], height: Double) {
        let from = stops[2].location * height
        let slopes = stride(from: height - from - 4, through: 4, by: -4).map {
            (dark(stops, $0 - 4, height) - dark(stops, $0, height)) / 4
        }
        #expect(slopes.allSatisfy { $0 <= 0.011 })
        #expect(zip(slopes, slopes.dropFirst()).allSatisfy { abs($1 - $0) <= 0.004 })
    }

    /// Below the clear middle the shade only gets darker, in order.
    private func darkens(_ stops: [SubtitleShade.Stop]) {
        for (above, below) in zip(stops.dropFirst(), stops.dropFirst(2)) {
            #expect(below.location >= above.location)
            #expect(below.opacity >= above.opacity)
        }
    }
}
