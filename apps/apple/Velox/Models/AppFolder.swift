// The app's own folder, which the Files app and a computer can put videos into:
// what is in it, when a change has finished and whether it is a source.
// Foundation only, so that it is tested everywhere.
import Foundation

/// The extensions of the files the app offers to play.
/// Keep in step with crates/velox-scan/src/media.rs (VIDEO_EXTENSIONS).
nonisolated let playableExtensions = [
    "mkv", "mk3d", "mp4", "m4v", "mov", "avi", "wmv", "asf", "flv", "f4v",
    "webm", "ts", "m2ts", "mts", "mpg", "mpeg", "m2v", "vob", "ogv", "ogm",
    "rm", "rmvb", "3gp", "3g2", "divx", "dv", "mxf",
]

/// What is in a folder at one moment. Hidden entries are left out.
nonisolated struct FolderStamp: Sendable, Equatable {
    struct Item: Sendable, Equatable {
        var isFolder: Bool
        var size: UInt64
        var modified: TimeInterval
        /// Changes when another file takes the same name.
        var file: UInt64
    }

    /// By path below the folder.
    var items: [String: Item] = [:]

    var isEmpty: Bool { items.isEmpty }

    var hasVideo: Bool {
        items.contains { path, item in
            !item.isFolder && playableExtensions.contains((path as NSString).pathExtension.lowercased())
        }
    }

    /// The same for the same content, in every launch.
    var signature: String {
        var hash: UInt64 = 0xcbf2_9ce4_8422_2325
        for (path, item) in items.sorted(by: { $0.key < $1.key }) {
            // The time of a folder moves when hidden files come and go.
            let detail = item.isFolder ? "folder" : "\(item.size) \(item.modified) \(item.file)"
            for byte in "\(path)\u{0}\(detail)\u{0}".utf8 {
                hash = (hash ^ UInt64(byte)) &* 0x0000_0100_0000_01b3
            }
        }
        return "\(items.count)-" + String(hash, radix: 16)
    }

    /// `nil` when the folder cannot be read at all.
    static func read(_ root: URL, depth: Int = 16) -> FolderStamp? {
        var stamp = FolderStamp()
        guard stamp.add(root.path, prefix: "", depth: depth) else { return nil }
        return stamp
    }

    private mutating func add(_ directory: String, prefix: String, depth: Int) -> Bool {
        let manager = FileManager.default
        guard let names = try? manager.contentsOfDirectory(atPath: directory) else { return false }
        for name in names where !name.hasPrefix(".") {
            let path = directory + "/" + name
            // A file can leave between being listed and being looked at.
            guard let values = try? manager.attributesOfItem(atPath: path) else { continue }
            let isFolder = values[.type] as? FileAttributeType == .typeDirectory
            items[prefix + name] = Item(
                isFolder: isFolder,
                size: isFolder ? 0 : (values[.size] as? NSNumber)?.uint64Value ?? 0,
                modified: (values[.modificationDate] as? Date)?.timeIntervalSinceReferenceDate ?? 0,
                file: (values[.systemFileNumber] as? NSNumber)?.uint64Value ?? 0)
            if isFolder, depth > 0 { _ = add(path, prefix: prefix + name + "/", depth: depth - 1) }
        }
        return true
    }
}

/// Waits for a change in the folder to finish, then has it scanned once. It
/// only looks while something is changing.
actor FolderSettle {
    typealias Sleep = @Sendable (Duration) async throws -> Void

    private let read: @Sendable () -> FolderStamp?
    /// Also told each time the folder was looked at.
    private let observe: @Sendable (FolderStamp) async -> Void
    /// `false` when it did not happen and should be tried with the next change.
    private let scan: @Sendable (FolderStamp) async -> Bool
    private let quiet: Int
    private let sleep: Sleep
    private var scanned: String?
    private var running: Task<Void, Never>?

    /// - Parameters:
    ///   - scanned: The signature of the content scanned last.
    ///   - quiet: How many seconds the content has to stay the same.
    init(
        scanned: String?, quiet: Int = 3,
        read: @escaping @Sendable () -> FolderStamp?,
        observe: @escaping @Sendable (FolderStamp) async -> Void = { _ in },
        scan: @escaping @Sendable (FolderStamp) async -> Bool,
        sleep: @escaping Sleep = { try await Task.sleep(for: $0) }
    ) {
        self.scanned = scanned
        self.quiet = quiet
        self.read = read
        self.observe = observe
        self.scan = scan
        self.sleep = sleep
    }

    /// Something may have changed. Any number of calls while it is being looked
    /// into lead to one scan.
    func changed() {
        guard running == nil else { return }
        running = Task { await follow() }
    }

    /// Returns once nothing is being looked into.
    func settled() async {
        await running?.value
    }

    func stop() {
        running?.cancel()
    }

    private func follow() async {
        defer { running = nil }
        guard var last = read() else { return }
        await observe(last)
        var still = 0
        while !Task.isCancelled {
            do { try await sleep(.seconds(1)) } catch { return }
            guard let now = read() else { return }
            await observe(now)
            if now != last {
                last = now
                still = 0
                continue
            }
            still += 1
            guard still >= quiet else { continue }
            let signature = now.signature
            if signature != scanned, await scan(now) { scanned = signature }
            // Changes made while scanning are followed too.
            guard let after = read(), after != now else { return }
            last = after
            still = 0
        }
    }
}

/// The folder is a source only while there is a video in it.
nonisolated enum AppFolderRule {
    enum Step: Equatable { case add, remove, keep }

    /// - Parameter added: The source has been there since the folder last had
    ///   no video. If it is gone all the same, the user removed it.
    ///
    /// Once the step is taken, `added` is the same as `hasVideo`.
    static func step(hasVideo: Bool, hasSource: Bool, added: Bool) -> Step {
        if !hasVideo { return hasSource ? .remove : .keep }
        return hasSource || added ? .keep : .add
    }
}

nonisolated enum FirstRun {
    /// The first-run page stands while there is no source, until it has been
    /// skipped: after that it never comes back.
    static func wanted(sources: [SourceItem], skipped: Bool) -> Bool {
        sources.isEmpty && !skipped
    }
}
