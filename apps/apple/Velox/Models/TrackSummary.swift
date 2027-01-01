import Foundation

/// The one-line description of a file's audio or subtitle tracks, such as
/// "English Atmos 7.1, Mandarin 5.1".
enum TrackSummary {
    /// Languages beyond this many are only counted.
    static let shown = 3

    /// Nil when there are no audio tracks. `fileHasAtmos` is what the file as a
    /// whole reports, for when no track says so itself.
    static func audio(_ tracks: [MediaTrack], fileHasAtmos: Bool = false, locale: Locale) -> String? {
        let audio = tracks.filter { $0.kind == .audio }
        if audio.isEmpty { return nil }
        var atmos = audio.map(saysAtmos)
        if fileHasAtmos, !atmos.contains(true) {
            // Atmos is carried by Dolby TrueHD and Digital Plus only.
            let carriers = audio.indices.filter { index in
                let codec = audio[index].codec?.lowercased() ?? ""
                return codec.contains("truehd") || codec.contains("eac3") || codec.contains("e-ac-3")
            }
            let widest = carriers.max { (audio[$0].channels ?? 0) < (audio[$1].channels ?? 0) }
            atmos[widest ?? 0] = true
        }

        var order: [String] = []
        var best: [String: (atmos: Bool, channels: UInt32?)] = [:]
        for (index, track) in audio.enumerated() {
            let name = name(of: track, subtitle: false, locale: locale)
            let candidate = (atmos: atmos[index], channels: track.channels)
            guard let current = best[name] else {
                order.append(name)
                best[name] = candidate
                continue
            }
            let better = (candidate.atmos ? 1 : 0, candidate.channels ?? 0)
                > (current.atmos ? 1 : 0, current.channels ?? 0)
            if better { best[name] = candidate }
        }
        let parts = order.map { name -> String in
            var words = [name]
            if best[name]?.atmos == true { words.append("Atmos") }
            if let label = VeloxSpec.channelLabel(best[name]?.channels, locale: locale) {
                words.append(label)
            }
            return words.joined(separator: " ")
        }
        return line(parts, locale: locale)
    }

    /// Nil when there are no subtitles.
    static func subtitles(_ tracks: [MediaTrack], locale: Locale) -> String? {
        var names: [String] = []
        for track in tracks where track.kind == .subtitle {
            let name = name(of: track, subtitle: true, locale: locale)
            if !names.contains(name) { names.append(name) }
        }
        return names.isEmpty ? nil : line(names, locale: locale)
    }

    private static func line(_ parts: [String], locale: Locale) -> String {
        let separator = L10n.string("track.separator", locale: locale)
        let first = parts.prefix(shown).joined(separator: separator)
        guard parts.count > shown else { return first }
        let template = L10n.template("track.more", locale: locale)
        return String(format: template, locale: locale, first, Int64(parts.count))
    }

    private static func saysAtmos(_ track: MediaTrack) -> Bool {
        [track.profile, track.title].contains { $0?.localizedCaseInsensitiveContains("atmos") == true }
    }

    /// The language in the interface language, the track's title when it
    /// carries no language, or "unknown".
    static func name(of track: MediaTrack, subtitle: Bool, locale: Locale) -> String {
        guard let code = languageKey(track) else {
            if let title = track.title?.trimmingCharacters(in: .whitespaces), !title.isEmpty {
                return title
            }
            return L10n.string("track.unknown", locale: locale)
        }
        let key = (subtitle ? "track.subtitle." : "track.audio.") + code
        let own = L10n.string(key, locale: locale)
        if own != key { return own }
        return locale.localizedString(forIdentifier: code) ?? code
    }

    /// The tag without its region, keeping the script of Chinese.
    private static func languageKey(_ track: MediaTrack) -> String? {
        guard let tag = track.language?.replacingOccurrences(of: "_", with: "-"), !tag.isEmpty else {
            return nil
        }
        let parts = tag.split(separator: "-").map(String.init)
        guard var code = parts.first?.lowercased(), code != "und" else { return nil }
        code = ["chi": "zh", "zho": "zh", "cmn": "zh", "eng": "en", "jpn": "ja", "kor": "ko",
                "fre": "fr", "fra": "fr", "ger": "de", "deu": "de", "spa": "es", "rus": "ru"][code] ?? code
        guard code == "zh" else { return code }
        // Only written Chinese comes in two forms.
        guard track.kind == .subtitle else { return code }
        let rest = parts.dropFirst().map { $0.lowercased() }
        let title = track.title?.lowercased() ?? ""
        if rest.contains("hans") { return "zh-Hans" }
        if rest.contains("hant") || rest.contains(where: { ["tw", "hk", "mo"].contains($0) })
            || title.contains("繁") || title.contains("cht") {
            return "zh-Hant"
        }
        if rest.contains("cn") || title.contains("简") || title.contains("chs") {
            return "zh-Hans"
        }
        return code
    }
}
