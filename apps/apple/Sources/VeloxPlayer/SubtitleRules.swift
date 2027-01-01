#if canImport(CoreGraphics)
import CoreGraphics
#endif
import Foundation

public enum SubtitleBacking: String, Codable, CaseIterable, Sendable {
    case none, translucent, black
}

public enum SubtitleFace: String, Codable, CaseIterable, Sendable {
    case sans, song, kai

    /// The system family; nil is the player's own.
    public var family: String? {
        switch self {
        case .sans: nil
        case .song: "Songti SC"
        case .kai: "Kaiti SC"
        }
    }
}

/// How text subtitles look. Every film shares it.
public struct SubtitleChoice: Codable, Equatable, Sendable {
    /// How far above the usual place, 0 to 100.
    public var position = 0
    /// Percent, 60 to 180.
    public var size = 100
    /// `0xRRGGBB`.
    public var color: UInt32 = 0xFFFFFF
    /// 0 to 6, as the slider shows it.
    public var outline = 3
    public var backing = SubtitleBacking.none
    public var face = SubtitleFace.sans

    public init() {}

    /// A setting that was not stored keeps its default.
    public init(from decoder: any Decoder) throws {
        let stored = try decoder.container(keyedBy: CodingKeys.self)
        position = try stored.value(.position, or: position)
        size = try stored.value(.size, or: size)
        color = try stored.value(.color, or: color)
        outline = try stored.value(.outline, or: outline)
        backing = try stored.value(.backing, or: backing)
        face = try stored.value(.face, or: face)
    }

    /// The outline width the player is asked for.
    public var playerOutline: Double {
        Double(outline) * SubtitleRules.outlineUnit
    }

    /// Stored values brought back into range.
    var checked: SubtitleChoice {
        var style = self
        style.position = min(max(position, 0), 100)
        style.size = min(max(size, SubtitleRules.size.lowerBound), SubtitleRules.size.upperBound)
        style.outline = min(max(outline, 0), SubtitleRules.outline.upperBound)
        style.color = min(color, 0xFFFFFF)
        return style
    }
}

public enum SubtitleRules {
    public static let size = 60...180
    public static let sizeStep = 5
    public static let outline = 0...6
    /// Puts 3 on the slider at the player's own default width.
    static let outlineUnit = 0.55
    public static let colors: [UInt32] = [0xFFFFFF, 0xFFE2AD, 0xFFE14D, 0x9FE0FF]

    public static func size(atShare share: Double) -> Int {
        let steps = (min(max(share, 0), 1) * Double(size.count - 1) / Double(sizeStep)).rounded()
        return size.lowerBound + Int(steps) * sizeStep
    }

    public static func share(ofSize value: Int) -> Double {
        Double(value - size.lowerBound) / Double(size.count - 1)
    }

    /// Made of pictures rather than text.
    public static func isGraphic(codec: String?) -> Bool {
        ["hdmv_pgs_subtitle", "dvd_subtitle", "dvb_subtitle", "xsub"].contains(codec ?? "")
    }

    /// Whether the track brings its own look, so that only size and position
    /// apply.
    public static func keepsOwnStyle(codec: String?) -> Bool {
        codec == "ass" || codec == "ssa" || isGraphic(codec: codec)
    }
}

/// How far subtitles go up so that the controls do not cover them.
public enum SubtitleLift {
    /// From the bottom of the screen to the lowest the subtitles may reach.
    public static let phoneSideways = 122.0
    public static let pad = 136.0
    public static let mac = 116.0
    /// Held upright, over the lower controls.
    public static let uprightGap = 22.0

    /// The player's own margin under text subtitles, in 720 lines. It grows
    /// with their size, a little less than in proportion. This is the Latin
    /// default font's at large sizes, the smallest; the CJK font's is about
    /// 34, which ends a little higher.
    static let marginLines = 27.0

    /// Where the picture is seen on a page that is not held upright. `fitted` is
    /// its size when it fits the window; filling or stretched it covers the
    /// whole layer. `stage` moves the layer about the middle of the window.
    public static func seen(
        window: CGSize, fitted: CGSize, fit: PictureFit, stage: PlayerStage
    ) -> CGRect {
        let drawn = fit == .fit ? fitted : window
        let width = drawn.width * stage.scale
        let height = drawn.height * stage.scale
        return CGRect(
            x: (window.width - width) / 2 + stage.offsetX,
            y: (window.height - height) / 2 + stage.offsetY, width: width, height: height)
    }

    /// The least position, 0 to 100, to a tenth. `picture` is where the picture is seen in
    /// the window and `controls` how far up from the window's bottom edge the
    /// subtitles have to stay. `scale` is the size of the text, 1
    /// for 100 %. `styled` tracks bring their own margin, which may be none.
    public static func percent(
        window: CGSize, picture: CGRect, controls: Double,
        scale: Double = 1, styled: Bool = false
    ) -> Double {
        guard controls > 0, picture.height > 0 else { return 0 }
        let needed = picture.maxY - (window.height - controls)
        let margin = styled ? 0 : picture.height * marginLines / 720 * scale
        guard needed > margin else { return 0 }
        let share = (needed - margin) / (picture.height - margin)
        return min(max((share * 1000).rounded(.up) / 10, 0), 100)
    }
}

/// The dark behind the controls. It lies over the video layer, subtitles
/// included, so with a subtitle chosen its lower half stays light over the text
/// and only then turns dark.
public enum SubtitleShade {
    public enum Layout: CaseIterable, Sendable { case sideways, upright, pad, mac }

    /// `location` from 0 at the top of the window to 1 at its bottom.
    public struct Stop: Equatable, Sendable {
        public var location: Double
        public var opacity: Double

        public init(_ location: Double, _ opacity: Double) {
            self.location = location
            self.opacity = opacity
        }
    }

    /// The most over the text.
    public static let overText = 0.18
    /// How far above their foot the dark begins: two lines and a long way in.
    static let lead = 150.0
    /// How far under the foot of upright subtitles the title is.
    static let uprightTitle = 36.0

    /// The gradient with no subtitle to read.
    public static func plain(_ layout: Layout) -> [Stop] {
        layout == .upright
            ? [Stop(0, 0.6), Stop(0.18, 0), Stop(0.46, 0), Stop(0.62, 0.72), Stop(1, 0.88)]
            : [Stop(0, 0.66), Stop(0.3, 0), Stop(0.48, 0), Stop(1, 0.82)]
    }

    /// `foot` is how far above the bottom edge the subtitles end, or where the
    /// controls make them end when they are higher; nil with none chosen.
    public static func stops(height: Double, foot: Double?, layout: Layout) -> [Stop] {
        let plain = plain(layout)
        guard let foot, height > 0, foot > 0, foot < height else { return plain }
        let top = plain[1].location
        let end = plain[plain.count - 1].opacity
        // Points above the bottom edge and the dark wanted there, going down.
        let below: [(Double, Double)] = switch layout {
        case .upright: [(foot - 1.25 * uprightTitle, 0.44), (foot - 2.5 * uprightTitle, 0.69)]
        case .sideways: [(96, 0.36), (64, 0.6)]
        case .pad: [(105, 0.36), (70, 0.58)]
        case .mac: [(92, 0.36), (64, 0.58)]
        }
        let clear = max(top, min(plain[2].location, 1 - (foot + lead) / height))
        var knots = [Stop(clear, 0)]
        for knot in [Stop(1 - foot / height, overText)]
            + below.map({ Stop(1 - $0.0 / height, $0.1) }) + [Stop(1, end)] {
            if knot.location > knots[knots.count - 1].location, knot.location <= 1 { knots.append(knot) }
        }
        return [plain[0], plain[1]] + smooth(knots)
    }

    /// A rising curve through the knots that never turns a corner, as stops
    /// close enough to draw it: a change of slope shows as an edge.
    private static func smooth(_ knots: [Stop]) -> [Stop] {
        guard knots.count > 1 else { return knots }
        let rises = zip(knots, knots.dropFirst()).map { ($1.opacity - $0.opacity) / ($1.location - $0.location) }
        // Flat where the dark begins; between two parts the harmonic mean of
        // their slopes, which cannot overshoot.
        var slopes = [0.0]
        for (before, after) in zip(rises, rises.dropFirst()) {
            slopes.append(before + after > 0 ? 2 * before * after / (before + after) : 0)
        }
        slopes.append(rises[rises.count - 1])
        var stops = [knots[0]]
        for index in rises.indices {
            let (from, to) = (knots[index], knots[index + 1])
            let width = to.location - from.location
            for step in 1...8 {
                let t = Double(step) / 8
                let (t2, t3) = (t * t, t * t * t)
                let opacity = (2 * t3 - 3 * t2 + 1) * from.opacity + (t3 - 2 * t2 + t) * width * slopes[index]
                    + (3 * t2 - 2 * t3) * to.opacity + (t3 - t2) * width * slopes[index + 1]
                stops.append(Stop(step == 8 ? to.location : from.location + width * t, opacity))
            }
        }
        return stops
    }
}

/// Remembered across launches.
public final class SubtitleStore {
    static let key = "subtitle.style"

    private let defaults: UserDefaults

    public var choice: SubtitleChoice {
        didSet {
            guard choice != oldValue, let data = try? JSONEncoder().encode(choice) else { return }
            defaults.set(data, forKey: Self.key)
        }
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        choice = defaults.data(forKey: Self.key)
            .flatMap { try? JSONDecoder().decode(SubtitleChoice.self, from: $0) }?.checked ?? SubtitleChoice()
    }
}
