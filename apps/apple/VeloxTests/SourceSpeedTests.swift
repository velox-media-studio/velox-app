// Main-thread time of one scroll step in a folder of 10,000 files, with names
// that fit one line and names that have to be shortened.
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

    @Test(arguments: ["VID_%06d.mp4", "Some.Rather.Long.Release.Name.Of.A.Recording.%06d.2160p.WEB-DL.DDP5.1.H.265.mp4"])
    func oneScrollStep(pattern: String) async throws {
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

        let names = (0..<10_000).map { String(format: pattern, $0) }
        let applying = cpuMilliseconds()
        client.listings[0].feed.send(listing(names))
        client.listings[0].feed.finish()
        await until { page.model.entries.count == 10_000 }
        window.layoutIfNeeded()
        try await Task.sleep(for: .milliseconds(500))
        let applied = cpuMilliseconds() - applying

        let scroll = try #require(scrollView(in: window))
        FolderRowCensus.peak = FolderRowCensus.alive
        // A busy machine slows whole rounds down, so the lowest median of a few
        // rounds is the cost of the work itself.
        var medians: [Double] = []
        for round in 1...5 {
            var steps: [Double] = []
            for _ in 0..<60 {
                let start = cpuMilliseconds()
                scroll.contentOffset.y += FolderLayout.phone.rowHeight + 20
                window.layoutIfNeeded()
                CATransaction.flush()
                try await Task.sleep(for: .milliseconds(40))
                steps.append(cpuMilliseconds() - start)
            }
            steps.sort()
            let median = steps[steps.count / 2]
            medians.append(median)
            print("SPEED \(pattern.prefix(3)) round \(round): scroll step median \(median) ms, p90 \(steps[steps.count * 9 / 10]) ms, max \(steps.last ?? 0) ms")
            if median <= 8 { break }
        }
        print("SPEED \(pattern.prefix(3)) first showing of 10000 files \(applied) ms, rows at most \(FolderRowCensus.peak)")
        #expect(scroll.contentOffset.y >= 59 * FolderLayout.phone.rowHeight)
        #expect(FolderRowCensus.peak <= SourceRules.rowLimit)
        #expect((medians.min() ?? .infinity) <= 8)
    }

    /// Back from a folder, the list is at the row it was left from, also when
    /// long names make every row two lines tall.
    @Test(arguments: [100, 10_000])
    func returnsToTheRowItCameFrom(count: Int) async throws {
        let client = ScriptedClient()
        let defaults = try #require(UserDefaults(suiteName: "velox.tests.return"))
        defaults.removePersistentDomain(forName: "velox.tests.return")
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
        let names = (0..<count).map {
            String(format: "Some.Rather.Long.Release.Name.Of.A.Recording.%06d.2160p.WEB-DL.DDP5.1.H.265.mp4", $0)
        }
        let entries = listing(names)
        let middle = count / 2
        session.cameFrom = entries.entries[middle].path
        client.listings[0].feed.send(entries)
        client.listings[0].feed.finish()
        await until { page.model.entries.count == count }
        window.layoutIfNeeded()
        try await Task.sleep(for: .seconds(1))

        let scroll = try #require(tallScrollView(in: window))
        // All rows are the same height here, so this is the height of one.
        let row = scroll.contentSize.height / CGFloat(count)
        let top = CGFloat(middle) * row
        if count > SourceRules.largeFolder { #expect(row > FolderLayout.phone.rowHeight, "long names take two lines") }
        #expect(scroll.contentOffset.y <= top + row)
        #expect(scroll.contentOffset.y + scroll.bounds.height >= top)
    }

    private func tallScrollView(in view: UIView) -> UIScrollView? {
        if let scroll = view as? UIScrollView, scroll.contentSize.height > 2000 { return scroll }
        return view.subviews.lazy.compactMap { tallScrollView(in: $0) }.first
    }
}
#endif
