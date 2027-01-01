import Testing
@testable import Velox

struct LaunchCoverTests {
    private func cover(after facts: LaunchCover.Facts) -> LaunchCover {
        var cover = LaunchCover()
        cover.update(facts)
        return cover
    }

    @Test func staysWhileNothingIsKnown() {
        #expect(LaunchCover().isUp)
        #expect(cover(after: .init()).isUp)
        // The library alone does not say whether the first-run page is coming.
        #expect(cover(after: .init(libraryAnswered: true)).isUp)
        // The sources alone leave the library page empty.
        #expect(cover(after: .init(sourcesLoaded: true)).isUp)
    }

    @Test(arguments: [
        // The first-run page.
        LaunchCover.Facts(sourcesLoaded: true, firstRun: true),
        // A library that has answered, whether or not it holds anything.
        LaunchCover.Facts(sourcesLoaded: true, libraryAnswered: true),
        // Sources or settings.
        LaunchCover.Facts(startsElsewhere: true, sourcesLoaded: true),
        // The core did not open.
        LaunchCover.Facts(coreFailed: true),
        // A video opened from outside.
        LaunchCover.Facts(playerPresented: true),
    ])
    func goesWhenThereIsSomethingToShow(facts: LaunchCover.Facts) {
        #expect(!cover(after: facts).isUp)
    }

    @Test func showsASpinnerWhenSlowAndAlwaysGivesUp() {
        var cover = LaunchCover()
        cover.elapsed(.milliseconds(1499))
        #expect(!cover.showsSpinner)
        cover.elapsed(LaunchCover.spinnerDelay)
        #expect(cover.isUp && cover.showsSpinner)
        cover.elapsed(LaunchCover.limit)
        #expect(!cover.isUp && !cover.showsSpinner)
    }

    /// Coming back from the background changes what is known, not this.
    @Test func doesNotComeBack() {
        var cover = cover(after: .init(coreFailed: true))
        cover.update(.init())
        cover.elapsed(.seconds(2))
        #expect(!cover.isUp && !cover.showsSpinner)
    }

    @Test(arguments: [["-uiPage", "library"], ["-uiCase", "empty"], ["-snapshot", "a.png"], ["-playFile", "a.mkv"]])
    func doesNotCoverScreensAskedForByArgument(arguments: [String]) {
        #expect(!LaunchCover(arguments: ["Velox"] + arguments).isUp)
    }

    @Test func aPictureOfTheCoverCanAskForIt() {
        #expect(LaunchCover(arguments: ["-uiPage", "library", "-launchCover"]).isUp)
        var held = LaunchCover(arguments: ["-uiPage", "library", "-launchCoverHold"])
        held.update(.init(coreFailed: true))
        held.elapsed(LaunchCover.limit)
        #expect(held.isUp && !held.showsSpinner)
    }

    @Test func coversAnOrdinaryLaunch() {
        #expect(LaunchCover(arguments: ["Velox", "-AppleLanguages", "(en)"]).isUp)
    }
}
