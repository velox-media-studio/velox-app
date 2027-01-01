import Foundation

/// How the dynamic range badge under the title is drawn.
public nonisolated enum PlayerHdrTag: Equatable, Sendable {
    /// What the screen gets is not known yet.
    case pending
    /// Shown as HDR.
    case lit
    /// An HDR file shown as an ordinary picture.
    case converted

    /// Nil for a file that is not HDR.
    public static func of(sourceIsHdr: Bool, outputIsHdr: Bool?, screenShowsHdr: Bool) -> PlayerHdrTag? {
        guard sourceIsHdr else { return nil }
        guard let outputIsHdr else { return .pending }
        return outputIsHdr && screenShowsHdr ? .lit : .converted
    }
}

/// What the HDR row of the file information says after the format.
public enum PlayerHdrNote: Equatable, Sendable {
    case direct, noScreen, turnedOff, converted

    /// Nil while what the screen gets is not known.
    public static func of(outputIsHdr: Bool?, screenShowsHdr: Bool, passthrough: Bool) -> PlayerHdrNote? {
        guard let outputIsHdr else { return nil }
        if outputIsHdr && screenShowsHdr { return .direct }
        if !screenShowsHdr { return .noScreen }
        return passthrough ? .converted : .turnedOff
    }
}

/// Badges that do not fit on their line are left off from the right.
public enum PlayerBadgeFit {
    /// How many to try to show, most first. The first one always stays.
    public static func counts(of total: Int) -> [Int] {
        total > 0 ? Array((1...total).reversed()) : []
    }
}

/// How the values of the file information are written.
public enum PlayerInfoText {
    public static func codec(_ name: String) -> String {
        let known = [
            "hevc": "HEVC", "h265": "HEVC", "h264": "H.264", "av1": "AV1", "vp9": "VP9", "vp8": "VP8",
            "mpeg2video": "MPEG-2", "mpeg4": "MPEG-4", "vc1": "VC-1", "prores": "ProRes",
        ]
        return known[name.lowercased()] ?? name.uppercased()
    }

    /// The name of the system's decoder, from what the player calls it.
    public static func decoder(_ name: String) -> String {
        let base = name.lowercased().replacingOccurrences(of: "-copy", with: "")
        let known = [
            "videotoolbox": "VideoToolbox", "d3d11va": "D3D11VA", "vaapi": "VA-API", "mediacodec": "MediaCodec",
        ]
        return known[base] ?? name
    }

    /// The name of what the picture is drawn through, for the player's
    /// `gpu-context` value.
    public static func graphics(_ context: String) -> String {
        switch context {
        case "metal": "Metal"
        case "moltenvk": "MoltenVK"
        default: context
        }
    }

    /// The container, by the file's extension: the player gives MOV and MP4
    /// the same names. Without an extension, the player's first name.
    public static func container(extension ext: String, format: String?) -> String? {
        switch ext.lowercased() {
        case "mov": return "QuickTime"
        case "mp4", "m4v": return "MP4"
        case "mkv": return "Matroska"
        case "webm": return "WebM"
        case "avi": return "AVI"
        case "ts", "m2ts": return "MPEG-TS"
        case "wmv": return "WMV"
        case "": return format?.split(separator: ",").first.map { $0.uppercased() }
        default: return ext.uppercased()
        }
    }

    /// "23.976", "25", "59.94".
    public static func frameRate(_ fps: Double) -> String {
        var text = String(format: "%.3f", fps)
        while text.hasSuffix("0") { text.removeLast() }
        if text.hasSuffix(".") { text.removeLast() }
        return text
    }

    /// "62.4 Mbps", or "128 kbps" under a megabit.
    public static func bitrate(_ bitsPerSecond: UInt64) -> String {
        if bitsPerSecond < 999_500 { return String(format: "%.0f kbps", Double(bitsPerSecond) / 1000) }
        return String(format: "%.1f Mbps", Double(bitsPerSecond) / 1_000_000)
    }

    /// Fewer speakers than the file has channels, and only two.
    public static func playsAsStereo(file: UInt32?, output: UInt32?) -> Bool {
        guard let file, let output else { return false }
        return output == 2 && file > 2
    }

    /// A name inside a Chinese sentence: a space between it and the Chinese
    /// where it starts or ends with a Latin letter or a digit.
    public static func spaced(_ name: String, in locale: Locale) -> String {
        guard locale.language.languageCode?.identifier == "zh" else { return name }
        func latin(_ character: Character?) -> Bool {
            character.map { $0.isASCII && ($0.isLetter || $0.isNumber) } ?? false
        }
        return (latin(name.first) ? " " : "") + name + (latin(name.last) ? " " : "")
    }
}

/// The bit rate of the last minute, one value a second.
public struct PlayerBitrateHistory: Equatable, Sendable {
    public static let length = 60
    public private(set) var values: [UInt64] = []

    public init() {}

    public mutating func add(_ value: UInt64) {
        values.append(value)
        if values.count > Self.length { values.removeFirst(values.count - Self.length) }
    }

    /// Where the curve goes, both from 0 to 1, y downwards. The newest value is
    /// at the right edge; the highest sits a little below the top. Empty until
    /// there are two values to join.
    public var points: [(x: Double, y: Double)] {
        guard values.count > 1, let top = values.max(), top > 0 else { return [] }
        let first = Self.length - values.count
        return values.enumerated().map { index, value in
            (Double(first + index) / Double(Self.length - 1), 1 - Double(value) / Double(top) * 0.9)
        }
    }
}

/// Which file the numbers on screen belong to.
public struct PlayerFileGate: Equatable, Sendable {
    public private(set) var item: String?
    public private(set) var loading = false

    public init() {}

    /// True when what was read so far has to go: another file, or one that is
    /// still loading.
    public mutating func follow(item: String?, loading: Bool) -> Bool {
        let stale = item != self.item || loading
        self.item = item
        self.loading = loading
        return stale
    }

    /// Whether an answer asked for about `item` is still about the file.
    public func accepts(_ item: String?) -> Bool { item == self.item && !loading }
}

/// A panel and the file information card: only one of them is open.
public struct PlayerSideSurfaces<Panel: Equatable & Sendable>: Equatable, Sendable {
    public private(set) var panel: Panel?
    public private(set) var info = false

    public init(panel: Panel? = nil, info: Bool = false) {
        self.panel = panel
        self.info = info && panel == nil
    }

    public mutating func setPanel(_ panel: Panel?) {
        self.panel = panel
        if panel != nil { info = false }
    }

    public mutating func setInfo(_ open: Bool) {
        info = open
        if open { panel = nil }
    }
}

/// Where the file information card goes: under the title, at the left.
public struct PlayerInfoPlace: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var maxHeight: Double
    public var twoColumns: Bool

    public enum Layout: Sendable {
        case phoneSideways, phoneUpright, pad, mac

        /// On a phone the open card leaves no room for subtitles.
        public var cardHidesSubtitles: Bool { self == .phoneSideways || self == .phoneUpright }
        /// Held sideways it also lies over the three middle keys.
        public var cardHidesMiddleKeys: Bool { self == .phoneSideways }
    }

    /// `headerTop` is where the title bar starts; `safeLeading` the lower limit
    /// of a sideways phone's margin.
    public static func of(
        _ layout: Layout, width: Double, height: Double, safeLeading: Double, headerTop: Double
    ) -> PlayerInfoPlace {
        let (x, designed, wanted): (Double, Double, Double) = switch layout {
        case .phoneSideways: (max(58, safeLeading), 66, 520)
        case .phoneUpright: (12, 106, width - 24)
        case .pad: (36, 96, 370)
        case .mac: (24, 92, 340)
        }
        // Lower where the title bar itself starts lower.
        let y = max(designed, headerTop + 52)
        let tall = layout == .phoneUpright ? min(height - 140, height - y - 12) : height - y - 12
        return PlayerInfoPlace(
            x: x, y: y, width: min(wanted, width - x - 12), maxHeight: max(tall, 0),
            twoColumns: layout == .phoneSideways)
    }
}

/// The line that says a network file is waiting for data.
public enum PlayerBuffering {
    /// Counted from when the waiting starts, not from when the spinner shows.
    public static let delay = 2.0

    public static func says(network: Bool, waiting: Bool, waited: Double) -> Bool {
        network && waiting && waited >= delay
    }

    /// "320 KB/s", "1.2 MB/s"; 1 MB is 1000 KB.
    public static func speed(_ bytesPerSecond: Double) -> String {
        let kilobytes = (max(bytesPerSecond, 0) / 1000).rounded()
        if kilobytes < 1000 { return "\(Int(kilobytes)) KB/s" }
        return String(format: "%.1f MB/s", bytesPerSecond / 1_000_000)
    }
}

/// How fast the source delivers, over the last three seconds.
public struct PlayerSpeedMeter: Equatable, Sendable {
    public static let window = 3.0
    private struct Sample: Equatable {
        var time: Double
        var bytes: UInt64
    }
    private var samples: [Sample] = []

    public init() {}

    /// `bytes` is the running total of what was read from the source.
    public mutating func add(bytes: UInt64, at time: Double) {
        // A total that went down is another file's: start over.
        if let last = samples.last, bytes < last.bytes { samples = [] }
        samples.append(Sample(time: time, bytes: bytes))
        // A little slack, so that a tick that came late still has three seconds.
        samples.removeAll { $0.time < time - Self.window - 0.25 }
    }

    /// Nil until there are two readings to compare. The total grows a whole
    /// read at a time, so the speed is taken from one step of it to another: a
    /// short stretch cut anywhere else is out by most of a read.
    public var bytesPerSecond: Double? {
        guard let first = samples.first, let last = samples.last, last.time > first.time else { return nil }
        let steps = samples.indices.dropFirst().filter { samples[$0].bytes > samples[$0 - 1].bytes }
        guard steps.count > 1, let start = steps.first.map({ samples[$0] }), let end = steps.last.map({ samples[$0] }),
              end.time > start.time
        else { return Double(last.bytes - first.bytes) / (last.time - first.time) }
        let usual = (end.time - start.time) / Double(steps.count - 1)
        // A next step that is well overdue means it has slowed down.
        let until = last.time - end.time > max(usual * 1.5, 0.5) ? last.time : end.time
        return Double(end.bytes - start.bytes) / (until - start.time)
    }
}

/// The core's longest read starts over every time it is read. Whoever reads
/// keeps it here, so that the playback record still gets it.
public struct SlowestReadHold: Equatable, Sendable {
    private var held: UInt64 = 0

    public init() {}

    /// A reading taken for something else than the record.
    public mutating func note(_ slowest: UInt64) { held = max(held, slowest) }

    /// The record's own reading: the longest since its last one.
    public mutating func take(_ slowest: UInt64) -> UInt64 {
        defer { held = 0 }
        return max(held, slowest)
    }

    public mutating func reset() { held = 0 }
}

public enum PlayerPicture {
    /// Whether the file shows a moving picture, from the album-art mark of each
    /// of its video tracks. Until the tracks are read it is taken to.
    public static func moving(tracksRead: Bool, albumArt: [Bool]) -> Bool {
        !tracksRead || albumArt.contains(false)
    }
}
