import Foundation

/// How the picture fills the window.
public enum PictureFit: String, Codable, CaseIterable, Sendable {
    case fit, fill, stretch

    public var next: PictureFit {
        switch self {
        case .fit: .fill
        case .fill: .stretch
        case .stretch: .fit
        }
    }
}

public enum PictureDeinterlace: String, Codable, CaseIterable, Sendable {
    case auto, on, off
}

/// A shape forced on the picture; `auto` follows the file.
public enum PictureAspect: String, Codable, CaseIterable, Sendable {
    case auto, wide, classic, cinema, flat

    /// Width over height.
    public var ratio: Double? {
        switch self {
        case .auto: nil
        case .wide: 16.0 / 9
        case .classic: 4.0 / 3
        case .cinema: 21.0 / 9
        case .flat: 1.85
        }
    }

    public init(ratio: Double?) {
        self = Self.allCases.first { choice in
            guard let ratio, let own = choice.ratio else { return false }
            return abs(own - ratio) < 0.001
        } ?? .auto
    }
}

/// What every film shares.
public struct PictureGeneral: Codable, Equatable, Sendable {
    public var fit = PictureFit.fit
    public var brightness = 0
    public var contrast = 0
    public var saturation = 0
    public var gamma = 0
    public var hue = 0
    public var hdrPassthrough = true
    public var deinterlace = PictureDeinterlace.auto
    public var hardwareDecoding = true
    /// Black bars that are part of the film's frame are cut away.
    public var cropBars = false

    public init() {}

    /// A setting that was not stored keeps its default.
    public init(from decoder: any Decoder) throws {
        let stored = try decoder.container(keyedBy: CodingKeys.self)
        fit = try stored.value(.fit, or: fit)
        brightness = try stored.value(.brightness, or: brightness)
        contrast = try stored.value(.contrast, or: contrast)
        saturation = try stored.value(.saturation, or: saturation)
        gamma = try stored.value(.gamma, or: gamma)
        hue = try stored.value(.hue, or: hue)
        hdrPassthrough = try stored.value(.hdrPassthrough, or: hdrPassthrough)
        deinterlace = try stored.value(.deinterlace, or: deinterlace)
        hardwareDecoding = try stored.value(.hardwareDecoding, or: hardwareDecoding)
        cropBars = try stored.value(.cropBars, or: cropBars)
    }

    public var hasColourChanges: Bool {
        brightness != 0 || contrast != 0 || saturation != 0 || gamma != 0 || hue != 0
    }

    public mutating func resetColour() {
        (brightness, contrast, saturation, gamma, hue) = (0, 0, 0, 0, 0)
    }
}

extension KeyedDecodingContainer {
    func value<Value: Decodable>(_ key: Key, or fallback: Value) throws -> Value {
        try decodeIfPresent(Value.self, forKey: key) ?? fallback
    }
}

/// What is remembered for one film or show.
public struct PictureShape: Codable, Equatable, Sendable {
    public var aspect = PictureAspect.auto
    /// Clockwise: 0, 90, 180 or 270, on top of the file's own.
    public var rotation = 0

    public init(aspect: PictureAspect = .auto, rotation: Int = 0) {
        self.aspect = aspect
        self.rotation = rotation
    }

    public mutating func turn() {
        rotation = (rotation + 90) % 360
    }
}

/// Everything the picture panel sets.
public struct PictureChoice: Equatable, Sendable {
    public var general = PictureGeneral()
    public var shape = PictureShape()

    public init(general: PictureGeneral = PictureGeneral(), shape: PictureShape = PictureShape()) {
        self.general = general
        self.shape = shape
    }
}

/// The shapes set by hand, the latest last. A default shape needs no entry.
public struct PictureShapeMemory: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public var key: String
        public var shape: PictureShape
    }

    public static let limit = 200

    public private(set) var entries: [Entry] = []

    public init() {}

    public func shape(for key: String) -> PictureShape {
        entries.last { $0.key == key }?.shape ?? PictureShape()
    }

    public mutating func set(_ shape: PictureShape, for key: String) {
        entries.removeAll { $0.key == key }
        if shape != PictureShape() { entries.append(Entry(key: key, shape: shape)) }
        if entries.count > Self.limit { entries.removeFirst(entries.count - Self.limit) }
    }
}

/// Remembered across launches.
public final class PictureStore {
    static let generalKey = "picture.general"
    static let shapesKey = "picture.shapes"

    private let defaults: UserDefaults

    public var general: PictureGeneral {
        didSet { if general != oldValue { save(general, Self.generalKey) } }
    }

    private var shapes: PictureShapeMemory {
        didSet { if shapes != oldValue { save(shapes, Self.shapesKey) } }
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        general = Self.read(defaults, Self.generalKey) ?? PictureGeneral()
        shapes = Self.read(defaults, Self.shapesKey) ?? PictureShapeMemory()
    }

    public func shape(for key: String?) -> PictureShape {
        key.map { shapes.shape(for: $0) } ?? PictureShape()
    }

    public func setShape(_ shape: PictureShape, for key: String) {
        shapes.set(shape, for: key)
    }

    public func choice(for key: String?) -> PictureChoice {
        PictureChoice(general: general, shape: shape(for: key))
    }

    private static func read<Value: Decodable>(_ defaults: UserDefaults, _ key: String) -> Value? {
        defaults.data(forKey: key).flatMap { try? JSONDecoder().decode(Value.self, from: $0) }
    }

    private func save<Value: Encodable>(_ value: Value, _ key: String) {
        if let data = try? JSONEncoder().encode(value) { defaults.set(data, forKey: key) }
    }
}

public enum PictureRules {
    public static let range = -50...50
    /// A slider this close to the middle goes to it.
    public static let snap = 2

    /// The value of a slider dragged to `share` of its length.
    public static func value(atShare share: Double) -> Int {
        let value = Int((min(max(share, 0), 1) * 100).rounded()) - 50
        return abs(value) <= snap ? 0 : value
    }

    public static func share(of value: Int) -> Double {
        Double(value + 50) / 100
    }

    /// What a shape is remembered under, from a key of the list. A show
    /// shares one; nil when the show of an episode is not known.
    public static func memoryKey(queueKey: String, show: String?) -> String? {
        if queueKey.hasPrefix("episode:") { return showKey(show) }
        if queueKey.hasPrefix("movie:") {
            // The parts of a film share one.
            return queueKey.split(separator: ":").prefix(2).joined(separator: ":")
        }
        return queueKey.hasPrefix("file:") ? queueKey : nil
    }

    public static func showKey(_ show: String?) -> String? {
        show.map { "show:\($0)" }
    }

    /// A file outside the library's sources. The home folder moves between
    /// installs, so it is left out.
    public static func localKey(path: String, home: String = NSHomeDirectory()) -> String {
        let inside = path.hasPrefix(home + "/")
        return "local:" + (inside ? "~" + path.dropFirst(home.count) : path[...])
    }

    /// Width over height of what is painted. `file` already includes every
    /// rotation; a forced ratio is of the picture before it is turned.
    public static func shownAspect(
        file: Double, turnedOnSide: Bool, choice: PictureChoice, window: Double
    ) -> Double {
        if choice.general.fit != .fit, window > 0 { return window }
        guard let forced = choice.shape.aspect.ratio else { return file }
        return turnedOnSide ? 1 / forced : forced
    }

    /// Two fingers apart past this, or together past the other, of where they
    /// started.
    public static let pinchOut = 1.15
    public static let pinchIn = 0.87

    public static func pinched(from start: Double, to now: Double) -> PictureFit? {
        guard start > 0 else { return nil }
        let ratio = now / start
        return ratio > pinchOut ? .fill : ratio < pinchIn ? .fit : nil
    }
}
