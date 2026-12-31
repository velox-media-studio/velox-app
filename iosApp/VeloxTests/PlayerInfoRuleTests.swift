import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the HDR tag and the file information")
struct PlayerInfoRuleTests {
    @Test func theTagIsLitOnlyForHdrOnAScreenThatShowsIt() {
        #expect(PlayerHdrTag.of(sourceIsHdr: false, outputIsHdr: true, screenShowsHdr: true) == nil)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: nil, screenShowsHdr: true) == .pending)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: true, screenShowsHdr: true) == .lit)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: true, screenShowsHdr: false) == .converted)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: false, screenShowsHdr: true) == .converted)
    }

    @Test func theRowSaysWhyItWasConverted() {
        #expect(PlayerHdrNote.of(outputIsHdr: nil, screenShowsHdr: true, passthrough: true) == nil)
        #expect(PlayerHdrNote.of(outputIsHdr: true, screenShowsHdr: true, passthrough: true) == .direct)
        #expect(PlayerHdrNote.of(outputIsHdr: true, screenShowsHdr: false, passthrough: true) == .noScreen)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: false, passthrough: false) == .noScreen)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: true, passthrough: false) == .turnedOff)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: true, passthrough: true) == .converted)
    }

    @Test func atmosGoesFirstThenTheResolution() {
        #expect(PlayerTag.rows(resolution: true, hdr: true, atmos: true)
            == [[.resolution, .hdr, .atmos], [.resolution, .hdr], [.hdr]])
        #expect(PlayerTag.rows(resolution: true, hdr: false, atmos: true) == [[.resolution, .atmos], [.resolution]])
        #expect(PlayerTag.rows(resolution: false, hdr: false, atmos: true) == [[.atmos]])
        #expect(PlayerTag.rows(resolution: false, hdr: false, atmos: false).isEmpty)
    }

    @Test func valuesAreWritten() {
        #expect(PlayerInfoText.bitrate(62_400_000) == "62.4 Mbps")
        #expect(PlayerInfoText.bitrate(128_000) == "128 kbps")
        #expect(PlayerInfoText.bitrate(999_700) == "1.0 Mbps")
        #expect(PlayerInfoText.frameRate(24000.0 / 1001) == "23.976")
        #expect(PlayerInfoText.frameRate(25) == "25")
        #expect(PlayerInfoText.frameRate(60000.0 / 1001) == "59.94")
        #expect(PlayerInfoText.codec("hevc") == "HEVC")
        #expect(PlayerInfoText.decoder("videotoolbox-copy") == "VideoToolbox")
        #expect(PlayerInfoText.container("mov,mp4,m4a,3gp,3g2,mj2") == "MP4")
        #expect(PlayerInfoText.container("mkv") == "Matroska")
    }

    @Test func theCurveKeepsTheLastMinute() {
        var history = PlayerBitrateHistory()
        history.add(5)
        #expect(history.points.isEmpty)
        for value in 1...70 { history.add(UInt64(value)) }
        #expect(history.values.count == 60)
        #expect(history.values.first == 11)
        #expect(history.points.first?.x == 0)
        #expect(history.points.last?.x == 1)
        #expect(abs((history.points.last?.y ?? 1) - 0.1) < 0.0001)
    }

    @Test func theCardGivesWayToAPanelThatLeavesNoRoom() {
        func place(_ layout: PlayerInfoPlace.Layout, _ width: Double, _ height: Double,
                   right: Double = 0, bottom: Double = 0) -> PlayerInfoPlace? {
            PlayerInfoPlace.of(
                layout, width: width, height: height, leading: 59, headerTop: 14,
                takenRight: right, takenBottom: bottom)
        }
        #expect(place(.phoneSideways, 852, 393)?.twoColumns == true)
        #expect(place(.phoneSideways, 852, 393, right: 409) == nil)
        #expect(place(.pad, 1194, 834, right: 416)?.width == 370)
        #expect(place(.phoneUpright, 393, 852, bottom: 519) != nil)
        #expect(place(.phoneUpright, 320, 568, bottom: 349) == nil)
    }
}
