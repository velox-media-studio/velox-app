import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

struct SoundRuleTests {
    @Test func boostStepsByFiveWithinItsRange() {
        #expect(SoundRules.boost(atShare: 0) == 100)
        #expect(SoundRules.boost(atShare: 1) == 200)
        #expect(SoundRules.boost(atShare: 0.512) == 150)
        #expect(SoundRules.boost(atShare: 0.53) == 155)
        #expect(SoundRules.boost(atShare: -2) == 100)
        #expect(SoundRules.share(ofBoost: 150) == 0.5)
    }

    @Test func aPointIsRoundedPulledToZeroAndKeptInRange() {
        #expect(SoundRules.gain(atShare: 0.5) == 0)
        #expect(SoundRules.gain(atShare: 0.5 - 0.7 / 28) == 0)
        #expect(SoundRules.gain(atShare: 0.5 - 1.2 / 28) == 1)
        #expect(SoundRules.gain(atShare: 0.5 + 3.3 / 28) == -3.5)
        #expect(SoundRules.gain(atShare: 0) == 12)
        #expect(SoundRules.gain(atShare: 2) == -12)
        for gain in [-12, -3.5, 0, 6, 12.0] {
            #expect(SoundRules.gain(atShare: SoundRules.share(ofGain: gain)) == gain)
        }
    }

    @Test func theNearestBandIsHeldAcrossTheWholeWidth() {
        #expect(SoundRules.band(atShare: -1) == 0)
        #expect(SoundRules.band(atShare: 0.099) == 0)
        #expect(SoundRules.band(atShare: 0.1) == 1)
        #expect(SoundRules.band(atShare: 1) == 9)
        #expect(SoundRules.share(ofBand: 0) == 0.05)
    }

    @Test func aSweepTakesAlongTheBandsItPasses() {
        let flat = EqualizerPreset.flat.gains
        #expect(SoundRules.dragged(flat, from: nil, to: 3, gain: 6)[3] == 6)
        #expect(SoundRules.dragged(flat, from: nil, to: 3, gain: 6)[2] == 0)
        var held = flat
        held[1] = 2
        let right = SoundRules.dragged(held, from: 1, to: 4, gain: 8)
        #expect(Array(right[1...4]) == [2, 4, 6, 8])
        held = flat
        held[4] = 8
        let left = SoundRules.dragged(held, from: 4, to: 1, gain: 2)
        #expect(Array(left[1...4]) == [2, 4, 6, 8])
        #expect(SoundRules.dragged(flat, from: nil, to: 12, gain: 6) == flat)
    }

    @Test func aPresetLightsOnlyWhenEveryGainIsIts() {
        #expect(SoundRules.preset(of: EqualizerPreset.bass.gains) == .bass)
        #expect(SoundRules.preset(of: SoundChoice().equalizer) == .flat)
        var moved = EqualizerPreset.bass.gains
        moved[9] = 0.5
        #expect(SoundRules.preset(of: moved) == nil)
        #expect(EqualizerPreset.allCases.allSatisfy { $0.gains.count == SoundRules.bands.count })
    }

    @Test func oneStepOfVoiceOverIsADecibel() {
        #expect(SoundRules.stepped(3, up: true) == 4)
        #expect(SoundRules.stepped(-12, up: false) == -12)
        #expect(SoundRules.shortName(ofBand: 62) == "62")
        #expect(SoundRules.shortName(ofBand: 16000) == "16k")
    }

    @Test func changesGoOutAtMostOncePerIntervalAndTheLastOneToo() {
        var gate = SendGate()
        #expect(gate.changed(at: 10) == .send)
        guard case .wait(let left) = gate.changed(at: 10.02) else {
            Issue.record("a change inside the interval waits")
            return
        }
        #expect(abs(left - 0.03) < 0.000_1)
        #expect(gate.changed(at: 10.04) == .covered)
        gate.due(at: 10.05)
        #expect(gate.changed(at: 10.2) == .send)
    }

    @Test func theSoundIsRememberedAndBroughtBackIntoRange() throws {
        let name = "velox.sound.tests"
        let defaults = try #require(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        defer { defaults.removePersistentDomain(forName: name) }
        #expect(SoundStore(defaults: defaults).choice == SoundChoice())
        let store = SoundStore(defaults: defaults)
        store.choice.boost = 150
        store.choice.night = true
        store.choice.equalizer = EqualizerPreset.voice.gains
        #expect(SoundStore(defaults: defaults).choice == store.choice)
        store.choice.boost = 900
        store.choice.equalizer = [1]
        let read = SoundStore(defaults: defaults).choice
        #expect(read.boost == 200)
        #expect(read.equalizer == EqualizerPreset.flat.gains)
    }

    @Test func aSettingThatWasNotStoredLeavesTheOthers() throws {
        let stored = Data(#"{"boost":150,"equalizer":[1,1,1,1,1,1,1,1,1,1]}"#.utf8)
        let read = try JSONDecoder().decode(SoundChoice.self, from: stored)
        #expect(read.boost == 150)
        #expect(read.equalizer == Array(repeating: 1, count: 10))
        #expect(read.night == SoundChoice().night)
    }
}
