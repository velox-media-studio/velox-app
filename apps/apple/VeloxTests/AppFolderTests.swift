import Foundation
import Testing
@testable import Velox

/// A folder the test changes as the seconds pass.
private nonisolated final class ScriptedFolder: @unchecked Sendable {
    private let lock = NSLock()
    private var content = FolderStamp()
    private var second = 0
    private var reads = 0
    private var scans: [(second: Int, names: [String])] = []
    /// What happens during a given second.
    var script: [Int: @Sendable (inout FolderStamp) -> Void] = [:]

    var readCount: Int { lock.withLock { reads } }
    var scanned: [(second: Int, names: [String])] { lock.withLock { scans } }

    func change(_ edit: (inout FolderStamp) -> Void) { lock.withLock { edit(&content) } }

    func read() -> FolderStamp {
        lock.withLock {
            reads += 1
            return content
        }
    }

    func sleep() {
        lock.withLock {
            second += 1
            script[second]?(&content)
        }
    }

    func scan(_ stamp: FolderStamp) -> Bool {
        lock.withLock { scans.append((second, stamp.items.keys.sorted())) }
        return true
    }

    func settle(scanned: String?) -> FolderSettle {
        FolderSettle(
            scanned: scanned, read: { self.read() }, scan: { self.scan($0) },
            sleep: { _ in self.sleep() })
    }
}

private nonisolated func file(_ size: UInt64, id: UInt64 = 1) -> FolderStamp.Item {
    FolderStamp.Item(isFolder: false, size: size, modified: 0, file: id)
}

@Suite("App folder")
struct AppFolderTests {
    @Test func aFileStillBeingCopiedIsNotScannedYet() async {
        let folder = ScriptedFolder()
        folder.change { $0.items["a.mkv"] = file(1) }
        for second in 1...6 {
            folder.script[second] = { $0.items["a.mkv"] = file(UInt64(second) + 1) }
        }
        let settle = folder.settle(scanned: FolderStamp().signature)
        await settle.changed()
        await settle.settled()
        // Last grew in second 6, and then kept still for three.
        #expect(folder.scanned.map(\.second) == [9])
    }

    @Test func manyChangesLeadToOneScan() async {
        let folder = ScriptedFolder()
        folder.script = [1: { $0.items["a"] = file(1) }, 2: { $0.items["b"] = file(1, id: 2) }]
        let settle = folder.settle(scanned: FolderStamp().signature)
        for _ in 0..<20 { await settle.changed() }
        await settle.settled()
        #expect(folder.scanned.map(\.names) == [["a", "b"]])
    }

    @Test func nothingNewIsNotScannedAndNothingKeepsLooking() async {
        let folder = ScriptedFolder()
        folder.change { $0.items["a"] = file(5) }
        let settle = folder.settle(scanned: folder.read().signature)
        await settle.changed()
        await settle.settled()
        #expect(folder.scanned.isEmpty)
        let reads = folder.readCount
        try? await Task.sleep(for: .milliseconds(100))
        #expect(folder.readCount == reads)
    }

    @Test func renamesAndRemovalsAreScanned() async {
        let folder = ScriptedFolder()
        folder.change { $0.items["a"] = file(5) }
        let before = folder.read().signature
        folder.change { $0.items = ["b": file(5)] }
        let settle = folder.settle(scanned: before)
        await settle.changed()
        await settle.settled()
        folder.change { $0.items = [:] }
        await settle.changed()
        await settle.settled()
        #expect(folder.scanned.map(\.names) == [["b"], []])
    }

    @Test func whatChangesWhileScanningIsScannedToo() async {
        let folder = ScriptedFolder()
        folder.change { $0.items["a"] = file(1) }
        let settle = FolderSettle(
            scanned: nil, read: { folder.read() },
            scan: { stamp in
                _ = folder.scan(stamp)
                if stamp.items.count == 1 { folder.change { $0.items["b"] = file(1, id: 2) } }
                return true
            },
            sleep: { _ in folder.sleep() })
        await settle.changed()
        await settle.settled()
        #expect(folder.scanned.map(\.names) == [["a"], ["a", "b"]])
    }

    @Test func hiddenEntriesDoNotCount() throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-stamp-" + UUID().uuidString, isDirectory: true)
        let manager = FileManager.default
        try manager.createDirectory(at: root.appendingPathComponent(".Trash"), withIntermediateDirectories: true)
        defer { try? manager.removeItem(at: root) }
        try Data("x".utf8).write(to: root.appendingPathComponent(".Trash/old.mkv"))
        try Data("x".utf8).write(to: root.appendingPathComponent(".hidden"))
        #expect(try #require(FolderStamp.read(root)).isEmpty)
        try manager.createDirectory(at: root.appendingPathComponent("Shows"), withIntermediateDirectories: true)
        try Data("abc".utf8).write(to: root.appendingPathComponent("Shows/one.mkv"))
        let stamp = try #require(FolderStamp.read(root))
        #expect(stamp.items.keys.sorted() == ["Shows", "Shows/one.mkv"])
        #expect(stamp.items["Shows/one.mkv"]?.size == 3)
        #expect(FolderStamp.read(root.appendingPathComponent("missing")) == nil)
    }

    @Test func onlyAPlayableFileCounts() {
        func stamp(_ paths: [String], folders: [String] = []) -> FolderStamp {
            var stamp = FolderStamp()
            for path in paths + folders {
                stamp.items[path] = .init(isFolder: folders.contains(path), size: 1, modified: 0, file: 1)
            }
            return stamp
        }
        #expect(!stamp([]).hasVideo)
        #expect(!stamp(["a.srt", "notes.txt", "mkv"]).hasVideo)
        #expect(!stamp([], folders: ["Old.mkv"]).hasVideo)
        #expect(stamp(["a.MKV"]).hasVideo)
        #expect(stamp(["a.srt", "Shows/one.mp4"], folders: ["Shows"]).hasVideo)
    }

    @Test func theSourceFollowsTheVideos() {
        typealias Rule = AppFolderRule
        // A new install with an empty folder.
        #expect(Rule.step(hasVideo: false, hasSource: false, added: false) == .keep)
        // The first video, and the same after the folder was emptied.
        #expect(Rule.step(hasVideo: true, hasSource: false, added: false) == .add)
        // The last video deleted, and an empty source left by an earlier version.
        #expect(Rule.step(hasVideo: false, hasSource: true, added: true) == .remove)
        #expect(Rule.step(hasVideo: false, hasSource: true, added: false) == .remove)
        #expect(Rule.step(hasVideo: true, hasSource: true, added: true) == .keep)
        // Removed by the user while there were videos.
        #expect(Rule.step(hasVideo: true, hasSource: false, added: true) == .keep)
    }

    @Test func firstRunStandsWhileThereIsNoSource() {
        let folder = SourceItem(id: 1, kind: .local, name: "Velox", displayAddress: appFolderAddress, state: .online)
        #expect(FirstRun.wanted(sources: [], skipped: false))
        #expect(!FirstRun.wanted(sources: [], skipped: true))
        #expect(!FirstRun.wanted(sources: [folder], skipped: false))
        #expect(!FirstRun.wanted(sources: [folder], skipped: true))
    }
}
