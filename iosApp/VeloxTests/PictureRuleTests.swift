import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the picture")
struct PictureRuleTests {
    @Test func theFitButtonGoesRound() {
        #expect(PictureFit.fit.next == .fill)
        #expect(PictureFit.fill.next == .stretch)
        #expect(PictureFit.stretch.next == .fit)
    }

    @Test func rotationGoesRoundInQuarters() {
        var shape = PictureShape()
        for degrees in [90, 180, 270, 0] {
            shape.turn()
            #expect(shape.rotation == degrees)
        }
    }

    @Test func aSliderHoldsOnToTheMiddle() {
        #expect(PictureRules.value(atShare: 0) == -50)
        #expect(PictureRules.value(atShare: 1) == 50)
        #expect(PictureRules.value(atShare: 0.52) == 0)
        #expect(PictureRules.value(atShare: 0.48) == 0)
        #expect(PictureRules.value(atShare: 0.53) == 3)
        #expect(PictureRules.value(atShare: -1) == -50)
        #expect(PictureRules.share(of: 0) == 0.5)
    }

    @Test func whatAShapeIsRememberedUnder() {
        #expect(PictureRules.memoryKey(queueKey: "movie:7:0", show: nil) == "movie:7")
        #expect(PictureRules.memoryKey(queueKey: "movie:7:2", show: nil) == "movie:7")
        #expect(PictureRules.memoryKey(queueKey: "episode:3", show: "A Show") == "show:A Show")
        #expect(PictureRules.memoryKey(queueKey: "episode:4", show: "A Show") == "show:A Show")
        #expect(PictureRules.memoryKey(queueKey: "episode:3", show: nil) == nil)
        #expect(PictureRules.memoryKey(queueKey: "file:2:Films/a:b.mkv", show: "x") == "file:2:Films/a:b.mkv")
        #expect(PictureRules.memoryKey(queueKey: "single-1", show: nil) == nil)
        #expect(PictureRules.localKey(path: "/h/Documents/a.mkv", home: "/h") == "local:~/Documents/a.mkv")
        #expect(PictureRules.localKey(path: "/other/a.mkv", home: "/h") == "local:/other/a.mkv")
    }

    @Test func onlyTheLatestShapesAreKept() {
        var memory = PictureShapeMemory()
        let turned = PictureShape(rotation: 90)
        for index in 0..<PictureShapeMemory.limit { memory.set(turned, for: "\(index)") }
        // Set again, so no longer the oldest.
        memory.set(PictureShape(aspect: .wide), for: "0")
        memory.set(turned, for: "new")
        #expect(memory.entries.count == 200)
        #expect(memory.shape(for: "1") == PictureShape())
        #expect(memory.shape(for: "0") == PictureShape(aspect: .wide))
        #expect(memory.shape(for: "new") == turned)
        memory.set(PictureShape(), for: "new")
        #expect(memory.entries.count == 199)
    }

    @Test func theStoreKeepsBothAcrossLaunches() throws {
        let name = "picture-rules-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let store = PictureStore(defaults: defaults)
        #expect(store.choice(for: "movie:1") == PictureChoice())
        store.general.fit = .fill
        store.general.hue = -12
        store.setShape(PictureShape(aspect: .flat, rotation: 180), for: "movie:1")
        let again = PictureStore(defaults: defaults)
        #expect(again.general == store.general)
        #expect(again.shape(for: "movie:1") == PictureShape(aspect: .flat, rotation: 180))
        #expect(again.shape(for: "movie:2") == PictureShape())
        #expect(again.shape(for: nil) == PictureShape())
    }

    @Test func theShapePaintedFollowsFitAndAspect() {
        func shown(_ choice: PictureChoice, side: Bool = false) -> Double {
            PictureRules.shownAspect(file: 2, turnedOnSide: side, choice: choice, window: 1.5)
        }
        #expect(shown(PictureChoice()) == 2)
        #expect(shown(PictureChoice(shape: PictureShape(aspect: .classic))) == 4.0 / 3)
        #expect(shown(PictureChoice(shape: PictureShape(aspect: .classic, rotation: 90)), side: true) == 0.75)
        var filled = PictureChoice()
        filled.general.fit = .fill
        #expect(shown(filled) == 1.5)
    }

    @Test func aForcedRatioIsFoundAgain() {
        for aspect in PictureAspect.allCases {
            #expect(PictureAspect(ratio: aspect.ratio) == aspect)
        }
        #expect(PictureAspect(ratio: 3) == .auto)
    }

    @Test func aPinchHasToGoFarEnough() {
        #expect(PictureRules.pinched(from: 100, to: 115) == nil)
        #expect(PictureRules.pinched(from: 100, to: 116) == .fill)
        #expect(PictureRules.pinched(from: 100, to: 87) == nil)
        #expect(PictureRules.pinched(from: 100, to: 86) == .fit)
        #expect(PictureRules.pinched(from: 0, to: 86) == nil)
    }

    @Test func aPictureSettingThatWasNotStoredLeavesTheOthers() throws {
        let stored = Data(#"{"fit":"stretch","brightness":10,"hardwareDecoding":false}"#.utf8)
        let read = try JSONDecoder().decode(PictureGeneral.self, from: stored)
        #expect(read.fit == .stretch)
        #expect(read.brightness == 10)
        #expect(!read.hardwareDecoding)
        #expect(read.hdrPassthrough == PictureGeneral().hdrPassthrough)
        #expect(read.deinterlace == PictureGeneral().deinterlace)
    }
}
