import Foundation
import Testing
@testable import Velox

@Suite("Track names in the player")
struct PlayerTrackNameTests {
    private let chinese = Locale(identifier: "zh-Hans")
    private let english = Locale(identifier: "en")

    private func audio(
        language: String? = "chi", title: String? = nil, codec: String? = "aac", profile: String? = nil,
        channels: UInt32? = 2
    ) -> PlayerTrackNames.Track {
        .init(media: MediaTrack(
            kind: .audio, language: language, title: title, codec: codec, profile: profile, channels: channels))
    }

    private func subtitle(
        language: String? = "chi", title: String? = nil, codec: String? = "subrip", external: String? = nil,
        forced: Bool = false
    ) -> PlayerTrackNames.Track {
        .init(
            media: MediaTrack(
                kind: .subtitle, language: language, title: title, codec: codec, isForced: forced,
                isExternal: external != nil),
            fileName: external)
    }

    @Test func audioTracksSayLanguageThenWhatTheyCarry() {
        let atmos = PlayerTrackNames.audio(
            audio(codec: "truehd", profile: "Dolby TrueHD + Dolby Atmos", channels: 8), locale: chinese)
        #expect(atmos == .init(name: "国语", detail: "全景声 7.1"))
        #expect(PlayerTrackNames.audio(audio(), locale: chinese) == .init(name: "国语", detail: "AAC 立体声"))
        #expect(PlayerTrackNames.audio(audio(language: "eng", codec: "eac3", channels: 6), locale: english)
            == .init(name: "English", detail: "Dolby Digital+ 5.1"))
    }

    @Test func aCommentaryIsCalledByItsTitle() {
        #expect(PlayerTrackNames.audio(audio(title: "导演讲解"), locale: chinese)
            == .init(name: "导演讲解", detail: "AAC 立体声"))
        #expect(PlayerTrackNames.audio(audio(title: "原声"), locale: chinese)
            == .init(name: "国语", detail: "AAC 立体声，原声"))
    }

    @Test func aTitleThatOnlyRestatesTheTrackIsLeftOut() {
        func detail(_ title: String, _ language: String) -> String {
            PlayerTrackNames.audio(audio(language: language, title: title), locale: chinese).detail
        }
        #expect(detail("国语 5.1", "chi") == "AAC 立体声")
        #expect(detail("English Stereo", "eng") == "AAC 立体声")
        #expect(detail("English (Original)", "eng") == "AAC 立体声，English (Original)")
    }

    @Test func aSubtitleFileWithoutALanguageGoesByItsName() {
        let found = subtitle(language: nil, title: "srt", external: "film.srt")
        #expect(PlayerTrackNames.subtitle(found, locale: chinese) == .init(name: "film.srt", detail: "外挂 .srt"))
    }

    @Test func subtitlesSayWhereTheyComeFrom() {
        func row(_ track: PlayerTrackNames.Track) -> PlayerTrackNames.Row {
            PlayerTrackNames.subtitle(track, locale: chinese)
        }
        #expect(row(subtitle(codec: "ass")) == .init(name: "中文", detail: "内嵌，带特效"))
        #expect(row(subtitle(language: "eng", codec: "hdmv_pgs_subtitle")) == .init(name: "英文", detail: "内嵌，图形字幕"))
        #expect(row(subtitle(codec: "subrip")).detail == "内嵌")
        #expect(row(subtitle(language: "zh-Hans", codec: "subrip", external: "film.zh.srt"))
            == .init(name: "简体中文", detail: "外挂 .srt"))
        #expect(row(subtitle(codec: nil, external: "film.VTT")).detail == "外挂 .vtt")
        #expect(row(subtitle(title: "中文", forced: true)).detail == "内嵌，强制")
        #expect(row(subtitle(title: "歌词")).detail == "内嵌，歌词")
    }

    @Test func theHeadlineSaysOnlyWhatIsKnown() {
        func headline(_ width: UInt32, _ height: UInt32, _ hdr: HdrFormat?, atmos: Bool) -> String? {
            PlayerTrackNames.headline(width: width, height: height, hdr: hdr, atmos: atmos, locale: chinese)
        }
        #expect(headline(3840, 1608, .dolbyVision, atmos: true) == "4K 杜比视界，全景声")
        #expect(headline(1920, 1080, .sdr, atmos: false) == "1080p")
        #expect(headline(0, 0, nil, atmos: false) == nil)
    }
}
