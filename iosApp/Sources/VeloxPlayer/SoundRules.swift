import Foundation

/// Everything the sound panel sets besides the delay. Every film shares it.
public struct SoundChoice: Codable, Equatable, Sendable {
    /// Percent, 100 to 200.
    public var boost = 100
    public var night = false
    /// Decibels for each band, -12 to 12.
    public var equalizer = EqualizerPreset.flat.gains

    public init() {}

    /// A setting that was not stored keeps its default.
    public init(from decoder: any Decoder) throws {
        let stored = try decoder.container(keyedBy: CodingKeys.self)
        boost = try stored.value(.boost, or: boost)
        night = try stored.value(.night, or: night)
        equalizer = try stored.value(.equalizer, or: equalizer)
    }

    /// Stored values brought back into range.
    var checked: SoundChoice {
        var sound = self
        sound.boost = min(max(boost, SoundRules.boost.lowerBound), SoundRules.boost.upperBound)
        sound.equalizer = equalizer.count == SoundRules.bands.count
            ? equalizer.map { min(max($0, -SoundRules.limit), SoundRules.limit) }
            : EqualizerPreset.flat.gains
        return sound
    }
}

public enum EqualizerPreset: String, CaseIterable, Sendable {
    case flat, bass, voice, cinema, night

    public var gains: [Double] {
        switch self {
        case .flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        case .bass: [7, 6, 4, 2, 0, 0, 0, 0, 0, 0]
        case .voice: [-4, -3, -1, 2, 5, 6, 5, 2, 0, -1]
        case .cinema: [5, 4, 2, 0, -1, 0, 2, 4, 5, 4]
        case .night: [-7, -5, -3, 0, 3, 5, 4, 1, -2, -4]
        }
    }
}

public enum SoundRules {
    public static let boost = 100...200
    public static let boostStep = 5
    /// Centre frequencies, in the order of the gains.
    public static let bands = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
    public static let limit = 12.0
    /// A point this close to zero goes to it.
    public static let snap = 0.75
    /// Decibels the height of the curve stands for: a little more than the two
    /// limits, so that a point at one is not cut by the edge.
    static let span = 28.0

    /// The boost of a slider dragged to `share` of its length.
    public static func boost(atShare share: Double) -> Int {
        let steps = (min(max(share, 0), 1) * Double(boost.count - 1) / Double(boostStep)).rounded()
        return boost.lowerBound + Int(steps) * boostStep
    }

    public static func share(ofBoost value: Int) -> Double {
        Double(value - boost.lowerBound) / Double(boost.count - 1)
    }

    /// The band under `share` of the curve's width.
    public static func band(atShare share: Double) -> Int {
        min(max(Int(share * Double(bands.count)), 0), bands.count - 1)
    }

    /// Where a band's point is, as a share of the width.
    public static func share(ofBand band: Int) -> Double {
        (Double(band) + 0.5) / Double(bands.count)
    }

    /// The gain at `share` of the curve's height, from the top.
    public static func gain(atShare share: Double) -> Double {
        let raw = min(max((0.5 - share) * span, -limit), limit)
        return abs(raw) <= snap ? 0 : (raw * 2).rounded() / 2
    }

    public static func share(ofGain gain: Double) -> Double {
        0.5 - gain / span
    }

    /// A finger now at `band` with `gain`, last at `from`: the bands it passed
    /// over go on the line between the two.
    public static func dragged(
        _ gains: [Double], from: Int?, to band: Int, gain: Double
    ) -> [Double] {
        guard gains.indices.contains(band) else { return gains }
        var wanted = gains
        if let from, gains.indices.contains(from), abs(band - from) > 1 {
            let start = gains[from]
            let step = band > from ? 1 : -1
            for passed in stride(from: from + step, to: band, by: step) {
                let part = Double(passed - from) / Double(band - from)
                wanted[passed] = ((start + (gain - start) * part) * 2).rounded() / 2
            }
        }
        wanted[band] = gain
        return wanted
    }

    /// One step of an adjustable element.
    public static func stepped(_ gain: Double, up: Bool) -> Double {
        min(max(gain + (up ? 1 : -1), -limit), limit)
    }

    /// The preset these gains are exactly.
    public static func preset(of gains: [Double]) -> EqualizerPreset? {
        EqualizerPreset.allCases.first { $0.gains == gains }
    }

    /// "31", "1k".
    public static func shortName(ofBand hertz: Int) -> String {
        hertz >= 1000 ? "\(hertz / 1000)k" : "\(hertz)"
    }
}

/// Lets a value that changes all the time go out at most once per interval,
/// and the last one always.
public struct SendGate: Sendable {
    public static let interval = 0.05

    private var sent = -Double.infinity
    private var waiting = false

    public init() {}

    public enum Answer: Equatable, Sendable {
        case send
        /// Call `due` after this many seconds.
        case wait(Double)
        /// A call to `due` is already coming and takes the newest value.
        case covered
    }

    public mutating func changed(at now: Double) -> Answer {
        if waiting { return .covered }
        let left = sent + Self.interval - now
        if left > 0 {
            waiting = true
            return .wait(left)
        }
        sent = now
        return .send
    }

    public mutating func due(at now: Double) {
        waiting = false
        sent = now
    }
}

/// Remembered across launches.
public final class SoundStore {
    static let key = "sound.general"

    private let defaults: UserDefaults

    public var choice: SoundChoice {
        didSet {
            guard choice != oldValue, let data = try? JSONEncoder().encode(choice) else { return }
            defaults.set(data, forKey: Self.key)
        }
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        choice = defaults.data(forKey: Self.key)
            .flatMap { try? JSONDecoder().decode(SoundChoice.self, from: $0) }?.checked ?? SoundChoice()
    }
}
