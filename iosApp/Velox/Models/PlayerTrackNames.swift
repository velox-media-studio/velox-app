import Foundation

/// What the player calls a track and the film it is playing. Languages and
/// channel layouts are named as on the film's page.
enum PlayerTrackNames {
    struct Track: Sendable {
        var media: MediaTrack
        /// The name of the file an external track came from.
        var fileName: String?
        var hearingImpaired = false
    }

    struct Row: Equatable, Sendable {
        var name: String
        var detail: String
    }

    static func audio(_ track: Track, locale: Locale) -> Row {
        let media = track.media
        let title = plainTitle(track)
        let commentary = title.map(isCommentary) ?? false
        let name = commentary ? title! : TrackSummary.name(of: media, subtitle: false, locale: locale)

        var words: [String] = []
        if saysAtmos(media) {
            words.append(L10n.string("spec.atmos", locale: locale))
        } else if let codec = codecName(media) {
            words.append(codec)
        }
        if let channels = VeloxSpec.channelLabel(media.channels, locale: locale) { words.append(channels) }
        var detail = words.joined(separator: " ")
        if let title, title != name, !restates(title, media: media, locale: locale) {
            detail = join([detail, title], locale: locale)
        }
        return Row(name: name, detail: detail)
    }

    static func subtitle(_ track: Track, locale: Locale) -> Row {
        let media = track.media
        var name = TrackSummary.name(of: media, subtitle: true, locale: locale)
        // A file picked or found beside the film may say no language at all.
        if media.isExternal, media.language == nil, plainTitle(track) == nil, let file = track.fileName {
            name = (file as NSString).lastPathComponent
        }
        var parts: [String] = [subtitleKind(track, locale: locale)]
        if media.isForced { parts.append(text("sub.forced", locale)) }
        if track.hearingImpaired { parts.append(text("sub.hearing", locale)) }
        if let title = plainTitle(track), title != name, !repeats(title, media: media, locale: locale) {
            parts.append(title)
        }
        return Row(name: name, detail: join(parts, locale: locale))
    }

    /// "4K Dolby Vision, Atmos"; nil when there is nothing to say.
    static func headline(
        width: UInt32, height: UInt32, hdr: HdrFormat?, atmos: Bool, locale: Locale
    ) -> String? {
        var picture: [String] = []
        if let resolution = VeloxSpec.resolutionLabel(width: width, height: height) { picture.append(resolution) }
        if let hdr = VeloxSpec.hdrLabel(hdr, locale: locale) { picture.append(hdr) }
        var parts: [String] = []
        if !picture.isEmpty { parts.append(picture.joined(separator: " ")) }
        if atmos { parts.append(L10n.string("spec.atmos", locale: locale)) }
        return parts.isEmpty ? nil : join(parts, locale: locale)
    }

    static func saysAtmos(_ media: MediaTrack) -> Bool {
        [media.profile, media.title].contains {
            $0?.localizedCaseInsensitiveContains("atmos") == true || $0?.contains("全景声") == true
        }
    }

    private static func subtitleKind(_ track: Track, locale: Locale) -> String {
        let codec = track.media.codec?.lowercased() ?? ""
        if track.media.isExternal {
            let fromName = track.fileName.flatMap { name -> String? in
                let ext = (name as NSString).pathExtension.lowercased()
                return ext.isEmpty ? nil : ext
            }
            let ext = fromName ?? ["subrip": "srt", "srt": "srt", "ass": "ass", "ssa": "ssa", "webvtt": "vtt"][codec]
            guard let ext else { return text("sub.external", locale) }
            return String(format: text("sub.externalFormat", locale), ext)
        }
        if codec == "ass" || codec == "ssa" { return text("sub.styled", locale) }
        if ["pgs", "dvd_sub", "dvdsub", "dvb_sub", "dvbsub", "xsub", "vobsub"].contains(where: codec.contains) {
            return text("sub.image", locale)
        }
        return text("sub.embedded", locale)
    }

    private static func codecName(_ media: MediaTrack) -> String? {
        if let profile = media.profile, profile.uppercased().hasPrefix("DTS") { return profile }
        guard let codec = media.codec?.lowercased(), !codec.isEmpty else { return nil }
        if codec.hasPrefix("pcm") { return "PCM" }
        return ["ac3": "Dolby Digital", "eac3": "Dolby Digital+", "truehd": "TrueHD", "dts": "DTS", "opus": "Opus",
                "vorbis": "Vorbis"][codec] ?? codec.uppercased()
    }

    /// The track's title, unless it is empty or the name of the file it came from.
    private static func plainTitle(_ track: Track) -> String? {
        guard let title = track.media.title?.trimmingCharacters(in: .whitespaces), !title.isEmpty else {
            return nil
        }
        if track.media.isExternal, let file = track.fileName,
           file.contains(title) || title.contains(file) { return nil }
        return title
    }

    private static func isCommentary(_ title: String) -> Bool {
        ["commentary", "讲解", "评论", "解说"].contains { title.localizedCaseInsensitiveContains($0) }
    }

    /// An audio title made only of the language and the format ("国语 5.1",
    /// "English Stereo"), which the row says already.
    private static func restates(_ title: String, media: MediaTrack, locale: Locale) -> Bool {
        var known = ["dolby", "digital", "atmos", "truehd", "dts-hd", "dts", "master audio", "surround", "stereo",
                     "mono", "e-ac-3", "eac3", "ac-3", "ac3", "aac", "flac", "opus", "ddp", "dd+", "audio",
                     "chinese", "mandarin", "cantonese", "english", "japanese", "国语", "普通话", "中文", "粤语",
                     "英语", "英文", "日语", "日文", "立体声", "单声道", "全景声", "声道", "原盘", "音轨",
                     "7.1", "5.1", "2.0", "1.0"]
        if let code = media.language {
            known += [locale, Locale(identifier: "en"), Locale(identifier: code)]
                .compactMap { $0.localizedString(forIdentifier: code)?.lowercased() }
        }
        var rest = title.lowercased()
        for word in known.sorted(by: { $0.count > $1.count }) {
            rest = rest.replacingOccurrences(of: word, with: "")
        }
        return !rest.contains { $0.isLetter || $0.isNumber }
    }

    /// A subtitle title that only says the language again ("中文", "English").
    private static func repeats(_ title: String, media: MediaTrack, locale: Locale) -> Bool {
        let known = ["中文", "简体", "繁体", "简体中文", "繁體中文", "繁体中文", "chinese", "chs", "cht",
                     "simplified", "traditional", "english", "英文", "英语", "japanese", "日语", "日文"]
        if known.contains(title.lowercased()) { return true }
        guard let code = media.language else { return false }
        return [locale, Locale(identifier: "en"), Locale(identifier: code)].contains {
            $0.localizedString(forIdentifier: code)?.caseInsensitiveCompare(title) == .orderedSame
        }
    }

    private static func join(_ parts: [String], locale: Locale) -> String {
        parts.filter { !$0.isEmpty }.joined(separator: text("comma", locale))
    }

    private static func text(_ key: String, _ locale: Locale) -> String {
        L10n.string(key, locale: locale, table: "Player")
    }
}
