import Foundation

nonisolated enum L10n {
    #if SWIFT_PACKAGE
    private static let strings = Bundle.module
    #else
    private static let strings = Bundle.main
    #endif

    /// One bundle per language, found once: rows of a list ask for many strings.
    private static let languages: [String: Bundle] = Dictionary(uniqueKeysWithValues: ["zh-Hans", "en"].compactMap { folder in
        // SwiftPM lowercases folder names, which matters on case-sensitive file systems.
        let path = strings.path(forResource: folder, ofType: "lproj")
            ?? strings.path(forResource: folder.lowercased(), ofType: "lproj")
        return path.flatMap(Bundle.init(path:)).map { (folder, $0) }
    })

    static func string(_ key: String, locale: Locale, table: String = "Localizable") -> String {
        let folder = locale.identifier.lowercased().hasPrefix("zh") ? "zh-Hans" : "en"
        if let bundle = languages[folder] {
            let value = bundle.localizedString(forKey: key, value: nil, table: table)
            if value != key { return value }
        }
        return strings.localizedString(forKey: key, value: key, table: table)
    }

    static func template(_ key: String, locale: Locale) -> String {
        string(key, locale: locale)
    }
}

enum VeloxFormat {
    nonisolated static func clock(seconds: UInt64) -> String {
        let total = Int(seconds)
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        if h > 0 {
            return String(format: "%d:%02d:%02d", h, m, s)
        }
        return String(format: "%d:%02d", m, s)
    }

    nonisolated static func clock(milliseconds: UInt64) -> String {
        clock(seconds: milliseconds / 1000)
    }

    static func durationText(seconds: UInt64, locale: Locale) -> String {
        let totalMinutes = max(1, Int((Double(seconds) / 60.0).rounded()))
        let h = totalMinutes / 60
        let m = totalMinutes % 60
        if h > 0 {
            let template = L10n.template("format.hoursMinutes", locale: locale)
            return String(format: template, locale: locale, Int64(h), Int64(m))
        }
        let template = L10n.template("format.minutes", locale: locale)
        return String(format: template, locale: locale, Int64(m))
    }

    static func durationText(milliseconds: UInt64, locale: Locale) -> String {
        durationText(seconds: milliseconds / 1000, locale: locale)
    }

    static func remainingText(seconds: UInt64, locale: Locale) -> String {
        let total = Int(seconds)
        if total < 60 {
            let template = L10n.template("format.remaining.seconds", locale: locale)
            return String(format: template, locale: locale, Int64(max(total, 1)))
        }
        let totalMinutes = Int((Double(total) / 60.0).rounded(.up))
        let h = totalMinutes / 60
        let m = totalMinutes % 60
        if h > 0 {
            let template = L10n.template("format.remaining.hoursMinutes", locale: locale)
            return String(format: template, locale: locale, Int64(h), Int64(m))
        }
        let template = L10n.template("format.remaining.minutes", locale: locale)
        return String(format: template, locale: locale, Int64(totalMinutes))
    }

    static func remainingText(milliseconds: UInt64, locale: Locale) -> String {
        remainingText(seconds: (milliseconds + 999) / 1000, locale: locale)
    }

    static func fileSize(bytes: UInt64, locale: Locale) -> String {
        let value = Double(bytes)
        let (scaled, unit): (Double, String)
        if value >= 1_000_000_000 {
            (scaled, unit) = (value / 1_000_000_000, "GB")
        } else if value >= 1_000_000 {
            (scaled, unit) = (value / 1_000_000, "MB")
        } else if value >= 1_000 {
            (scaled, unit) = (value / 1_000, "KB")
        } else {
            return "\(bytes) B"
        }
        let rounded = (scaled * 10).rounded() / 10
        let formatter = NumberFormatter()
        formatter.locale = locale
        formatter.numberStyle = .decimal
        formatter.usesGroupingSeparator = false
        formatter.maximumFractionDigits = 1
        formatter.minimumFractionDigits = 0
        let number = formatter.string(from: NSNumber(value: rounded)) ?? String(format: "%.1f", rounded)
        return "\(number) \(unit)"
    }

    static func episodeNumber(_ number: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.episode", locale: locale)
        return String(format: template, locale: locale, Int64(number))
    }

    static func seasonNumber(_ number: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.season", locale: locale)
        return String(format: template, locale: locale, Int64(number))
    }

    static func seasonDisplayName(number: UInt32, title: String?, locale: Locale) -> String {
        if let title, !title.isEmpty { return title }
        if number == 0 { return L10n.string("format.specials", locale: locale) }
        return seasonNumber(number, locale: locale)
    }

    static func seasonCount(_ count: Int, locale: Locale) -> String {
        if count == 1 {
            return L10n.template("format.seasonCount.one", locale: locale)
        }
        let template = L10n.template("format.seasonCount.other", locale: locale)
        return String(format: template, locale: locale, Int64(count))
    }

    static func episodeTitle(number: UInt32, title: String, locale: Locale) -> String {
        let template = L10n.template("format.episodeTitle", locale: locale)
        return String(format: template, locale: locale, Int64(number), title)
    }

    static func resumeFrom(_ time: String, locale: Locale) -> String {
        let template = L10n.template("format.resumeFrom", locale: locale)
        return String(format: template, locale: locale, time)
    }

    static func resumeEpisode(_ number: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.resumeEpisode", locale: locale)
        return String(format: template, locale: locale, Int64(number))
    }
}

enum VeloxSpec {
    static func resolutionLabel(width: UInt32?, height: UInt32?) -> String? {
        guard let width = width.flatMap({ $0 > 0 ? $0 : nil }),
              let height = height.flatMap({ $0 > 0 ? $0 : nil }) else { return nil }
        if width >= 3800 || height >= 2100 { return "4K" }
        if width >= 2500 || height >= 1400 { return "1440p" }
        if width >= 1900 || height >= 1000 { return "1080p" }
        if width >= 1200 || height >= 700 { return "720p" }
        return "SD"
    }

    static func channelLabel(_ channels: UInt32?, locale: Locale) -> String? {
        guard let channels, channels > 0 else { return nil }
        switch channels {
        case 1: return L10n.string("format.channels.mono", locale: locale)
        case 2: return L10n.string("format.channels.stereo", locale: locale)
        case 6: return "5.1"
        case 7: return "6.1"
        case 8: return "7.1"
        default:
            let template = L10n.template("format.channels.count", locale: locale)
            return String(format: template, locale: locale, Int64(channels))
        }
    }

    static func hdrLabel(_ hdr: HdrFormat?, locale: Locale) -> String? {
        switch hdr {
        case .dolbyVision: return L10n.string("spec.dolbyVision", locale: locale)
        case .hdr10: return "HDR10"
        case .hdr10Plus: return "HDR10+"
        case .hlg: return "HLG"
        case .sdr, .none: return nil
        }
    }

    static func specLabels(for metadata: FileMetadata, locale: Locale) -> [String] {
        var labels: [String] = []
        if let resolution = resolutionLabel(width: metadata.width, height: metadata.height) {
            labels.append(resolution)
        }
        if let hdr = hdrLabel(metadata.hdrFormat, locale: locale) {
            labels.append(hdr)
        }
        if metadata.audioCodec?.lowercased() == "atmos" {
            labels.append(L10n.string("spec.atmos", locale: locale))
        } else if let channels = channelLabel(metadata.audioChannels, locale: locale) {
            labels.append(channels)
        }
        return labels
    }

    static func versionTitle(for metadata: FileMetadata, fileName: String? = nil, locale: Locale) -> String {
        if let resolution = resolutionLabel(width: metadata.width, height: metadata.height) {
            if let hdr = hdrLabel(metadata.hdrFormat, locale: locale) {
                return "\(resolution) \(hdr)"
            }
            return resolution
        }
        if let fileName, !fileName.isEmpty { return fileName }
        return "—"
    }

    static func audioCodecLabel(_ codec: String?, locale: Locale) -> String? {
        guard let codec, !codec.isEmpty else { return nil }
        switch codec.lowercased() {
        case "atmos": return "Dolby Atmos"
        case "ac3": return "AC-3"
        case "eac3": return "E-AC-3"
        case "aac": return "AAC"
        case "dts": return "DTS"
        case "truehd": return "TrueHD"
        case "flac": return "FLAC"
        default: return codec.uppercased()
        }
    }

    static func videoCodecLabel(_ codec: String?) -> String? {
        guard let codec, !codec.isEmpty else { return nil }
        switch codec.lowercased() {
        case "hevc", "h265": return "HEVC"
        case "h264", "avc": return "H.264"
        case "av1": return "AV1"
        case "vp9": return "VP9"
        default: return codec.uppercased()
        }
    }

    static func heroTitleSize(for text: String, compact: Bool, bodySize: CGFloat, scale: CGFloat = 1) -> CGFloat {
        let clamped = min(1.2, max(1, scale))
        return max(titleSize(for: text, compact: compact) * clamped, bodySize * 1.15)
    }

    static func titleSize(for text: String, compact: Bool) -> CGFloat {
        let units = text.reduce(CGFloat.zero) { partial, character in
            partial + (isCJK(character) ? 1 : 0.55)
        }
        let count = Int(ceil(units))
        switch count {
        case ...2: return compact ? 85 : 95
        case 3...4: return compact ? 64 : 71
        case 5: return compact ? 55 : 62
        case 6...10: return compact ? 47 : 53
        default: return compact ? 36 : 44
        }
    }

    private static func isCJK(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first?.value else { return false }
        return (0x2E80...0x9FFF).contains(scalar) || (0xF900...0xFAFF).contains(scalar)
            || (0x3040...0x30FF).contains(scalar) || (0xAC00...0xD7AF).contains(scalar)
    }
}

extension VeloxFormat {
    static func unbreakable(_ text: String) -> String {
        var result = ""
        for character in text {
            result.append(character)
            if character != " " {
                result.append("\u{2060}")
            } else {
                result.append("\u{00A0}")
            }
        }
        return result
    }

    static func playEpisode(_ number: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.playEpisode", locale: locale)
        return String(format: template, locale: locale, Int64(number))
    }

    static func replayEpisode(_ number: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.replayEpisode", locale: locale)
        return String(format: template, locale: locale, Int64(number))
    }

    static func seasonEpisode(season: UInt32, episode: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.seasonEpisode", locale: locale)
        return String(format: template, locale: locale, Int64(season), Int64(episode))
    }

    static func resumeSeasonEpisode(season: UInt32, episode: UInt32, locale: Locale) -> String {
        let template = L10n.template("format.resumeSeasonEpisode", locale: locale)
        return String(format: template, locale: locale, Int64(season), Int64(episode))
    }
}
