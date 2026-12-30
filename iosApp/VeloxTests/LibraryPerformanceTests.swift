#if os(iOS) && DEBUG
import Foundation
import SwiftUI
import Testing
import UIKit
@testable import Velox

/// CPU time the calling thread has used.
private func threadSeconds() -> Double {
    var time = timespec()
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &time)
    return Double(time.tv_sec) + Double(time.tv_nsec) / 1_000_000_000
}

private func footprintMegabytes() -> Double {
    var info = task_vm_info_data_t()
    var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
    let result = withUnsafeMutablePointer(to: &info) {
        $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
            task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
        }
    }
    return result == KERN_SUCCESS ? Double(info.phys_footprint) / 1_048_576 : 0
}

private struct Host: View {
    let client: any LibraryBrowseClient
    let app: AppModel
    @Namespace private var namespace

    var body: some View {
        NavigationStack {
            LibraryView(client: client, namespace: namespace, showSources: {})
        }
        .environment(app)
    }
}

@Suite("Library page: ten thousand titles", .serialized)
@MainActor
struct LibraryPerformanceTests {
    private func scrollView(in view: UIView) -> UIScrollView? {
        if let scroll = view as? UIScrollView, scroll.contentSize.height > scroll.bounds.height * 3 { return scroll }
        for child in view.subviews {
            if let found = scrollView(in: child) { return found }
        }
        return nil
    }

    @Test func openingAndScrolling() async throws {
        let client = SampleLibraryBrowseClient(caseName: "tenk")
        // The sample builds its titles once; a real library has them on disk.
        _ = try await client.page(WallQuery(), offset: 0, limit: 60)
        let app = AppModel(
            client: EmptyLibraryClient(), configuration: LaunchConfiguration(arguments: []),
            continueWatching: nil, browse: client
        )
        let scene = try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let window = UIWindow(windowScene: scene)

        let start = threadSeconds()
        window.rootViewController = UIHostingController(rootView: Host(client: client, app: app))
        window.isHidden = false
        window.layoutIfNeeded()
        var scroll: UIScrollView?
        for _ in 0..<100 where scroll == nil {
            try await Task.sleep(for: .milliseconds(10))
            window.layoutIfNeeded()
            scroll = scrollView(in: window)
        }
        let opening = (threadSeconds() - start) * 1000
        let wall = try #require(scroll)
        print("library-open-cpu-ms \(opening)")
        #expect(opening <= 150)

        func travel() async throws {
            let bottom = wall.contentSize.height - wall.bounds.height
            for step in 0...40 {
                let part = step <= 20 ? Double(step) / 20 : Double(40 - step) / 20
                wall.contentOffset.y = bottom * part
                try await Task.sleep(for: .milliseconds(120))
            }
        }
        try await travel()
        let settled = footprintMegabytes()
        try await travel()
        try await travel()
        let after = footprintMegabytes()
        print("library-memory-mb first \(settled) third \(after)")
        #expect(after - settled < 40)
        window.isHidden = true
    }
}
#endif
