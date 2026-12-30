import Foundation
import Testing
@preconcurrency import VeloxCoreBindings
@testable import VeloxCore

/// Threads and file handles of this process: `/proc/self` on Linux, the Mach
/// thread list and `/dev/fd` on Apple systems.
nonisolated func processUsage() -> (threads: Int, files: Int) {
    func entries(_ path: String) -> Int {
        (try? FileManager.default.contentsOfDirectory(atPath: path).count) ?? 0
    }
    #if canImport(Darwin)
    var list: thread_act_array_t?
    var count: mach_msg_type_number_t = 0
    guard task_threads(mach_task_self_, &list, &count) == KERN_SUCCESS, let list else { return (0, 0) }
    for index in 0..<Int(count) {
        mach_port_deallocate(mach_task_self_, list[index])
    }
    vm_deallocate(
        mach_task_self_, vm_address_t(UInt(bitPattern: list)),
        vm_size_t(Int(count) * MemoryLayout<thread_t>.stride)
    )
    return (Int(count), entries("/dev/fd"))
    #else
    return (entries("/proc/self/task"), entries("/proc/self/fd"))
    #endif
}

extension CoreSuite {
    @Suite struct Leaks {
        /// After a warm-up, 50 more open and close cycles may not leave more
        /// than a few threads or files behind (pools grow and shrink by
        /// themselves). One leak per cycle would add at least 50.
        @Test(.timeLimit(.minutes(5))) func openingAndClosingFiftyTimesLeaksNothing() async throws {
            let sandbox = try Sandbox()
            defer { sandbox.remove() }
            func cycle() async throws {
                let (host, services) = try await openHost(sandbox)
                _ = try await services.sources.list()
                host.shutdown()
            }
            for _ in 0..<5 { try await cycle() }
            try await Task.sleep(for: .seconds(2))
            let before = processUsage()
            #expect(before.threads > 0 && before.files > 0)

            for _ in 0..<50 { try await cycle() }
            var after = processUsage()
            // Closing finishes on the core's own threads, so give it time to
            // settle before judging; the limits below allow for what stays.
            let deadline = Date().addingTimeInterval(30)
            while after.threads > before.threads || after.files > before.files, Date() < deadline {
                try await Task.sleep(for: .milliseconds(200))
                after = processUsage()
            }
            print("threads \(before.threads) -> \(after.threads), files \(before.files) -> \(after.files)")
            #expect(after.threads <= before.threads + 8)
            #expect(after.files <= before.files + 8)
        }
    }
}
