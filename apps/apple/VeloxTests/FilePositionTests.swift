import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

@Suite("Positions of files opened on their own")
struct FilePositionTests {
    private func kept(_ position: UInt64, of duration: UInt64? = 1_000_000, ended: Bool = false) -> UInt64? {
        FilePositionRules.kept(positionMs: position, durationMs: duration, ended: ended)
    }

    @Test func aMinuteInAndBeforeNineTenthsIsKept() {
        #expect(kept(59_999) == nil)
        #expect(kept(60_000) == 60_000)
        #expect(kept(899_999) == 899_999)
        #expect(kept(900_000) == nil)
        #expect(kept(1_000_000) == nil)
        #expect(kept(70_000, ended: true) == nil)
        #expect(kept(70_000, of: nil) == 70_000)
        #expect(kept(70_000, of: 0) == 70_000)
    }

    @Test func theSizeAndThePlaceMakeTheKey() {
        let key = FilePositionRules.key(path: "/home/a/Films/one.mp4", size: 12, home: "/home/a")
        #expect(key == "local:~/Films/one.mp4:12")
        #expect(key != FilePositionRules.key(path: "/home/a/Films/one.mp4", size: 13, home: "/home/a"))
    }

    @Test func aSizeThatCannotBeReadIsNoSize() {
        let url = URL(fileURLWithPath: "/nowhere/one.mp4")
        #expect(FilePositionRules.size(of: url) == nil)
        #expect(FilePositionRules.size(of: url) { _ in throw CocoaError(.fileReadNoPermission) } == nil)
        #expect(FilePositionRules.size(of: url) { _ in [:] } == nil)
        #expect(FilePositionRules.size(of: url) { _ in [.size: NSNumber(value: 12)] } == 12)
    }

    @Test func theOldestGoesFirst() {
        var memory = FilePositionMemory()
        for index in 0...FilePositionMemory.limit { memory.set(70_000, for: "\(index)") }
        #expect(memory.entries.count == FilePositionMemory.limit)
        #expect(memory.position(for: "0") == nil)
        #expect(memory.position(for: "1") == 70_000)
        // Set again, it is the latest.
        memory.set(80_000, for: "1")
        memory.set(70_000, for: "new")
        #expect(memory.position(for: "1") == 80_000)
        #expect(memory.position(for: "2") == nil)
        memory.set(nil, for: "1")
        #expect(memory.position(for: "1") == nil)
    }

    @Test func theStoreRemembersAcrossLaunchesAndForgetsAFinishedFile() throws {
        let suite = "FilePositionTests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        FilePositionStore(defaults: defaults).record(positionMs: 70_000, durationMs: 100_000, ended: false, for: "a")
        let store = FilePositionStore(defaults: defaults)
        #expect(store.position(for: "a") == 70_000)
        store.record(positionMs: 95_000, durationMs: 100_000, ended: false, for: "a")
        #expect(FilePositionStore(defaults: defaults).position(for: "a") == nil)
    }
}
