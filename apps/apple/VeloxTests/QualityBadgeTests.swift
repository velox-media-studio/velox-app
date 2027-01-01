import Foundation
import Testing
@testable import Velox

@MainActor
struct QualityBadgeTests {
    private let zh = Locale(identifier: "zh-Hans")
    private let en = Locale(identifier: "en")

    nonisolated private static let writings: [(QualityBadge, String, String?, String, String)] = [
        (.uhd8k, "8K UHD", "8K", "8K 超高清", "8K Ultra HD"),
        (.uhd4k, "4K UHD", "4K", "4K 超高清", "4K Ultra HD"),
        (.qhd1440, "2K 1440p", "2K", "2K，1440p", "2K, 1440p"),
        (.hd1080, "HD 1080p", "HD", "高清 1080p", "HD 1080p"),
        (.hd720, "HD 720p", "HD", "高清 720p", "HD 720p"),
        (.sd, "SD", "SD", "标清", "Standard definition"),
        (.hdr, "HDR", "HDR", "HDR", "HDR"),
        (.dolbyVision, "Dolby Vision", "DV", "杜比视界", "Dolby Vision"),
        (.hdr10Plus, "HDR10+", "HDR10+", "HDR10+", "HDR10+"),
        (.hdr10, "HDR10", "HDR", "HDR10", "HDR10"),
        (.hlg, "HLG", "HLG", "HLG", "HLG"),
        (.dolbyAtmos, "Dolby Atmos", "Atmos", "全景声", "Dolby Atmos"),
        (.dtsX, "DTS:X", "DTS:X", "DTS:X", "DTS:X"),
        (.trueHD, "TrueHD", nil, "TrueHD 无损", "TrueHD lossless"),
        (.dtsHD, "DTS-HD", nil, "DTS-HD 无损", "DTS-HD lossless"),
        (.surround71, "7.1", nil, "7.1 声道", "7.1 channels"),
        (.surround61, "6.1", nil, "6.1 声道", "6.1 channels"),
        (.surround51, "5.1", nil, "5.1 声道", "5.1 channels"),
        (.frameRate(60), "60 FPS", nil, "每秒 60 帧", "60 frames per second"),
    ]

    @Test(arguments: writings)
    func everyBadgeHasThreeWritings(
        badge: QualityBadge, full: String, short: String?, chinese: String, english: String
    ) {
        #expect(badge.fullText == full)
        #expect(badge.shortText == short)
        #expect(badge.spoken(locale: zh) == chinese)
        #expect(badge.spoken(locale: en) == english)
    }

    @Test func aGroupIsReadAsOneSentence() {
        let badges: [QualityBadge] = [.uhd4k, .dolbyVision, .dolbyAtmos]
        #expect(QualityBadgeRules.spoken(badges, locale: zh) == "4K 超高清，杜比视界，全景声")
        #expect(QualityBadgeRules.spoken(badges, locale: en) == "4K Ultra HD, Dolby Vision, Dolby Atmos")
    }

    @Test func playingKeepsOneFormatAndSaysHowHDRIsPutOut() {
        let badges: [QualityBadge] = [.uhd4k, .hdr, .dolbyVision, .hdr10Plus, .surround71]
        #expect(QualityBadgeRules.shown(badges, output: nil) == badges)
        #expect(QualityBadgeRules.shown(badges, output: .hdr) == [.uhd4k, .hdr, .dolbyVision, .surround71])
        #expect(QualityBadgeRules.spoken(badges, output: .hdr, locale: zh)
            == "4K 超高清，HDR，按 HDR 输出，杜比视界，7.1 声道")
        #expect(QualityBadgeRules.spoken(badges, output: .sdr, locale: en)
            == "4K Ultra HD, HDR, converted to SDR, Dolby Vision, 7.1 channels")
    }

    @Test func hdrIsSaidBeforeTheFormats() {
        let core: [QualityBadge] = [.uhd8k, .dolbyVision, .hdr10Plus, .dolbyAtmos, .surround71, .frameRate(120)]
        let all = QualityBadgeRules.withHDR(core)
        #expect(all == [.uhd8k, .hdr, .dolbyVision, .hdr10Plus, .dolbyAtmos, .surround71, .frameRate(120)])
        #expect(QualityBadgeRules.withHDR(all) == all)
        #expect(QualityBadgeRules.shown(all, output: .hdr).map(\.fullText)
            == ["8K UHD", "HDR", "Dolby Vision", "Dolby Atmos", "7.1", "120 FPS"])
        #expect(QualityBadgeRules.withHDR([.uhd4k, .hdr10, .surround51]) == [.uhd4k, .hdr, .surround51])
        #expect(QualityBadgeRules.withHDR([.hd1080, .hlg]) == [.hd1080, .hdr, .hlg])
        #expect(QualityBadgeRules.withHDR([.hd1080, .dtsX]) == [.hd1080, .dtsX])
        #expect(QualityBadgeRules.withHDR([]).isEmpty)
    }

    @Test func listsShowAResolutionHDRAndOneFormat() {
        #expect(QualityBadgeRules.compact([.uhd4k, .hdr, .dolbyVision, .hdr10Plus, .dolbyAtmos, .frameRate(60)])
            == [.uhd4k, .hdr, .dolbyVision])
        #expect(QualityBadgeRules.compact([.uhd4k, .hdr, .dolbyAtmos]) == [.uhd4k, .hdr])
        #expect(QualityBadgeRules.compact([.hd1080, .dtsX]) == [.hd1080])
        #expect(QualityBadgeRules.compact([.hdr, .hlg, .surround51]) == [.hdr, .hlg])
        #expect(QualityBadgeRules.compact([.dolbyAtmos]).isEmpty)
        #expect(QualityBadgeRules.compact([]).isEmpty)
    }

    @Test func aVersionWithoutBadgesGoesByItsFileName() {
        #expect(QualityBadgeRules.plainTitle([], fileName: "Harbor.mkv") == "Harbor.mkv")
        #expect(QualityBadgeRules.plainTitle([], fileName: "") == "—")
        #expect(QualityBadgeRules.plainTitle([.hd720], fileName: "Harbor.mkv") == nil)
    }

    @Test func postersMarkOnlyUltraHDAndHDR() {
        #expect(QualityBadgeRules.poster([.uhd4k, .hdr, .dolbyVision, .dolbyAtmos]) == [.uhd4k, .hdr])
        #expect(QualityBadgeRules.poster([.uhd8k]) == [.uhd8k])
        #expect(QualityBadgeRules.poster([.hd1080, .hdr, .hlg]) == [.hdr])
        #expect(QualityBadgeRules.poster([.hd1080, .surround51]).isEmpty)
    }

    @Test func posterMarksAreOffUntilChosen() throws {
        let name = "velox.tests.posterBadges"
        let defaults = try #require(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        defer { defaults.removePersistentDomain(forName: name) }
        #expect(PosterBadgeChoice.stored(in: defaults) == .off)
        defaults.set(PosterBadgeChoice.uhdAndHDR.rawValue, forKey: PosterBadgeChoice.key)
        #expect(PosterBadgeChoice.stored(in: defaults) == .uhdAndHDR)
        defaults.set("something else", forKey: PosterBadgeChoice.key)
        #expect(PosterBadgeChoice.stored(in: defaults) == .off)
    }

    @Test func theSettingDecidesWhetherTheWallAsksForBadges() async throws {
        let name = "velox.tests.posterQuery"
        let defaults = try #require(UserDefaults(suiteName: name))
        defaults.removePersistentDomain(forName: name)
        defer { defaults.removePersistentDomain(forName: name) }
        #expect(!LibraryBrowseStore(client: EmptyLibraryBrowseClient(), defaults: defaults).query.posterBadges)

        defaults.set(PosterBadgeChoice.uhdAndHDR.rawValue, forKey: PosterBadgeChoice.key)
        let store = LibraryBrowseStore(client: EmptyLibraryBrowseClient(), defaults: defaults)
        #expect(store.query.posterBadges)
        #expect(store.query.cleared.posterBadges, "clearing filters keeps it")
        await store.setPosterBadges(.off)
        #expect(!store.query.posterBadges)
    }

}
