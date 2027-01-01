// What a quality badge says at each size and to a screen reader, and which of
// a list are shown where. The core decides which badges a file has and in what
// order; nothing here guesses them.
import Foundation

nonisolated enum QualityBadge: Codable, Hashable, Sendable {
    case uhd8k, uhd4k, qhd1440, hd1080, hd720, sd
    case hdr
    case dolbyVision, hdr10Plus, hdr10, hlg
    case dolbyAtmos, dtsX, trueHD, dtsHD
    case surround71, surround61, surround51
    case frameRate(UInt32)

    enum Group: Sendable { case resolution, dynamicRange, rangeFormat, sound, channels, frameRate }

    var group: Group {
        switch self {
        case .uhd8k, .uhd4k, .qhd1440, .hd1080, .hd720, .sd: .resolution
        case .hdr: .dynamicRange
        case .dolbyVision, .hdr10Plus, .hdr10, .hlg: .rangeFormat
        case .dolbyAtmos, .dtsX, .trueHD, .dtsHD: .sound
        case .surround71, .surround61, .surround51: .channels
        case .frameRate: .frameRate
        }
    }

    /// 4K and 8K are drawn solid.
    var isUltraHD: Bool { self == .uhd4k || self == .uhd8k }

    /// The full writing: the part that names it and, for some, a lighter rest.
    var parts: (name: String, detail: String?) {
        switch self {
        case .uhd8k: ("8K", "UHD")
        case .uhd4k: ("4K", "UHD")
        case .qhd1440: ("2K", "1440p")
        case .hd1080: ("HD", "1080p")
        case .hd720: ("HD", "720p")
        case .sd: ("SD", nil)
        case .hdr: ("HDR", nil)
        case .dolbyVision: ("Dolby Vision", nil)
        case .hdr10Plus: ("HDR10+", nil)
        case .hdr10: ("HDR10", nil)
        case .hlg: ("HLG", nil)
        case .dolbyAtmos: ("Dolby Atmos", nil)
        case .dtsX: ("DTS:X", nil)
        case .trueHD: ("TrueHD", nil)
        case .dtsHD: ("DTS-HD", nil)
        case .surround71: ("7.1", nil)
        case .surround61: ("6.1", nil)
        case .surround51: ("5.1", nil)
        case .frameRate(let fps): (String(fps), "FPS")
        }
    }

    var fullText: String {
        let parts = parts
        return parts.detail.map { "\(parts.name) \($0)" } ?? parts.name
    }

    /// The small size; `nil` where it is not written at all.
    var shortText: String? {
        switch self {
        case .uhd8k: "8K"
        case .uhd4k: "4K"
        case .qhd1440: "2K"
        case .hd1080, .hd720: "HD"
        case .sd: "SD"
        case .hdr: "HDR"
        case .dolbyVision: "DV"
        case .hdr10Plus: "HDR10+"
        case .hdr10: "HDR"
        case .hlg: "HLG"
        case .dolbyAtmos: "Atmos"
        case .dtsX: "DTS:X"
        case .trueHD, .dtsHD, .surround71, .surround61, .surround51, .frameRate: nil
        }
    }

    func spoken(locale: Locale) -> String {
        func text(_ key: String) -> String { L10n.string(key, locale: locale) }
        return switch self {
        case .uhd8k: text("quality.uhd8k")
        case .uhd4k: text("quality.uhd4k")
        case .qhd1440: text("quality.qhd1440")
        case .hd1080: text("quality.hd1080")
        case .hd720: text("quality.hd720")
        case .sd: text("quality.sd")
        case .dolbyVision: text("quality.dolbyVision")
        case .dolbyAtmos: text("quality.dolbyAtmos")
        case .trueHD: text("quality.trueHD")
        case .dtsHD: text("quality.dtsHD")
        case .hdr, .hdr10Plus, .hdr10, .hlg, .dtsX: fullText
        case .surround71, .surround61, .surround51:
            String(format: text("quality.channels"), locale: locale, fullText)
        case .frameRate(let fps):
            String(format: text("quality.frameRate"), locale: locale, Int64(fps))
        }
    }
}

/// How the picture's dynamic range is being put out while it plays.
nonisolated enum QualityOutput: Sendable {
    /// As HDR: the badge lights up.
    case hdr
    /// Converted to SDR: the badge goes grey and says so.
    case sdr
}

nonisolated enum QualityBadgeRules {
    /// Says HDR itself ahead of the formats. The core only names formats, and
    /// plain HDR10 is nothing more than HDR.
    static func withHDR(_ badges: [QualityBadge]) -> [QualityBadge] {
        guard let first = badges.firstIndex(where: { $0.group == .dynamicRange || $0.group == .rangeFormat })
        else { return badges }
        var result = badges.filter { $0 != .hdr && $0 != .hdr10 }
        result.insert(.hdr, at: first)
        return result
    }

    /// While playing only one format is put out, so only the first format
    /// badge stays.
    static func shown(_ badges: [QualityBadge], output: QualityOutput?) -> [QualityBadge] {
        guard output != nil, let first = badges.firstIndex(where: { $0.group == .rangeFormat })
        else { return badges }
        return badges.enumerated().compactMap { index, badge in
            badge.group != .rangeFormat || index == first ? badge : nil
        }
    }

    /// Lists of files have room for three: the resolution, HDR and its format.
    static func compact(_ badges: [QualityBadge]) -> [QualityBadge] {
        [QualityBadge.Group.resolution, .dynamicRange, .rangeFormat].compactMap { group in
            badges.first { $0.group == group }
        }
    }

    /// A poster only marks 4K or 8K, and HDR.
    static func poster(_ badges: [QualityBadge]) -> [QualityBadge] {
        compact(badges).filter { $0.isUltraHD || $0.group == .dynamicRange }
    }

    /// A version is titled by its badges. One without any goes by its file
    /// name, and this returns it.
    static func plainTitle(_ badges: [QualityBadge], fileName: String) -> String? {
        guard badges.isEmpty else { return nil }
        return fileName.isEmpty ? "—" : fileName
    }

    /// A group of badges read as one sentence.
    static func spoken(_ badges: [QualityBadge], output: QualityOutput? = nil, locale: Locale) -> String {
        let parts = shown(badges, output: output).map { badge -> String in
            let name = badge.spoken(locale: locale)
            guard badge.group == .dynamicRange, let output else { return name }
            let key = output == .hdr ? "quality.outputHDR" : "quality.outputSDR"
            return String(format: L10n.string(key, locale: locale), locale: locale, name)
        }
        return parts.joined(separator: L10n.string("quality.separator", locale: locale))
    }
}

/// Whether posters on the library wall carry a mark. Off unless chosen.
nonisolated enum PosterBadgeChoice: String, CaseIterable, Sendable {
    case off
    case uhdAndHDR

    static let key = "posterBadges"

    static func stored(in defaults: UserDefaults?) -> PosterBadgeChoice {
        defaults?.string(forKey: key).flatMap(PosterBadgeChoice.init) ?? .off
    }
}

#if DEBUG
/// Badges for the sample data of previews, screenshots and UI tests. The app
/// gets them from the core.
nonisolated enum SampleQuality {
    static func badges(fileName: String) -> [QualityBadge] {
        let words = Set(fileName.uppercased().split { !($0.isLetter || $0.isNumber || $0 == "+") }.map(String.init))
        var result: [QualityBadge] = []
        if words.contains("4320P") { result.append(.uhd8k) }
        if !words.isDisjoint(with: ["2160P", "4K", "4K60"]) { result.append(.uhd4k) }
        if words.contains("1080P") { result.append(.hd1080) }
        if words.contains("DV") { result.append(.dolbyVision) }
        if words.contains("HDR10+") { result.append(.hdr10Plus) }
        if words.contains("HDR") { result.append(.hdr10) }
        if words.contains("HLG") { result.append(.hlg) }
        return QualityBadgeRules.withHDR(result)
    }

    static func badges(metadata: FileMetadata) -> [QualityBadge] {
        var result: [QualityBadge] = []
        switch (metadata.width ?? 0, metadata.height ?? 0) {
        case (0, _), (_, 0): break
        case let (width, height) where width >= 3800 || height >= 2100: result.append(.uhd4k)
        case let (width, height) where width >= 2500 || height >= 1400: result.append(.qhd1440)
        case let (width, height) where width >= 1900 || height >= 1000: result.append(.hd1080)
        case let (width, height) where width >= 1200 || height >= 700: result.append(.hd720)
        default: result.append(.sd)
        }
        switch metadata.hdrFormat {
        case .dolbyVision: result.append(.dolbyVision)
        case .hdr10Plus: result.append(.hdr10Plus)
        case .hdr10: result.append(.hdr10)
        case .hlg: result.append(.hlg)
        case .sdr, nil: break
        }
        if metadata.audioCodec == "atmos" { result.append(.dolbyAtmos) }
        if metadata.audioChannels == 8 { result.append(.surround71) }
        if metadata.audioChannels == 6 { result.append(.surround51) }
        return QualityBadgeRules.withHDR(result)
    }

    /// The marks of the sample posters, by picture.
    static let posters: [String: [QualityBadge]] = [
        "fog": [.uhd4k, .dolbyVision], "route": [.uhd4k, .hdr10Plus], "garden": [.uhd8k, .hdr10],
        "crater": [.uhd4k, .dolbyVision], "signal": [.uhd4k, .dolbyVision], "gear": [.hd1080],
        "tunnel": [.uhd4k, .hdr10], "kite": [.hd1080, .hlg],
    ].mapValues(QualityBadgeRules.withHDR)
}
#endif
