import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Rules of the badges, the file information and the buffering line")
struct PlayerInfoRuleTests {
    @Test func theBadgeIsLitOnlyForHdrOnAScreenThatShowsIt() {
        #expect(PlayerHdrTag.of(sourceIsHdr: false, outputIsHdr: true, screenShowsHdr: true) == nil)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: nil, screenShowsHdr: true) == .pending)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: true, screenShowsHdr: true) == .lit)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: true, screenShowsHdr: false) == .converted)
        #expect(PlayerHdrTag.of(sourceIsHdr: true, outputIsHdr: false, screenShowsHdr: true) == .converted)
    }

    @Test func theRowSaysWhyItWasConverted() {
        #expect(PlayerHdrNote.of(outputIsHdr: nil, screenShowsHdr: true, passthrough: true) == nil)
        #expect(PlayerHdrNote.of(outputIsHdr: true, screenShowsHdr: true, passthrough: true) == .direct)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: false, passthrough: false) == .noScreen)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: true, passthrough: false) == .turnedOff)
        #expect(PlayerHdrNote.of(outputIsHdr: false, screenShowsHdr: true, passthrough: true) == .converted)
    }

    @Test func badgesAreDroppedFromTheRightAndTheFirstStays() {
        #expect(PlayerBadgeFit.counts(of: 4) == [4, 3, 2, 1])
        #expect(PlayerBadgeFit.counts(of: 1) == [1])
        #expect(PlayerBadgeFit.counts(of: 0).isEmpty)
    }

    @Test func theContainerGoesByTheExtension() {
        let shared = "mov,mp4,m4a,3gp,3g2,mj2"
        #expect(PlayerInfoText.container(extension: "MOV", format: shared) == "QuickTime")
        #expect(PlayerInfoText.container(extension: "mp4", format: shared) == "MP4")
        #expect(PlayerInfoText.container(extension: "m4v", format: shared) == "MP4")
        #expect(PlayerInfoText.container(extension: "mkv", format: nil) == "Matroska")
        #expect(PlayerInfoText.container(extension: "webm", format: nil) == "WebM")
        #expect(PlayerInfoText.container(extension: "avi", format: nil) == "AVI")
        #expect(PlayerInfoText.container(extension: "m2ts", format: "mpegts") == "MPEG-TS")
        #expect(PlayerInfoText.container(extension: "wmv", format: "asf") == "WMV")
        #expect(PlayerInfoText.container(extension: "flv", format: "flv") == "FLV")
        #expect(PlayerInfoText.container(extension: "", format: shared) == "MOV")
    }

    @Test func valuesAreWritten() {
        #expect(PlayerInfoText.bitrate(62_400_000) == "62.4 Mbps")
        #expect(PlayerInfoText.bitrate(128_000) == "128 kbps")
        #expect(PlayerInfoText.bitrate(999_700) == "1.0 Mbps")
        #expect(PlayerInfoText.frameRate(24000.0 / 1001) == "23.976")
        #expect(PlayerInfoText.frameRate(25) == "25")
        #expect(PlayerInfoText.codec("hevc") == "HEVC")
        #expect(PlayerInfoText.decoder("videotoolbox-copy") == "VideoToolbox")
        #expect(PlayerInfoText.graphics("metal") == "Metal")
        #expect(PlayerInfoText.graphics("moltenvk") == "MoltenVK")
        #expect(PlayerInfoText.playsAsStereo(file: 6, output: 2))
        #expect(!PlayerInfoText.playsAsStereo(file: 2, output: 2))
        #expect(!PlayerInfoText.playsAsStereo(file: 8, output: 6))
        #expect(!PlayerInfoText.playsAsStereo(file: 6, output: nil))
    }

    @Test func aLatinNameInChineseIsSpaced() {
        let chinese = Locale(identifier: "zh-Hans")
        #expect("和\(PlayerInfoText.spaced("127.0.0.1", in: chinese))断开了" == "和 127.0.0.1 断开了")
        #expect(PlayerInfoText.spaced("书房", in: chinese) == "书房")
        #expect(PlayerInfoText.spaced("书房 A", in: chinese) == "书房 A ")
        #expect(PlayerInfoText.spaced("Attic", in: Locale(identifier: "en")) == "Attic")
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
    }

    @Test func nothingOfTheLastFileStays() {
        var gate = PlayerFileGate()
        func follow(_ item: String, loading: Bool) -> Bool { gate.follow(item: item, loading: loading) }
        let first = follow("a", loading: false)
        #expect(first)
        #expect(gate.accepts("a"))
        let again = follow("a", loading: false)
        #expect(!again)
        let next = follow("b", loading: true)
        #expect(next)
        #expect(!gate.accepts("a"))
        #expect(!gate.accepts("b"))
        _ = follow("b", loading: false)
        #expect(gate.accepts("b"))
        #expect(!gate.accepts("a"))
    }

    @Test func aPanelAndTheCardAreNeverBothOpen() {
        var side = PlayerSideSurfaces<Int>()
        side.setInfo(true)
        side.setPanel(1)
        #expect(side.panel == 1 && !side.info)
        side.setInfo(true)
        #expect(side.panel == nil && side.info)
        side.setPanel(nil)
        #expect(side.info, "closing no panel leaves the card")
        #expect(!PlayerSideSurfaces(panel: 2, info: true).info)
    }

    @Test func theCardSitsUnderTheTitle() {
        let sideways = PlayerInfoPlace.of(.phoneSideways, width: 852, height: 393, safeLeading: 59, headerTop: 14)
        #expect(sideways.x == 59 && sideways.y == 66 && sideways.width == 520 && sideways.twoColumns)
        let upright = PlayerInfoPlace.of(.phoneUpright, width: 402, height: 874, safeLeading: 0, headerTop: 62)
        #expect(upright.x == 12 && upright.width == 378 && upright.y == 114 && upright.maxHeight == 734)
        let pad = PlayerInfoPlace.of(.pad, width: 1194, height: 834, safeLeading: 0, headerTop: 36)
        #expect(pad.x == 36 && pad.y == 96 && pad.width == 370)
        let mac = PlayerInfoPlace.of(.mac, width: 960, height: 600, safeLeading: 0, headerTop: 24)
        #expect(mac.x == 24 && mac.y == 92 && mac.width == 340)
    }

    @Test func theLineWaitsTwoSeconds() {
        #expect(!PlayerBuffering.says(network: true, waiting: true, waited: 1.9))
        #expect(PlayerBuffering.says(network: true, waiting: true, waited: 2))
        #expect(!PlayerBuffering.says(network: false, waiting: true, waited: 9))
        #expect(!PlayerBuffering.says(network: true, waiting: false, waited: 9))
    }

    @Test func theSpeedIsOfTheLastThreeSeconds() {
        var meter = PlayerSpeedMeter()
        meter.add(bytes: 0, at: 0)
        #expect(meter.bytesPerSecond == nil)
        meter.add(bytes: 5_000_000, at: 1)
        for second in 2...5 { meter.add(bytes: 5_000_000 + UInt64(second - 1) * 320_000, at: Double(second)) }
        #expect(meter.bytesPerSecond == 320_000)
        for second in 6...9 { meter.add(bytes: 6_280_000, at: Double(second)) }
        #expect(meter.bytesPerSecond == 0)
        meter.add(bytes: 10, at: 10)
        #expect(meter.bytesPerSecond == nil, "a smaller total starts over")
    }

    @Test func aTotalThatGrowsAReadAtATimeStillGivesTheSpeed() {
        // 320 KB/s delivered as 256 KiB reads, looked at ten times a second.
        var meter = PlayerSpeedMeter()
        for tick in 0...20 {
            let time = Double(tick) / 10
            meter.add(bytes: UInt64(time * 320_000 / 262_144) * 262_144, at: time)
        }
        #expect(abs((meter.bytesPerSecond ?? 0) - 320_000) < 320_000 * 0.15)
        // Nothing more arrives: it goes down, to nothing after three seconds.
        let total = UInt64(2 * 320_000 / 262_144) * 262_144
        for tick in 21...40 { meter.add(bytes: total, at: Double(tick) / 10) }
        #expect((meter.bytesPerSecond ?? 0) < 160_000)
        for tick in 41...60 { meter.add(bytes: total, at: Double(tick) / 10) }
        #expect(meter.bytesPerSecond == 0)
    }

    @Test func theSpeedIsWritten() {
        #expect(PlayerBuffering.speed(0) == "0 KB/s")
        #expect(PlayerBuffering.speed(320_400) == "320 KB/s")
        #expect(PlayerBuffering.speed(999_400) == "999 KB/s")
        #expect(PlayerBuffering.speed(999_600) == "1.0 MB/s")
        #expect(PlayerBuffering.speed(2_345_000) == "2.3 MB/s")
    }

    @Test func theRecordStillGetsTheSlowestRead() {
        // What the core answers: the longest since the last read by anyone.
        let reads: [(forRecord: Bool, slowest: UInt64)] = [
            (false, 40), (false, 900), (false, 0), (true, 15),
            (false, 7), (true, 0), (true, 33),
        ]
        var hold = SlowestReadHold()
        var recorded: [UInt64] = []
        for read in reads {
            if read.forRecord { recorded.append(hold.take(read.slowest)) } else { hold.note(read.slowest) }
        }
        // As if only the record had read: the longest of each stretch.
        #expect(recorded == [900, 7, 33])
    }

    @Test func aFileWithSoundOnlyTakesNoRoomForBadgesOnceItsTracksAreRead() {
        #expect(PlayerPicture.moving(tracksRead: false, albumArt: []))
        #expect(!PlayerPicture.moving(tracksRead: true, albumArt: []))
        #expect(!PlayerPicture.moving(tracksRead: true, albumArt: [true]))
        #expect(PlayerPicture.moving(tracksRead: true, albumArt: [true, false]))
    }

    @Test func theOpenCardClearsWhatItWouldCoverOnAPhone() {
        let layouts: [PlayerInfoPlace.Layout] = [.phoneSideways, .phoneUpright, .pad, .mac]
        #expect(layouts.map(\.cardHidesSubtitles) == [true, true, false, false])
        #expect(layouts.map(\.cardHidesMiddleKeys) == [true, false, false, false])
    }
}
