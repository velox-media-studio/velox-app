// Says when something in a folder changed, with the system's file events. No
// polling: nothing runs while nothing happens.
#if canImport(Darwin)
import Darwin
import Foundation

nonisolated final class FolderWatcher: @unchecked Sendable {
    private struct Key: Hashable {
        var path: String
        var file: UInt64
    }

    private let root: URL
    private let changed: @Sendable () -> Void
    /// Each watched entry holds a file descriptor, and a process has few.
    private let limit: Int
    private let queue = DispatchQueue(label: "velox.folder.watch")
    private var sources: [Key: any DispatchSourceFileSystemObject] = [:]

    init(root: URL, limit: Int = 64, changed: @escaping @Sendable () -> Void) {
        self.root = root
        self.limit = limit
        self.changed = changed
    }

    var count: Int { queue.sync { sources.count } }

    /// Watches the folder, its folders and the files written to last: a copy
    /// that pauses and goes on changes no folder.
    func watch(_ stamp: FolderStamp) {
        queue.sync {
            var wanted = [Key(path: "", file: 0)]
            wanted += stamp.items.filter(\.value.isFolder).sorted { $0.key < $1.key }
                .map { Key(path: $0.key, file: $0.value.file) }
            wanted += stamp.items.filter { !$0.value.isFolder }
                .sorted { ($0.value.modified, $0.key) > ($1.value.modified, $1.key) }
                .map { Key(path: $0.key, file: $0.value.file) }
            let kept = Set(wanted.prefix(limit))
            for (key, source) in sources where !kept.contains(key) {
                source.cancel()
                sources[key] = nil
            }
            for key in kept where sources[key] == nil {
                sources[key] = source(key.path.isEmpty ? root.path : root.path + "/" + key.path)
            }
        }
    }

    func stop() {
        queue.sync {
            sources.values.forEach { $0.cancel() }
            sources = [:]
        }
    }

    private func source(_ path: String) -> (any DispatchSourceFileSystemObject)? {
        let descriptor = open(path, O_EVTONLY)
        guard descriptor >= 0 else { return nil }
        let source = DispatchSource.makeFileSystemObjectSource(
            fileDescriptor: descriptor, eventMask: [.write, .extend, .delete, .rename, .link], queue: queue)
        let changed = changed
        source.setEventHandler { changed() }
        source.setCancelHandler { close(descriptor) }
        source.resume()
        return source
    }

    deinit {
        sources.values.forEach { $0.cancel() }
    }
}
#endif
