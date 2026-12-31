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
    public static let uprightGap = 8.0

    /// The player's own margin under text subtitles, in 720 lines. It grows
    /// with their size.
    static let marginLines = 34.0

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
