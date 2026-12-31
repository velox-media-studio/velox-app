import Foundation

/// The HDR tag beside the resolution under the title.
public enum PlayerHdrTag: Equatable, Sendable {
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

public enum PlayerTag: Equatable, Sendable {
    case resolution, hdr, atmos

    /// The rows to try, widest first: atmos is dropped first, then the
    /// resolution, and HDR stays to the last. Empty when there is nothing to show.
    public static func rows(resolution: Bool, hdr: Bool, atmos: Bool) -> [[PlayerTag]] {
        var tags: [PlayerTag] = []
        if resolution { tags.append(.resolution) }
        if hdr { tags.append(.hdr) }
        if atmos { tags.append(.atmos) }
        guard !tags.isEmpty else { return [] }
        var rows = [tags]
        for drop in [PlayerTag.atmos, .resolution] where tags.count > 1 {
            guard let index = tags.firstIndex(of: drop) else { continue }
            tags.remove(at: index)
            rows.append(tags)
        }
        return rows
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

    /// The container, from the player's list of names for it.
    public static func container(_ format: String) -> String {
        let names = format.lowercased().split(separator: ",").map(String.init)
        if names.contains("matroska") || names.contains("mkv") { return "Matroska" }
        if names.contains("mp4") { return "MP4" }
        if names.contains("webm") { return "WebM" }
        if names.contains("mpegts") { return "MPEG-TS" }
        return (names.first ?? format).uppercased()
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

/// Where the file information card goes: under the title, at the left.
public struct PlayerInfoPlace: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var maxHeight: Double
    public var twoColumns: Bool

    public enum Layout: Sendable { case phoneSideways, phoneUpright, pad, mac }

    /// `headerTop` is where the title bar starts; `takenRight` and `takenBottom`
    /// are what an open panel covers. Nil when the card does not fit beside it.
    public static func of(
        _ layout: Layout, width: Double, height: Double, leading: Double, headerTop: Double,
        takenRight: Double, takenBottom: Double
    ) -> PlayerInfoPlace? {
        let y = headerTop + (layout == .pad ? 60 : layout == .mac ? 68 : 52)
        let wanted: Double = switch layout {
        case .phoneSideways: 520
        case .phoneUpright: width - leading * 2
        case .pad: 370
        case .mac: 340
        }
        let room = width - leading - (takenRight > 0 ? takenRight + 10 : leading)
        let tall = height - y - takenBottom - 12
        guard wanted <= room + 0.5, tall >= 180 else { return nil }
        return PlayerInfoPlace(
            x: leading, y: y, width: wanted, maxHeight: tall, twoColumns: layout == .phoneSideways)
    }
}
