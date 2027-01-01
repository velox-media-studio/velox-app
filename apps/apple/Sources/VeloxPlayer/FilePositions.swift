import Foundation

/// Where to go on with a file that has no library id: one opened on its own.
/// The rules are the core's for library files.
public enum FilePositionRules {
    /// A position before this is not gone back to.
    public static let minimumMs: UInt64 = 60_000
    /// A file seen this far counts as watched.
    public static let watchedPercent: UInt64 = 90
    /// How often the position is stored while the file plays.
    public static let saveSeconds = 15.0

    /// The position to keep, or nil when the file starts from the beginning
    /// next time. A duration of nil or zero is not known.
    public static func kept(positionMs: UInt64, durationMs: UInt64?, ended: Bool) -> UInt64? {
        guard !ended, positionMs >= minimumMs else { return nil }
        if let durationMs, durationMs > 0 {
            let seen = positionMs.multipliedReportingOverflow(by: 100)
            let watched = durationMs.multipliedReportingOverflow(by: watchedPercent)
            if seen.overflow || (!watched.overflow && seen.partialValue >= watched.partialValue) { return nil }
        }
        return positionMs
    }

    /// The size of the file, or nil when it cannot be read: the file then has
    /// no position kept, and plays all the same.
    public static func size(
        of url: URL,
        attributes: (String) throws -> [FileAttributeKey: Any] = { try FileManager.default.attributesOfItem(atPath: $0) }
    ) -> UInt64? {
        let found = try? attributes(url.resolvingSymlinksInPath().path)
        return (found?[.size] as? NSNumber)?.uint64Value
    }

    /// The size tells apart two files that had the same path one after the other.
    public static func key(path: String, size: UInt64, home: String = NSHomeDirectory()) -> String {
        "\(PictureRules.localKey(path: path, home: home)):\(size)"
    }
}

/// The positions kept, the latest last.
public struct FilePositionMemory: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public var key: String
        public var positionMs: UInt64
    }

    public static let limit = 200

    public private(set) var entries: [Entry] = []

    public init() {}

    public func position(for key: String) -> UInt64? {
        entries.last { $0.key == key }?.positionMs
    }

    /// nil forgets the file.
    public mutating func set(_ positionMs: UInt64?, for key: String) {
        entries.removeAll { $0.key == key }
        if let positionMs { entries.append(Entry(key: key, positionMs: positionMs)) }
        if entries.count > Self.limit { entries.removeFirst(entries.count - Self.limit) }
    }
}

/// Remembered across launches.
public final class FilePositionStore {
    static let defaultsKey = "playback.filePositions"

    private let defaults: UserDefaults

    private var memory: FilePositionMemory {
        didSet {
            guard memory != oldValue, let data = try? JSONEncoder().encode(memory) else { return }
            defaults.set(data, forKey: Self.defaultsKey)
        }
    }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        memory = defaults.data(forKey: Self.defaultsKey)
            .flatMap { try? JSONDecoder().decode(FilePositionMemory.self, from: $0) } ?? FilePositionMemory()
    }

    public func position(for key: String) -> UInt64? {
        memory.position(for: key)
    }

    public func record(positionMs: UInt64, durationMs: UInt64?, ended: Bool, for key: String) {
        memory.set(FilePositionRules.kept(positionMs: positionMs, durationMs: durationMs, ended: ended), for: key)
    }
}
