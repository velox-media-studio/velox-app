import SwiftUI
@preconcurrency import VeloxCoreBindings
import VeloxPlayer

/// What the player says about the file and the screen. Read once a second while
/// the badges or the card can be seen; only the views reading a value redraw
/// when it changes.
@MainActor
@Observable
final class PlayerDetailsStore {
    /// Of the picture and the current audio track; one HDR format only.
    private(set) var badges: [QualityBadge] = []
    private(set) var outputIsHdr: Bool?
    private(set) var passthrough = true
    private(set) var screenShowsHdr = false
    private(set) var details: FfiPlaybackDetails?
    private(set) var outputChannels: UInt32?
    private(set) var bitrates = PlayerBitrateHistory()
    /// The file whose lit badge has had its sweep of light.
    private var swept: String?
    private var gate = PlayerFileGate()
    @ObservationIgnored private var sampled = 0.0

    var sweeps: Bool { swept != gate.item }

    func markSwept() {
        if swept != gate.item { swept = gate.item }
    }

    /// Lit for HDR shown as HDR, grey for HDR shown as SDR, plain until known.
    var output: QualityOutput? {
        let tag = PlayerHdrTag.of(
            sourceIsHdr: badges.contains { $0.group == .dynamicRange }, outputIsHdr: outputIsHdr,
            screenShowsHdr: screenShowsHdr)
        return switch tag {
        case .lit: .hdr
        case .converted: .sdr
        case .pending, nil: nil
        }
    }

    func follow(_ model: PlayerModel, item: String?, loading: Bool, watching: Bool) async {
        // Nothing of the last file stays up while the next one loads.
        if gate.follow(item: item, loading: loading) { forget() }
        guard watching, !loading else {
            // The curve would have a gap in it.
            if bitrates != PlayerBitrateHistory() { bitrates = PlayerBitrateHistory() }
            return
        }
        // Soon again at first: the output settles a little after a change.
        var waits = [0.3, 0.5]
        while !Task.isCancelled {
            model.readDetails { [weak self, weak model] reading in
                guard let self, let model else { return }
                take(reading, of: item, model: model)
            }
            try? await Task.sleep(for: .seconds(waits.isEmpty ? 1 : waits.removeFirst()))
        }
    }

    private func forget() {
        badges = []
        outputIsHdr = nil
        details = nil
        outputChannels = nil
        bitrates = PlayerBitrateHistory()
        // The next time this file is opened it gets its sweep again.
        swept = nil
    }

    private func take(_ reading: PlayerReading, of item: String?, model: PlayerModel) {
        guard gate.accepts(item) else { return }
        // Set only on a change, so that the same answer redraws nothing.
        let shows = model.screenShowsHdr
        var list = QualityBadgeRules.shown([QualityBadge](core: reading.details.badges), output: .hdr)
        var output = reading.details.video?.outputIsHdr
        var screen = shows
        #if DEBUG
        if let fake = PlayerPageState.argumentValue("-veloxFakeBadges") {
            list = Self.fakeBadges(fake)
        }
        switch PlayerPageState.argumentValue("-veloxFakeOutput") {
        case "hdr": (output, screen) = (true, true)
        case "sdr": (output, screen) = (false, true)
        case "noscreen": (output, screen) = (false, false)
        case "pending": output = nil
        default: break
        }
        #endif
        if badges != list { badges = list }
        if outputIsHdr != output { outputIsHdr = output }
        if screenShowsHdr != screen { screenShowsHdr = screen }
        if passthrough != reading.hdrPassthrough { passthrough = reading.hdrPassthrough }
        if details != reading.details { details = reading.details }
        if outputChannels != reading.outputChannels { outputChannels = reading.outputChannels }
        let now = ProcessInfo.processInfo.systemUptime
        if let rate = reading.details.video?.bitrate, now - sampled > 0.9 {
            sampled = now
            bitrates.add(rate)
        }
    }

    #if DEBUG
    /// "uhd4k,dolbyVision,dolbyAtmos,surround71,fps60", for screenshots.
    private static func fakeBadges(_ list: String) -> [QualityBadge] {
        let known: [String: QualityBadge] = [
            "uhd8k": .uhd8k, "uhd4k": .uhd4k, "hd1080": .hd1080, "dolbyVision": .dolbyVision,
            "hdr10Plus": .hdr10Plus, "hdr10": .hdr10, "hlg": .hlg, "dolbyAtmos": .dolbyAtmos, "dtsX": .dtsX,
            "trueHD": .trueHD, "surround71": .surround71, "surround51": .surround51, "fps60": .frameRate(60),
        ]
        return QualityBadgeRules.withHDR(list.split(separator: ",").compactMap { known[String($0)] })
    }
    #endif
}

/// Keeps the store reading while something shows what it reads.
struct PlayerDetailsWatch: ViewModifier {
    let model: PlayerModel
    let store: PlayerDetailsStore
    let watching: Bool

    private struct Key: Equatable {
        var item: String?
        var loading: Bool
        var watching: Bool
        /// Changing it reads again at once.
        var passthrough: Bool
    }

    func body(content: Content) -> some View {
        let key = Key(
            item: model.queue?.currentKey ?? model.currentURL?.path, loading: model.status == .loading,
            watching: watching, passthrough: model.picture.general.hdrPassthrough)
        content.task(id: key) {
            await store.follow(model, item: key.item, loading: key.loading, watching: key.watching)
        }
    }
}

extension PlayerModel {
    /// False for a file that only has sound; a cover picture is not a film.
    var hasMovingPicture: Bool {
        PlayerPicture.moving(
            tracksRead: !tracks.isEmpty, albumArt: tracks.filter { $0.type == .video }.map(\.isAlbumArt))
    }
}

/// The room the badges take, also before they are read.
struct PlayerTagSpace: View {
    @ScaledMetric(relativeTo: .footnote) private var typeScale: CGFloat = 1
    var body: some View { Color.clear.frame(height: 18 * min(2, max(0.9, typeScale))) }
}

/// The quality badges under the title; opens the file information.
struct PlayerTagRow: View {
    let model: PlayerModel
    let page: PlayerPageState
    let store: PlayerDetailsStore
    let locale: Locale
    /// Room above and below for a finger, without making anything taller.
    var reach = (top: 13.0, bottom: 13.0)

    var body: some View {
        let _ = PlayerDrawCount.note("tags")
        if model.hasMovingPicture {
            ZStack(alignment: .leading) {
                PlayerTagSpace()
                if !store.badges.isEmpty { button }
            }
        }
    }

    private var button: some View {
        let badges = store.badges
        let output = store.output
        return Button { page.toggleInfo() } label: {
            ViewThatFits(in: .horizontal) {
                ForEach(PlayerBadgeFit.counts(of: badges.count), id: \.self) { count in
                    QualityBadges(
                        badges: Array(badges.prefix(count)), size: .medium, surface: .artwork, output: output,
                        sweeps: store.sweeps, palette: .dark
                    )
                    .fixedSize()
                }
            }
            .animation(.easeInOut(duration: 0.2), value: output == .hdr)
            .playerLift()
            .frame(minWidth: 44, alignment: .leading)
            .padding(.top, reach.top)
            .padding(.bottom, reach.bottom)
            .contentShape(Rectangle())
        }
        .buttonStyle(PlayerPressStyle())
        .padding(.top, -reach.top)
        .padding(.bottom, -reach.bottom)
        // Every badge is read, also those that do not fit.
        .accessibilityLabel(Text(verbatim: [
            QualityBadgeRules.spoken(badges, output: output, locale: locale),
            L10n.string(page.infoOpen ? "tag.close" : "tag.open", locale: locale, table: "Player"),
        ].joined(separator: L10n.string("comma", locale: locale, table: "Player"))))
        .accessibilityIdentifier("playerTags")
        // Once a file: controls that come back do not sweep again.
        .task(id: output == .hdr) {
            guard output == .hdr else { return }
            try? await Task.sleep(for: .seconds(1.2))
            store.markSwept()
        }
    }
}
