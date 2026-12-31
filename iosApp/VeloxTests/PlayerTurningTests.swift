// Only a phone turns: the Mac app leaves these rules out, so its tests cannot
// link them. `swift test` still runs them everywhere.
#if os(iOS) || canImport(VeloxPlayerLogic)
import Testing
#if canImport(VeloxPlayerLogic)
import VeloxPlayerLogic
#else
import VeloxPlayer
#endif

@Suite("Turning the phone")
struct PlayerTurningTests {
    @Test func uprightFilmsAreToldByTheirShownShape() {
        #expect(PlayerTurning.isUpright(width: 1920, height: 1080, rotation: 0) == false)
        #expect(PlayerTurning.isUpright(width: 1080, height: 1920, rotation: 0) == true)
        #expect(PlayerTurning.isUpright(width: 1920, height: 1080, rotation: 90) == true)
        #expect(PlayerTurning.isUpright(width: 1920, height: 1080, rotation: 270) == true)
        #expect(PlayerTurning.isUpright(width: 1920, height: 1080, rotation: 180) == false)
        #expect(PlayerTurning.isUpright(width: 0, height: 0, rotation: 0) == nil)
    }

    private func wide(
        remembered: PlayerDirection? = nil, device: PlayerDirection? = .upright
    ) -> PlayerTurning {
        PlayerTurning(videoIsUpright: false, remembered: remembered, device: device)
    }

    @Test func aWideFilmFirstOpensSideways() {
        #expect(wide().allowed == .only(.sideways))
    }

    @Test func aWideFilmOpensAsTheButtonWasLastUsed() {
        #expect(wide(remembered: .upright, device: .sideways).allowed == .only(.upright))
        #expect(wide(remembered: .sideways).allowed == .only(.sideways))
    }

    @Test func anUprightFilmOpensUprightWhateverWasRemembered() {
        let turning = PlayerTurning(videoIsUpright: true, remembered: .sideways, device: .sideways)
        #expect(turning.allowed == .only(.upright))
    }

    @Test func aFilmOfUnknownShapeIsTakenToBeWide() {
        let turning = PlayerTurning(videoIsUpright: nil, remembered: nil, device: .upright)
        #expect(turning.allowed == .only(.sideways))
    }

    @Test func aPhoneAlreadyThereIsFollowedAtOnce() {
        #expect(wide(device: .sideways).allowed == .free)
        #expect(wide(remembered: .upright, device: .upright).allowed == .free)
    }

    @Test func theDirectionIsKeptUntilThePhoneGetsThere() {
        var turning = wide()
        turning.deviceTurned(.upright)
        #expect(turning.allowed == .only(.sideways))
        turning.deviceTurned(.sideways)
        #expect(turning.allowed == .free)
        turning.deviceTurned(.upright)
        #expect(turning.allowed == .free)
    }

    @Test func theButtonTurnsAndKeeps() {
        var turning = wide(device: .sideways)
        #expect(turning.press(shown: .sideways) == .upright)
        #expect(turning.allowed == .only(.upright))
        // Turning the phone on the same way does not undo it.
        turning.deviceTurned(.sideways)
        #expect(turning.allowed == .only(.upright))
        turning.deviceTurned(.upright)
        #expect(turning.allowed == .free)
    }

    @Test func theButtonBackToWhereThePhoneIsFollowsAgain() {
        var turning = wide(device: .upright)
        #expect(turning.press(shown: .upright) == .sideways)
        #expect(turning.press(shown: .sideways) == .upright)
        #expect(turning.allowed == .free)
    }

    @Test func withoutTurnReportsTheButtonStillHolds() {
        // The system's rotation lock: the phone is never reported anywhere else.
        var turning = wide(device: nil)
        #expect(turning.press(shown: .sideways) == .upright)
        #expect(turning.allowed == .only(.upright))
        #expect(turning.press(shown: .upright) == .sideways)
        #expect(turning.allowed == .only(.sideways))
    }

    @Test func aLockedScreenStaysAsItIs() {
        var turning = wide()
        turning.locked = true
        #expect(turning.allowed == .held)
        turning.locked = false
        #expect(turning.allowed == .only(.sideways))
    }

    @Test func aTurnMadeWhileLockedIsStillSeen() {
        var turning = wide()
        turning.locked = true
        turning.deviceTurned(.sideways)
        #expect(turning.allowed == .held)
        turning.locked = false
        #expect(turning.allowed == .free)
    }

    @Test func theSameShapeAgainMovesNothing() {
        var turning = wide()
        turning.deviceTurned(.sideways)
        turning.deviceTurned(.upright)
        #expect(turning.videoShape(isUpright: false, remembered: nil) == nil)
        #expect(turning.allowed == .free)
    }

    @Test func anUprightItemAfterAWideOneOpensUpright() {
        var turning = wide(device: .sideways)
        #expect(turning.videoShape(isUpright: false, remembered: nil) == nil)
        #expect(turning.videoShape(isUpright: true, remembered: nil) == .upright)
        #expect(turning.allowed == .only(.upright))
    }

    @Test func aWideItemAfterAnUprightOneUsesTheRememberedDirection() {
        var turning = PlayerTurning(videoIsUpright: true, remembered: .upright, device: .upright)
        #expect(turning.videoShape(isUpright: false, remembered: .upright) == .upright)
        #expect(turning.allowed == .free)
    }

    @Test func aPressWhileTheShapeIsAGuessStands() {
        var turning = PlayerTurning(videoIsUpright: nil, remembered: nil, device: .upright)
        _ = turning.press(shown: .sideways)
        #expect(turning.videoShape(isUpright: true, remembered: .upright) == nil)
        #expect(turning.allowed == .free)
    }

    @Test func aGuessThatWasWrongIsCorrected() {
        var turning = PlayerTurning(videoIsUpright: nil, remembered: nil, device: .upright)
        #expect(turning.videoShape(isUpright: true, remembered: nil) == .upright)
        #expect(turning.allowed == .free)
    }

    @Test func aNewShapeWhileLockedDoesNotTurn() {
        var turning = wide(device: .sideways)
        turning.locked = true
        #expect(turning.videoShape(isUpright: true, remembered: nil) == nil)
        #expect(turning.allowed == .held)
        turning.locked = false
        #expect(turning.allowed == .only(.upright))
    }

    @Test func theRememberedDirectionIsStoredByName() {
        #expect(PlayerDirection(rawValue: "upright") == .upright)
        #expect(PlayerDirection(rawValue: PlayerDirection.sideways.rawValue) == .sideways)
        #expect(PlayerDirection(rawValue: "") == nil)
    }
}
#endif
