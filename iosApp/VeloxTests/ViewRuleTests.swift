import Testing
@testable import Velox

// Rules that live next to the views, so they only build with Xcode.
@Suite("View rules")
struct ViewRuleTests {
    @Test func bitrateFormatting() {
        #expect(MovieDetailLoadedView.bitrateText(62.4) == "62")
        #expect(MovieDetailLoadedView.bitrateText(12) == "12")
        #expect(MovieDetailLoadedView.bitrateText(9.8) == "9.8")
        #expect(MovieDetailLoadedView.bitrateText(1.5) == "1.5")
        #expect(MovieDetailLoadedView.bitrateText(0) == "—")
    }

    @Test func macDetailSmallWindowUsesSingleScroll() {
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 680, height: 700))
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 1060, height: 600))
        #expect(VeloxMetrics.usesMacDetailSingleScroll(width: 580, height: 600))
        #expect(!VeloxMetrics.usesMacDetailSingleScroll(width: 1060, height: 800))
        #expect(!VeloxMetrics.usesMacDetailSingleScroll(width: 900, height: 800))
    }

    @MainActor
    @Test func fileRowUsesLocatorParentPath() {
        #expect(MovieDetailScreen.fileName("movies/fog-2160p.mkv") == "fog-2160p.mkv")
        #expect(MovieDetailScreen.parentPath("movies/fog-2160p.mkv") == "movies")
        #expect(MovieDetailScreen.parentPath("media/movies/fog.mkv") == "media / movies")
        #expect(MovieDetailScreen.parentPath("fog.mkv") == "")
    }
}
