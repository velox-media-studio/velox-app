import Foundation
import Testing
@testable import VeloxPlayer
#if os(iOS)
import UIKit
#else
import AppKit
#endif

@MainActor
@Suite("Player surface ownership")
struct PlayerSurfaceOwnershipTests {
    #if os(iOS)
    private func makeWindow() -> (UIWindow, UIView) {
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 320, height: 180))
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        return (window, controller.view)
    }
    #else
    private func makeWindow() -> (NSWindow, NSView) {
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 320, height: 180),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        window.orderFrontRegardless()
        let container = window.contentView!
        container.layoutSubtreeIfNeeded()
        return (window, container)
    }
    #endif

    private func makeView(in container: AnyObject) -> PlayerSurfaceView {
        let view = PlayerSurfaceView(frame: CGRect(x: 0, y: 0, width: 320, height: 180))
        #if os(iOS)
        (container as! UIView).addSubview(view)
        #else
        (container as! NSView).addSubview(view)
        #endif
        return view
    }

    private func removeView(_ view: PlayerSurfaceView) {
        view.removeFromSuperview()
    }

    private func forceLayout(_ view: PlayerSurfaceView) {
        #if os(iOS)
        view.setNeedsLayout()
        view.layoutIfNeeded()
        #else
        view.needsLayout = true
        view.layoutSubtreeIfNeeded()
        #endif
    }

    @Test func closeAndImmediateReopenKeepsLayerOnNewPage() {
        let host = PlayerLayerHost()
        let (window, container) = makeWindow()
        defer {
            #if os(iOS)
            window.isHidden = true
            #else
            window.orderOut(nil)
            #endif
        }
        for _ in 0..<50 {
            let old = makeView(in: container)
            old.attach(host: host)
            #expect(host.layer.superlayer === old.layer)
            #expect(host.ownerView === old)

            removeView(old)
            #expect(host.layer.superlayer == nil)

            let new = makeView(in: container)
            new.attach(host: host)
            #expect(host.layer.superlayer === new.layer)
            #expect(host.ownerView === new)

            // The old page may still receive layout and window-removal callbacks.
            forceLayout(old)
            old.attach(host: host)
            #expect(host.layer.superlayer === new.layer)
            #expect(host.ownerView === new)

            removeView(new)
            removeView(old)
        }
    }

    /// SwiftUI attaches the host before the view reaches its window.
    @Test func pageAttachedBeforeEnteringTheWindowTakesTheLayer() {
        let host = PlayerLayerHost()
        let (window, container) = makeWindow()
        defer {
            #if os(iOS)
            window.isHidden = true
            #else
            window.orderOut(nil)
            #endif
        }
        for _ in 0..<50 {
            let first = makeView(in: container)
            first.attach(host: host)

            let second = PlayerSurfaceView(frame: CGRect(x: 0, y: 0, width: 320, height: 180))
            second.attach(host: host)
            #expect(host.ownerView === first)
            container.addSubview(second)
            #expect(host.ownerView === second)
            #expect(host.layer.superlayer === second.layer)

            // The outgoing page's updates must not take the layer back.
            first.attach(host: host)
            #expect(host.ownerView === second)

            removeView(first)
            removeView(second)
            #expect(host.layer.superlayer == nil)
        }
    }

    @Test func overlappingTransitionHandsLayerToCurrentAndThenWaitingPage() {
        let host = PlayerLayerHost()
        let (window, container) = makeWindow()
        defer {
            #if os(iOS)
            window.isHidden = true
            #else
            window.orderOut(nil)
            #endif
        }
        for _ in 0..<50 {
            let first = makeView(in: container)
            first.attach(host: host)
            #expect(host.layer.superlayer === first.layer)

            let second = makeView(in: container)
            second.attach(host: host)
            #expect(host.layer.superlayer === second.layer)
            #expect(host.ownerView === second)

            // Layout and scale callbacks from the outgoing page must not steal.
            forceLayout(first)
            first.attach(host: host)
            #expect(host.layer.superlayer === second.layer)

            // Leaving hands the layer to the page still in the window.
            removeView(second)
            #expect(host.layer.superlayer === first.layer)
            #expect(host.ownerView === first)

            removeView(first)
            #expect(host.layer.superlayer == nil)
        }
    }
}

@Suite("Player model invariants")
struct PlayerModelInvariantTests {
    @Test func skipClampsAtStartAndEnd() {
        #expect(PlayerModel.clampSkipTarget(target: -5_000, durationMs: 10_000) == 0)
        #expect(PlayerModel.clampSkipTarget(target: 9_000, durationMs: 10_000) == 9_000)
        #expect(PlayerModel.clampSkipTarget(target: 12_000, durationMs: 10_000) == 10_000)
        #expect(PlayerModel.clampSkipTarget(target: 12_000, durationMs: nil) == 12_000)
    }
}

@Suite("Player open gate")
struct PlayerOpenGateTests {
    private func snapshot(_ openId: UInt64, position: UInt64 = 0) -> PlayerSnapshot {
        var snapshot = PlayerSnapshot()
        snapshot.openId = openId
        snapshot.positionMs = position
        return snapshot
    }

    @Test func dropsStateOfOtherOpens() {
        var gate = PlayerOpenGate()
        #expect(gate.opened(7) == nil)
        #expect(gate.admit(snapshot(7)) != nil)
        #expect(gate.admit(snapshot(6)) == nil)
        #expect(gate.admit(snapshot(8)) == nil)
        #expect(gate.admit(snapshot(0)) == nil)
    }

    @Test func releasesStateThatArrivedBeforeTheId() {
        var gate = PlayerOpenGate()
        #expect(gate.admit(snapshot(2, position: 10)) == nil)
        #expect(gate.admit(snapshot(2, position: 20)) == nil)
        // A late snapshot of the replaced open must not push out the newer one.
        #expect(gate.admit(snapshot(1, position: 99)) == nil)
        #expect(gate.opened(2)?.positionMs == 20)
    }

    @Test func forgetsHeldStateOnReset() {
        var gate = PlayerOpenGate()
        _ = gate.admit(snapshot(3))
        gate.reset()
        #expect(gate.openId == nil)
        #expect(gate.opened(3) == nil)
    }
}

extension SharedPlayerTests {
/// Drives the shared model against the real session and player core, with short
/// silent audio files generated on the fly.
@MainActor
@Suite("Player open identity", .serialized)
struct PlayerOpenIdentityTests {
    private let model = PlayerModel.shared

    private func temporaryFile(_ name: String) -> URL {
        FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-\(UUID().uuidString)-\(name)")
    }

    /// 8 kHz mono 16-bit PCM silence.
    private func writeSilence(to url: URL, seconds: Int) throws {
        let rate: UInt32 = 8_000
        let payload = Int(rate) * seconds * 2
        var data = Data()
        func text(_ value: String) { data.append(contentsOf: Array(value.utf8)) }
        func number<T: FixedWidthInteger>(_ value: T) {
            withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
        }
        text("RIFF"); number(UInt32(36 + payload)); text("WAVE")
        text("fmt "); number(UInt32(16)); number(UInt16(1)); number(UInt16(1))
        number(rate); number(rate * 2); number(UInt16(2)); number(UInt16(16))
        text("data"); number(UInt32(payload))
        data.append(Data(count: payload))
        try data.write(to: url)
    }

    private func wait(_ timeout: Double = 15, _ condition: @MainActor () -> Bool) async -> Bool {
        await PlayerSelfTest.waitUntil(timeout: timeout, condition: condition)
    }

    private func isLoaded(durationMs: UInt64) -> Bool {
        guard model.status == .playing || model.status == .paused,
              let duration = model.durationMs else { return false }
        return abs(Int64(duration) - Int64(durationMs)) < 200
    }

    private func close() async {
        model.close()
        _ = await wait(3) { model.status == .idle }
    }

    /// The retry reloads inside the session; the page must accept what the
    /// reload reports.
    @Test func retryAfterAFailedOpenRecoversThePage() async throws {
        let url = temporaryFile("retry.wav")
        defer { try? FileManager.default.removeItem(at: url) }
        try Data("not a media file".utf8).write(to: url)

        model.open(url: url, title: "Retry")
        let failed = await wait { model.status == .error }
        #expect(failed, "status=\(model.status)")

        try writeSilence(to: url, seconds: 30)
        model.retry()
        let recovered = await wait { isLoaded(durationMs: 30_000) }
        #expect(recovered, "status=\(model.status) error=\(model.errorMessage ?? "")")
        #expect(model.errorInfo == nil)
        let position = model.position.positionMs
        let advanced = await wait { model.position.positionMs > position + 500 }
        #expect(advanced, "position stayed at \(model.position.positionMs)")

        // Retrying while nothing is wrong leaves the page alone.
        model.retry()
        #expect(model.status == .playing)
        await close()
    }

    @Test func rapidReopensNeverShowAnotherFile() async throws {
        let short = temporaryFile("short.wav")
        let long = temporaryFile("long.wav")
        defer {
            try? FileManager.default.removeItem(at: short)
            try? FileManager.default.removeItem(at: long)
        }
        try writeSilence(to: short, seconds: 4)
        try writeSilence(to: long, seconds: 9)

        for index in 0..<100 {
            let even = index % 2 == 0
            model.open(url: even ? short : long, title: "Open \(index)", paused: true)
            if index % 10 >= 8 {
                let loaded = await wait { isLoaded(durationMs: even ? 4_000 : 9_000) }
                #expect(loaded, "open \(index): status=\(model.status) duration=\(model.durationMs ?? 0)")
                #expect(model.title == "Open \(index)")
            } else {
                try await Task.sleep(for: .milliseconds(index % 3 == 0 ? 2 : 8))
            }
        }

        for name in ["Same 1", "Same 2", "Same 3"] {
            model.open(url: short, title: name, paused: true)
        }
        let loaded = await wait { isLoaded(durationMs: 4_000) }
        #expect(loaded, "status=\(model.status) duration=\(model.durationMs ?? 0)")
        // Leave time for anything still queued from the earlier opens.
        try await Task.sleep(for: .seconds(1))
        #expect(model.title == "Same 3")
        #expect(isLoaded(durationMs: 4_000))
        #expect(model.errorInfo == nil)
        await close()
    }

    @Test func draggingOverANetworkSeeksOnlyWhenTheFingerRests() async throws {
        let url = temporaryFile("rest.wav")
        defer { try? FileManager.default.removeItem(at: url) }
        try writeSilence(to: url, seconds: 30)

        model.open(url: url, title: "Rest", paused: true)
        #expect(await wait { isLoaded(durationMs: 30_000) })
        try await Task.sleep(for: .seconds(1))
        model.playsOverNetwork = true
        let before = model.debugDragSeeks
        let started = ContinuousClock.now
        for step in 1...30 {
            model.scrubMoved(to: Double(step) / 40)
        }
        #expect(model.debugDragSeeks == before, "no seek while the finger moves")
        #expect(model.position.shownMs == 22_500, "the time still follows it")
        #expect(await wait { model.debugDragSeeks == before + 1 })
        #expect(ContinuousClock.now - started >= .milliseconds(400))

        // Every report from the player puts back what it knows of this local
        // file, so what is set by hand has to wait for the last seek's reports.
        // The seek before has not landed: the next one waits for it.
        try await Task.sleep(for: .seconds(1))
        model.playsOverNetwork = true
        model.seeking = true
        model.scrubMoved(to: 0.25)
        try await Task.sleep(for: .milliseconds(700))
        #expect(model.debugDragSeeks == before + 1)
        model.seeking = false
        #expect(await wait { model.debugDragSeeks == before + 2 })

        // Lifting the finger seeks to the exact place, once, and nothing follows.
        try await Task.sleep(for: .seconds(1))
        model.playsOverNetwork = true
        model.scrubMoved(to: 0.5)
        model.scrubEnded(at: 0.5)
        try await Task.sleep(for: .milliseconds(700))
        #expect(model.debugDragSeeks == before + 2)
        #expect(await wait { abs(Int64(model.position.positionMs) - 15_000) < 200 })
        model.playsOverNetwork = false
        await close()
    }

    @Test func nothingKeepsTheProgressBarHeld() async throws {
        let url = temporaryFile("drag.wav")
        defer { try? FileManager.default.removeItem(at: url) }
        try writeSilence(to: url, seconds: 30)

        model.open(url: url, title: "Drag", paused: true)
        #expect(await wait { isLoaded(durationMs: 30_000) })
        model.scrubMoved(to: 0.5)
        #expect(model.position.isScrubbing)
        #expect(model.position.shownMs == 15_000)

        // Another film while the finger is still down.
        model.open(url: url, title: "Next", paused: true)
        #expect(!model.position.isScrubbing)
        #expect(await wait { isLoaded(durationMs: 30_000) })
        model.scrubMoved(to: 0.9)
        #expect(!model.position.isScrubbing, "the old drag does not reach the next film")
        model.scrubCancelled()

        // The app leaving the screen ends the drag where it was.
        model.scrubMoved(to: 0.5)
        #if os(iOS)
        NotificationCenter.default.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        #else
        NotificationCenter.default.post(name: NSApplication.didHideNotification, object: NSApp)
        #endif
        #expect(await wait { !model.position.isScrubbing })
        #expect(await wait { abs(Int64(model.position.positionMs) - 15_000) < 200 })
        // Back again, or the player stays held for the tests after this one.
        #if os(iOS)
        NotificationCenter.default.post(name: UIApplication.willEnterForegroundNotification, object: nil)
        #else
        NotificationCenter.default.post(name: NSApplication.didUnhideNotification, object: NSApp)
        #endif

        model.scrubMoved(to: 0.2)
        await close()
        #expect(!model.position.isScrubbing)
    }
}
}

nonisolated private final class WeakEngine: @unchecked Sendable {
    weak var engine: PlayerEngine?
}

@Suite("Player teardown")
struct PlayerTeardownTests {
    /// The owner lets go of the engine as soon as it asks for shutdown, and the
    /// teardown has to happen all the same.
    @Test(.timeLimit(.minutes(1))) func shutdownRunsAfterTheOwnerLetsGo() async {
        var skipped = 0
        for _ in 0..<200 {
            let held = WeakEngine()
            let ran = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                let engine = PlayerEngine(
                    layerPointer: 0,
                    cacheDirectory: NSTemporaryDirectory(),
                    onState: { _ in },
                    onPosition: { _, _, _ in }
                )
                held.engine = engine
                engine.shutdown { continuation.resume(returning: held.engine != nil) }
            }
            if !ran { skipped += 1 }
        }
        #expect(skipped == 0)
    }
}

@MainActor
@Suite("Player handle locking")
struct PlayerHandleLockTests {
    @Test func slowCallBlocksOnlyTeardown() throws {
        let host = PlayerLayerHost()
        let bridge = try MpvSwiftBridge(layerPointer: host.layerPointer)
        let entered = DispatchSemaphore(value: 0)
        let release = DispatchSemaphore(value: 0)
        let finishedOther = DispatchSemaphore(value: 0)
        let destroyed = DispatchSemaphore(value: 0)

        Thread {
            try? bridge.withHandle { _ in
                entered.signal()
                release.wait()
            }
        }.start()
        #expect(entered.wait(timeout: .now() + 5) == .success)

        Thread {
            try? bridge.setOption(name: "volume", value: "10")
            finishedOther.signal()
        }.start()
        #expect(finishedOther.wait(timeout: .now() + 2) == .success)

        Thread {
            bridge.terminateMpv()
            destroyed.signal()
        }.start()
        #expect(destroyed.wait(timeout: .now() + 0.3) == .timedOut)

        release.signal()
        #expect(destroyed.wait(timeout: .now() + 5) == .success)
        #expect(throws: (any Error).self) {
            try bridge.setOption(name: "volume", value: "20")
        }
    }
}

// MARK: - The shared player

/// The suites that drive `PlayerModel.shared` live in here. `.serialized` on a
/// suite orders only what is inside it, so they need one parent to take turns.
@Suite("Tests of the shared player", .serialized)
enum SharedPlayerTests {}
