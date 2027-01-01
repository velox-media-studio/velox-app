import Foundation

/// The parts of the playback record that need neither Metal nor the player.

/// When a frame reached the screen. `startsRun` marks the first one after a
/// stop, so the time since the frame before it is not an interval.
nonisolated struct FrameTime: Equatable, Sendable {
    var time: Double
    var startsRun: Bool
}

/// Presentation times in a buffer of fixed size. Frames arrive on the player's
/// threads; adding one takes a lock and allocates nothing.
nonisolated final class FrameTimes: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private let slots: UnsafeMutableBufferPointer<FrameTime>
    private var count = 0
    private var startsRun = true
    private var accepting = true

    init(capacity: Int = 4096) {
        self.capacity = capacity
        slots = .allocate(capacity: capacity)
        slots.initialize(repeating: FrameTime(time: 0, startsRun: true))
    }

    deinit { slots.deallocate() }

    /// A time of zero means the frame never reached the screen.
    func add(_ time: Double) {
        guard time > 0 else { return }
        lock.lock()
        defer { lock.unlock() }
        guard accepting, count < capacity else { return }
        slots[count] = FrameTime(time: time, startsRun: startsRun)
        count += 1
        startsRun = false
    }

    /// Frames are ignored while playback is not running. Running again, or a
    /// call to `restart`, begins a new run.
    func setRunning(_ running: Bool) {
        lock.lock()
        defer { lock.unlock() }
        if running != accepting { startsRun = true }
        accepting = running
    }

    func restart() {
        lock.lock()
        startsRun = true
        lock.unlock()
    }

    /// Forgets what was collected, as for another file or speed.
    func clear() {
        lock.lock()
        count = 0
        startsRun = true
        lock.unlock()
    }

    /// What was collected since the last call. The run goes on.
    func drain() -> [FrameTime] {
        lock.lock()
        defer { lock.unlock() }
        let frames = Array(slots[0..<count])
        count = 0
        return frames
    }
}

/// How evenly frames reached the screen.
nonisolated struct PacingStats: Codable, Equatable, Sendable {
    /// Bins of 1/120 s: one to twelve, and everything longer.
    static let binCount = 13

    var frames = 0
    var intervals = 0
    var meanMs = 0.0
    var maxMs = 0.0
    /// Intervals longer than one and a half times what was expected.
    var late = 0
    var stdDevMs = 0.0
    var expectedMs: Double?
    var bins = Array(repeating: 0, count: PacingStats.binCount)

    init() {}

    /// The screen cannot show frames faster than `screenHz`.
    init(times: [FrameTime], fps: Double?, speed: Double, screenHz: Int) {
        frames = times.count
        var lengths: [Double] = []
        lengths.reserveCapacity(times.count)
        for index in times.indices.dropFirst() where !times[index].startsRun {
            let length = times[index].time - times[index - 1].time
            if length > 0 { lengths.append(length) }
        }
        var expected: Double?
        if let fps, fps > 0, speed > 0 {
            let fastest = screenHz > 0 ? 1 / Double(screenHz) : 0
            expected = max(1 / (fps * speed), fastest)
        }
        expectedMs = expected.map { $0 * 1000 }
        intervals = lengths.count
        guard !lengths.isEmpty else { return }
        let mean = lengths.reduce(0, +) / Double(lengths.count)
        let variance = lengths.reduce(0) { $0 + ($1 - mean) * ($1 - mean) } / Double(lengths.count)
        meanMs = mean * 1000
        maxMs = (lengths.max() ?? 0) * 1000
        stdDevMs = variance.squareRoot() * 1000
        for length in lengths {
            if let expected, length > expected * 1.5 { late += 1 }
            let cells = Int(min((length * 120).rounded(), Double(Self.binCount)))
            bins[max(cells, 1) - 1] += 1
        }
    }
}

/// One line of the record. It holds nothing that names a film or where it is
/// kept.
nonisolated struct PlaybackRecordLine: Codable, Equatable, Sendable {
    var seconds = 0.0
    var appVersion = ""
    var screenHz = 0
    var lowPower = false
    var thermal = ""
    var memoryMB: Double?
    var cpuPercent: Double?
    var speed = 1.0
    var pacing = PacingStats()
    /// Values read from the player, under the player's own names.
    var player: [String: String] = [:]
    var bitDepth: Int?
    var link: LinkRecord?
    /// How far above plain white the screen can go and goes now; 1 is none.
    var screenPotentialEDR: Double?
    var screenCurrentEDR: Double?
    /// The dynamic range badge: "none", "pending", "lit" or "converted".
    var hdrTag: String?
}

/// How the data arrived since the line before: numbers and states only.
nonisolated struct LinkRecord: Codable, Equatable, Sendable {
    var status = ""
    var connection = ""
    var seeking = false
    var background = false
    var networkChanges = 0
    var bytesRead: UInt64 = 0
    var requests: UInt64 = 0
    var slowestMs: UInt64 = 0
    var timeouts: UInt64 = 0
    var reconnects: UInt64 = 0
    var reconnectMs: UInt64 = 0
    var wastedBytes: UInt64 = 0
    /// As things stand, not counted since the line before: bytes per second of
    /// the source and of each connection, and their number.
    var speed: UInt64 = 0
    var lanes: UInt32 = 0
    var laneSpeeds: [UInt64] = []
    /// The total speed before and after the last extra connection was tried.
    var trialBefore: UInt64 = 0
    var trialAfter: UInt64 = 0
    var rttMs: UInt64 = 0
    /// How long the last wait for data took to recover.
    var waitedMs: UInt64 = 0

    /// Something was read, waited for or lost.
    var sawActivity: Bool {
        networkChanges > 0 || requests > 0 || bytesRead > 0 || timeouts > 0 || reconnects > 0
    }
}

/// The source's counters run on from the open; a line wants what they grew by.
/// Used only on the player's queue.
nonisolated final class LinkTotals: @unchecked Sendable {
    private var opened: UInt64?
    private var previous: [UInt64] = []

    /// `totals` in a fixed order; a counter that went back started over.
    func grown(_ totals: [UInt64], openId: UInt64) -> [UInt64] {
        if opened != openId {
            opened = openId
            previous = []
        }
        let before = previous
        previous = totals
        return totals.enumerated().map { index, total in
            let old = index < before.count ? before[index] : 0
            return total >= old ? total - old : total
        }
    }
}

nonisolated enum PlaybackRecordRules {
    static let maximumBytes = 2 * 1024 * 1024

    /// Everything read from the player for a line. None of these name the
    /// file, its path or its source.
    static let properties = [
        "video-format", "current-tracks/video/codec-profile", "video-params/w", "video-params/h",
        "video-params/pixelformat", "video-params/hw-pixelformat", "container-fps",
        "estimated-vf-fps", "hwdec-current", "frame-drop-count", "decoder-frame-drop-count",
        "mistimed-frame-count", "vo-delayed-frame-count", "avsync", "demuxer-cache-duration",
        "cache-speed", "paused-for-cache", "audio-codec-name", "audio-params/channel-count",
        "audio-params/samplerate", "sid", "current-tracks/sub/codec", "current-gpu-context",
        "video-params/gamma", "video-params/primaries", "video-params/sig-peak",
        "video-target-params/gamma", "video-target-params/primaries",
        // Show whether the core switched to light rendering.
        "scale", "hdr-compute-peak",
    ]

    /// The badge as the player page draws it.
    static func hdrTag(sourceIsHdr: Bool, outputIsHdr: Bool?, screenShowsHdr: Bool) -> String {
        switch PlayerHdrTag.of(
            sourceIsHdr: sourceIsHdr, outputIsHdr: outputIsHdr, screenShowsHdr: screenShowsHdr) {
        case .lit: "lit"
        case .converted: "converted"
        case .pending: "pending"
        case nil: "none"
        }
    }

    /// Bits per sample, from the name of a pixel format such as `yuv420p10` or
    /// `p010`.
    static func bitDepth(pixelFormat: String?) -> Int? {
        guard var name = pixelFormat?.lowercased(), !name.isEmpty else { return nil }
        if name.hasSuffix("le") || name.hasSuffix("be") { name.removeLast(2) }
        for depth in [10, 12, 16] {
            if name.hasSuffix("p\(depth)") || name.hasSuffix("p0\(depth)")
                || name.hasSuffix("p2\(depth)") || name.hasSuffix("p4\(depth)") {
                return depth
            }
        }
        return 8
    }

    /// Adds one line to the file, starting it over when it would pass `limit`.
    static func append(_ line: PlaybackRecordLine, to file: URL, limit: Int = maximumBytes) throws {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        var data = try encoder.encode(line)
        data.append(0x0A)
        let size = (try? FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int) ?? nil
        guard let size, size + data.count <= limit else {
            try data.write(to: file)
            return
        }
        let handle = try FileHandle(forWritingTo: file)
        defer { try? handle.close() }
        try handle.seekToEnd()
        try handle.write(contentsOf: data)
    }
}
