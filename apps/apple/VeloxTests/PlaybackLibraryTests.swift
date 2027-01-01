import Foundation
import Testing
#if canImport(VeloxPlayerLogic)
@testable import VeloxPlayerLogic
#else
@testable import VeloxPlayer
#endif

struct PlaybackLibraryTests {
    @Test func aLibraryThatCannotBeLoadedSaysWhy() {
        let library = PlaybackLibrary(path: "/nonexistent/Libmpv")
        #expect(throws: PlaybackLibrary.Failure.self) { try library.load() }
        #expect(library.failure?.reason.contains("/nonexistent/Libmpv") == true)
    }

    @Test func simultaneousCallsGetTheSameAnswer() async {
        let library = PlaybackLibrary(path: "/usr/lib/libz.dylib")
        await withTaskGroup(of: Bool.self) { group in
            for _ in 0..<8 { group.addTask { (try? library.load()) != nil } }
            for await loaded in group { #expect(loaded) }
        }
        #expect(library.failure == nil)
    }
}
