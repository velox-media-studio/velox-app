import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Playback pacing")
struct PlaybackPacingTests {
    /// Frames at the given numbers of 1/120 s after one another.
    private func times(_ cells: [Int]) -> [FrameTime] {
        var now = 100.0
        var frames = [FrameTime(time: now, startsRun: true)]
        for count in cells {
            now += Double(count) / 120
            frames.append(FrameTime(time: now, startsRun: false))
        }
        return frames
    }

    private func close(_ a: Double, _ b: Double) -> Bool { abs(a - b) < 0.001 }

    @Test("24 frames on a 120 Hz screen take five cells each")
    func even() {
        let stats = PacingStats(times: times(Array(repeating: 5, count: 24)), fps: 24, speed: 1, screenHz: 120)
        #expect(stats.frames == 25)
        #expect(stats.intervals == 24)
        #expect(close(stats.meanMs, 1000.0 / 24))
        #expect(close(stats.maxMs, 1000.0 / 24))
        #expect(close(stats.stdDevMs, 0))
        #expect(stats.late == 0)
        #expect(stats.bins[4] == 24)
    }

    @Test("24 frames on a 60 Hz screen alternate between two and three refreshes")
    func alternating() {
        let cells = (0..<24).map { $0.isMultiple(of: 2) ? 4 : 6 }
        let stats = PacingStats(times: times(cells), fps: 24, speed: 1, screenHz: 60)
        #expect(close(stats.meanMs, 1000.0 / 24))
        #expect(close(stats.maxMs, 50))
        #expect(close(stats.stdDevMs, 1000.0 / 120))
        #expect(stats.late == 0)
        #expect(stats.bins[3] == 12)
        #expect(stats.bins[5] == 12)
    }

    @Test("A missed frame is one late interval")
    func dropped() {
        let stats = PacingStats(times: times([5, 5, 10, 5]), fps: 24, speed: 1, screenHz: 120)
        #expect(stats.late == 1)
        #expect(stats.bins[9] == 1)
        #expect(close(stats.maxMs, 1000.0 / 12))
    }

    @Test("Speed shortens the expected interval")
    func faster() {
        // 36 frames a second: three and a third cells each.
        let stats = PacingStats(times: times([3, 3, 4, 3, 3, 4, 7]), fps: 24, speed: 1.5, screenHz: 120)
        #expect(close(stats.expectedMs ?? 0, 1000.0 / 36))
        #expect(stats.late == 1)
        #expect(stats.bins[2] == 4)
        #expect(stats.bins[3] == 2)
    }

    @Test("A screen slower than the film sets the expected interval")
    func screenLimit() {
        let stats = PacingStats(times: times([2, 2]), fps: 60, speed: 2, screenHz: 60)
        #expect(close(stats.expectedMs ?? 0, 1000.0 / 60))
        #expect(stats.late == 0)
    }

    @Test("Very long intervals share the last bin")
    func longOnes() {
        let stats = PacingStats(times: times([12, 13, 600]), fps: 24, speed: 1, screenHz: 120)
        #expect(stats.bins[11] == 1)
        #expect(stats.bins[12] == 2)
    }

    @Test("Without a frame rate nothing is late")
    func unknownRate() {
        let stats = PacingStats(times: times([60]), fps: nil, speed: 1, screenHz: 120)
        #expect(stats.intervals == 1)
        #expect(stats.late == 0)
        #expect(stats.expectedMs == nil)
    }

    @Test("A pause is not an interval")
    func pause() {
        let frames = FrameTimes(capacity: 16)
        frames.add(1)
        frames.add(1 + 1.0 / 24)
        frames.setRunning(false)
        frames.add(3)
        frames.setRunning(true)
        frames.add(9)
        frames.add(9 + 1.0 / 24)
        let stats = PacingStats(times: frames.drain(), fps: 24, speed: 1, screenHz: 120)
        #expect(stats.frames == 4)
        #expect(stats.intervals == 2)
        #expect(stats.late == 0)
        #expect(close(stats.maxMs, 1000.0 / 24))
    }

    @Test("The buffer keeps its size, skips unshown frames and can start over")
    func buffer() {
        let frames = FrameTimes(capacity: 3)
        frames.add(0)
        for index in 1...5 { frames.add(Double(index)) }
        #expect(frames.drain().map(\.time) == [1, 2, 3])
        // The run goes on across a drain.
        frames.add(6)
        #expect(frames.drain() == [FrameTime(time: 6, startsRun: false)])
        frames.restart()
        frames.add(7)
        #expect(frames.drain() == [FrameTime(time: 7, startsRun: true)])
        frames.add(8)
        frames.clear()
        #expect(frames.drain().isEmpty)
    }

    @Test("Bit depth follows the pixel format")
    func depth() {
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: "yuv420p") == 8)
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: "nv12") == 8)
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: "yuv420p10le") == 10)
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: "p010") == 10)
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: "yuv420p12") == 12)
        #expect(PlaybackRecordRules.bitDepth(pixelFormat: nil) == nil)
    }

    @Test("A line keeps the connections and what trying another gave")
    func connections() throws {
        var link = LinkRecord()
        link.speed = 700_000
        link.lanes = 2
        link.laneSpeeds = [350_000, 350_000]
        link.trialBefore = 350_000
        link.trialAfter = 700_000
        link.rttMs = 45
        link.waitedMs = 4_000
        var line = PlaybackRecordLine()
        line.link = link
        let data = try JSONEncoder().encode(line)
        #expect(try JSONDecoder().decode(PlaybackRecordLine.self, from: data).link == link)
        #expect(!link.sawActivity)
    }

    @Test("The file starts over when it is full")
    func rotation() throws {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).jsonl")
        defer { try? FileManager.default.removeItem(at: file) }
        var line = PlaybackRecordLine()
        try PlaybackRecordRules.append(line, to: file)
        let one = try Data(contentsOf: file).count
        try PlaybackRecordRules.append(line, to: file, limit: one * 2)
        #expect(try Data(contentsOf: file).count == one * 2)
        line.seconds = 1
        try PlaybackRecordRules.append(line, to: file, limit: one * 2)
        let rows = try String(contentsOf: file, encoding: .utf8).split(separator: "\n")
        #expect(rows.count == 1)
        #expect(try JSONDecoder().decode(PlaybackRecordLine.self, from: Data(rows[0].utf8)) == line)
    }

    @Test func theRecordSaysWhatHappensToHdr() throws {
        for name in [
            "video-params/gamma", "video-params/primaries", "video-params/sig-peak",
            "video-target-params/gamma", "video-target-params/primaries",
        ] {
            #expect(PlaybackRecordRules.properties.contains(name))
        }
        var line = PlaybackRecordLine()
        line.screenPotentialEDR = 2
        line.screenCurrentEDR = 1.5
        line.hdrTag = "lit"
        let read = try JSONDecoder().decode(PlaybackRecordLine.self, from: JSONEncoder().encode(line))
        #expect(read == line)
    }

    @Test func theRecordedBadgeFollowsThePlayerPage() {
        func tag(_ source: Bool, _ output: Bool?, _ screen: Bool) -> String {
            PlaybackRecordRules.hdrTag(sourceIsHdr: source, outputIsHdr: output, screenShowsHdr: screen)
        }
        #expect(tag(false, true, true) == "none")
        #expect(tag(true, nil, true) == "pending")
        #expect(tag(true, true, true) == "lit")
        #expect(tag(true, true, false) == "converted")
        #expect(tag(true, false, true) == "converted")
    }
}
