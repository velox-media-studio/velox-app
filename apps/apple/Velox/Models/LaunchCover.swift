import Foundation

/// How long the launch screen stays drawn over the app: from the first frame,
/// which repeats the system's launch screen, until the first page has something
/// to show. Once gone it does not come back.
nonisolated struct LaunchCover: Equatable, Sendable {
    /// What the app knows about its first page.
    struct Facts: Equatable, Sendable {
        /// The core could not be opened; the failure page says so.
        var coreFailed = false
        /// A video is up, opened from outside.
        var playerPresented = false
        /// The app starts somewhere other than the library.
        var startsElsewhere = false
        /// The sources are read, so it is known which first page this is.
        var sourcesLoaded = false
        /// The first-run page is the one being shown.
        var firstRun = false
        /// The library has answered, with titles, without any, or with an error.
        var libraryAnswered = false

        var hasSomethingToShow: Bool {
            coreFailed || playerPresented
                || (sourcesLoaded && (startsElsewhere || firstRun || libraryAnswered))
        }
    }

    /// When a spinner appears under the mark.
    static let spinnerDelay: Duration = .milliseconds(1500)
    /// When the cover goes whatever the app knows.
    static let limit: Duration = .seconds(8)

    private(set) var isUp: Bool
    private(set) var showsSpinner = false
    /// For pictures of the cover itself.
    private let held: Bool

    /// `arguments` are the launch arguments a debug build reads. Screens asked
    /// for by a UI test or a screenshot are shown without a cover, unless
    /// `-launchCover` asks for it; `-launchCoverHold` also keeps it up.
    init(arguments: [String] = []) {
        held = arguments.contains("-launchCoverHold")
        isUp = held || arguments.contains("-launchCover") || !arguments.contains {
            $0.hasPrefix("-ui") || $0 == "-snapshot" || $0 == "-playFile"
        }
    }

    mutating func update(_ facts: Facts) {
        if !held, facts.hasSomethingToShow { remove() }
    }

    /// `time` is how long the cover has been up.
    mutating func elapsed(_ time: Duration) {
        if held { return }
        if time >= Self.limit {
            remove()
        } else if isUp, time >= Self.spinnerDelay {
            showsSpinner = true
        }
    }

    private mutating func remove() {
        isUp = false
        showsSpinner = false
    }
}
