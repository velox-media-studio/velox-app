import SwiftUI
import VeloxPlayer
@preconcurrency import VeloxCoreBindings

/// The sizes of the upright page's lower part, from the title down.
enum UprightMetrics {
    static let side = 20.0
    static let gap = 12.0
    static let keys = 76.0
    static let buttonHeight = 54.0
    static let barPadding = 3.0
    /// What the heading and the progress bar do not take.
    static var fixedHeight: Double { gap + keys + gap + buttonHeight + barPadding * 2 }
}

/// What the upright page says above the progress bar.
struct UprightWords: Equatable {
    var title: String
    var episode: String?
    /// The file has a picture, and so badges under the title.
    var marked = false

    /// An episode goes on two lines, the show over the rest.
    static func of(_ item: FfiQueueItem?, title: String?, marked: Bool, locale: Locale) -> UprightWords {
        guard case .episode(let show, let season, let episode, let end, let name)? = item?.kind, !show.isEmpty else {
            return UprightWords(title: title ?? "", marked: marked)
        }
        func filled(_ key: String, _ arguments: CVarArg...) -> String {
            String(format: L10n.string(key, locale: locale, table: "Player"), locale: locale, arguments: arguments)
        }
        let number: String = if let end, end > episode {
            season == 0
                ? filled("upright.specialRange", Int64(episode), Int64(end))
                : filled("upright.episodeRange", Int64(season), Int64(episode), Int64(end))
        } else {
            season == 0
                ? filled("upright.special", Int64(episode))
                : filled("upright.episode", Int64(season), Int64(episode))
        }
        let line = [number, name].filter { !$0.isEmpty }.joined(separator: " · ")
        return UprightWords(title: show, episode: line, marked: marked)
    }
}

/// How the panel sits on a screen held upright.
enum PlayerSheet: Equatable {
    case phone, pad
}

/// Two columns of panel cards.
struct PlayerColumns<First: View, Second: View>: View {
    @ViewBuilder var first: First
    @ViewBuilder var second: Second

    var body: some View {
        HStack(alignment: .top, spacing: 28) {
            VStack(alignment: .leading, spacing: 8) { first }.frame(maxWidth: .infinity)
            VStack(alignment: .leading, spacing: 8) { second }.frame(maxWidth: .infinity)
        }
    }
}

/// Title, episode and marks, with the turn button beside the title.
struct PlayerUprightHeading<Marks: View, Trailing: View>: View {
    let words: UprightWords
    /// The time bubble takes their place while the progress bar is dragged.
    var hidden = false
    @ViewBuilder var marks: Marks
    @ViewBuilder var trailing: Trailing

    var body: some View {
        VStack(alignment: .leading, spacing: UprightMetrics.gap) {
            HStack(spacing: UprightMetrics.gap) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: words.title)
                        .playerFont(20, weight: .bold)
                        .foregroundStyle(.white)
                        .lineLimit(2)
                        .accessibilityIdentifier("playerTitle")
                    if let episode = words.episode {
                        Text(verbatim: episode)
                            .playerFont(14)
                            .foregroundStyle(Color(hex: 0xCFCCC5))
                            .lineLimit(1)
                            .accessibilityIdentifier("playerEpisode")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .opacity(hidden ? 0 : 1)
                // A button is taken out rather than made transparent, or taps
                // on it can go through to the picture.
                ZStack {
                    if !hidden { trailing }
                }
                .frame(width: 44, height: 44)
            }
            if words.marked {
                // Taken out, as the button is, so that a hidden one takes no tap.
                ZStack(alignment: .leading) {
                    PlayerTagSpace()
                    if !hidden { marks }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .shadow(color: .black.opacity(0.5), radius: 2)
    }
}

/// Measures the heading and the progress bar without showing them, so that the
/// picture is placed right while the controls are hidden. Reads nothing that
/// changes during playback.
struct PlayerUprightMeasure: View {
    let words: UprightWords
    let width: Double
    let measured: (Double) -> Void

    var body: some View {
        VStack(spacing: UprightMetrics.gap) {
            PlayerUprightHeading(words: words) {
                Color.clear.frame(height: 0)
            } trailing: {
                Color.clear
            }
            // The shape of `PlayerTimeline`.
            VStack(spacing: 0) {
                Color.clear.frame(height: 44)
                Text(verbatim: "0:00")
                    .playerFont(13)
                    .monospacedDigit()
                    .padding(.top, -10)
            }
        }
        .frame(width: max(width - UprightMetrics.side * 2, 0))
        .fixedSize(horizontal: false, vertical: true)
        .onGeometryChange(for: Double.self) { Double($0.size.height) } action: { measured($0) }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .hidden()
        .accessibilityHidden(true)
        .allowsHitTesting(false)
    }
}

/// The dark at both ends of the upright page, clear over the picture.
struct PlayerUprightShade: View {
    var body: some View {
        LinearGradient(
            stops: [
                .init(color: .black.opacity(0.6), location: 0),
                .init(color: .black.opacity(0), location: 0.18),
                .init(color: .black.opacity(0), location: 0.46),
                .init(color: .black.opacity(0.72), location: 0.62),
                .init(color: .black.opacity(0.88), location: 1),
            ],
            startPoint: .top, endPoint: .bottom)
    }
}

/// The lost source held upright: the spinner over the picture, the words under it
/// where there is room.
struct PlayerUprightLost<Mark: View>: View {
    let title: String
    let message: String
    let picture: CGRect
    /// The lowest the words may reach.
    let bottom: Double
    @ViewBuilder var mark: Mark
    @State private var wordsHeight = 0.0

    var body: some View {
        let places = UprightLayout.lost(picture: picture, bottom: bottom, words: wordsHeight)
        ZStack(alignment: .topLeading) {
            Color.black.opacity(0.7)
            // Subtitles under the picture would show through the words.
            Color.black.padding(.top, max(0, picture.maxY))
            mark.position(x: picture.midX, y: places.mark)
            VStack(spacing: 10) {
                Text(verbatim: title)
                    .playerFont(20, weight: .semibold)
                    .foregroundStyle(.white)
                    .accessibilityIdentifier("playerLostTitle")
                Text(verbatim: message)
                    .playerFont(14)
                    .foregroundStyle(VeloxPalette.dark.secondaryText)
                    .accessibilityIdentifier("playerLostText")
            }
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 24)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { wordsHeight = $0 }
            .padding(.top, places.words)
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }
}
