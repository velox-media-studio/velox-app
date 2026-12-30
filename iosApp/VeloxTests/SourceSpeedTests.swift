// Main-thread time of one scroll step in a folder of 5,000 files.
#if os(iOS)
import Foundation
import SwiftUI
import Testing
import UIKit
@testable import Velox

@MainActor
@Suite("Large folder speed", .serialized)
struct SourceSpeedTests {
    private func cpuMilliseconds() -> Double {
        Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)) / 1e6
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        if let scroll = view as? UIScrollView, scroll.contentSize.height > 10_000 { return scroll }
        return view.subviews.lazy.compactMap { scrollView(in: $0) }.first
    }

    @Test func oneScrollStep() async throws {
        let client = ScriptedClient()
        let defaults = try #require(UserDefaults(suiteName: "velox.tests.speed"))
        defaults.removePersistentDomain(forName: "velox.tests.speed")
        let session = SourcesSession(
            client: client, preferences: SourcePreferences(defaults: defaults), locale: Locale(identifier: "zh-Hans")
        )
        let page = FolderPageState(client: client, folder: testFolder)
        let scene = try #require(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(
            rootView: FolderPageView(folder: testFolder, session: session, state: page)
        )
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        await until("the page to ask for the folder") { !client.listings.isEmpty }

        let names = (0..<5000).map { String(format: "VID_%06d.mp4", $0) }
        let applying = cpuMilliseconds()
        client.listings[0].feed.send(listing(names))
        client.listings[0].feed.finish()
        await until { page.model.entries.count == 5000 }
        window.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(500))
        let applied = cpuMilliseconds() - applying

        let scroll = try #require(scrollView(in: window))
        FolderRowCensus.peak = FolderRowCensus.alive
        var steps: [Double] = []
        for _ in 0..<60 {
            let start = cpuMilliseconds()
            scroll.contentOffset.y += FolderLayout.phone.rowHeight
            window.layoutIfNeeded()
            CATransaction.flush()
            try await Task.sleep(for: .milliseconds(40))
            steps.append(cpuMilliseconds() - start)
        }
        steps.sort()
        let median = steps[steps.count / 2]
        let slow = steps[steps.count * 9 / 10]
        print("SPEED scroll step median \(median) ms, p90 \(slow) ms, max \(steps.last ?? 0) ms")
        print("SPEED first showing of 5000 files \(applied) ms, rows at most \(FolderRowCensus.peak)")
        #expect(scroll.contentOffset.y >= 59 * FolderLayout.phone.rowHeight)
        #expect(FolderRowCensus.peak <= SourceRules.rowLimit)
        #expect(median <= 8)
    }
}
#endif
