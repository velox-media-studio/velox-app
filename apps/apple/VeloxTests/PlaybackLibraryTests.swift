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
        // Any library the system has will do; Linux runs these tests too.
        #if os(Linux)
        let path = "libz.so.1"
        #else
        let path = "/usr/lib/libz.dylib"
        #endif
        let library = PlaybackLibrary(path: path)
        await withTaskGroup(of: Bool.self) { group in
            for _ in 0..<8 { group.addTask { (try? library.load()) != nil } }
            for await loaded in group { #expect(loaded) }
        }
        #expect(library.failure == nil)
    }
}
