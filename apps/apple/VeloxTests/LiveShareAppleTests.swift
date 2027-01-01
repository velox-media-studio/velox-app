// The app's screens and player on a real WebDAV share: screenshots of the way
// from a folder to the picture and back, and the time from a tap to the first
// picture. macOS only, skipped unless `VELOX_DEMO_ADDRESS` is set. The share is
// the one `LiveShareUITests` describes.
#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

private nonisolated let demo = ProcessInfo.processInfo.environment

extension SharedPlayerTests {
@MainActor
@Suite("A live share", .enabled(if: demo["VELOX_DEMO_ADDRESS"] != nil), .serialized)
struct LiveShareAppleTests {
    @Test func browsePlayAndComeBack() async throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-live-" + UUID().uuidString, isDirectory: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let host = CoreHost(
            settings: CoreSettings(
                dataDirectory: root.appendingPathComponent("data", isDirectory: true),
                cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
                documentsDirectory: nil, language: "zh-CN"),
            secrets: MemorySecretStore(), bookmarks: PathBookmarks())
        host.start()
        _ = try #require(await host.services())
        await withCheckedContinuation { continuation in
            PlayerModel.shared.shutdown { continuation.resume() }
        }
        PlayerModel.shared.library = { host.library(waitingUpTo: $0) }

        let draft = SourceDraft(
            kind: demo["VELOX_DEMO_KIND"] == "smb" ? .smb : .webdav, address: try #require(demo["VELOX_DEMO_ADDRESS"]),
            username: demo["VELOX_DEMO_USER"], password: demo["VELOX_DEMO_PASSWORD"])
        let connection = try await CoreSourceSetupClient(host: host).startConnect(draft).result()
        let source = try await connection.save(name: "Demo share", checkOnOpen: false, selections: [])

        let app = AppModel(
            client: EmptyLibraryClient(),
            configuration: LaunchConfiguration(arguments: ["-uiLang", "zh-Hans", "-uiAppearance", "dark"]),
            core: host)
        let size = NSSize(width: 1100, height: 700)
        let view = NSHostingView(
            rootView: RootView(initialTab: .sources)
                .environment(app)
                .environment(\.locale, app.locale)
                .preferredColorScheme(.dark))
        let window = NSWindow(
            contentRect: NSRect(origin: NSPoint(x: -20000, y: -20000), size: size),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.contentView = view
        window.setContentSize(size)
        window.orderFrontRegardless()
        defer { window.close() }

        let folder = FolderRef(sourceId: source.id, path: "Movies")
        app.sources.open(folder)
        try await Task.sleep(for: .seconds(3))
        try capture(view, "01-folder")

        let first = try await entry("Harbor Morning 1080p.mp4", in: folder, host: host)
        #expect(app.play(SourcePlayRequest(folder: folder, file: first, resume: false)))
        _ = try await untilPicture()
        PlayerModel.shared.seek(to: 90_000)
        // Before the controls hide themselves.
        try await Task.sleep(for: .seconds(1))
        try capture(view, "02-playing-controls")
        try await captureFrame("02-playing-frame")

        app.dismissPlayer()
        try await Task.sleep(for: .seconds(3))
        try capture(view, "03-progress")
        let saved = try await entry("Harbor Morning 1080p.mp4", in: folder, host: host)
        #expect((saved.progress?.positionMs ?? 0) >= 90_000)

        for name in ["Harbor Morning 1080p.mp4", "Mountain Railway 2160p.mp4"] {
            let file = try await entry(name, in: folder, host: host)
            var times: [Int] = []
            for _ in 0..<5 {
                let start = ContinuousClock.now
                #expect(app.play(SourcePlayRequest(folder: folder, file: file, resume: false)))
                let time = try await untilPicture(since: start)
                times.append(time)
                app.dismissPlayer()
                await withCheckedContinuation { continuation in
                    PlayerModel.shared.close { continuation.resume() }
                }
                try await Task.sleep(for: .seconds(1))
            }
            print("velox-timing \(name.contains("2160") ? "4K" : "1080p") ms \(times) median \(times.sorted()[2])")
        }

        await withCheckedContinuation { continuation in
            PlayerModel.shared.shutdown { continuation.resume() }
        }
        PlayerModel.shared.library = nil
        host.shutdown()
    }

    /// Runs when whoever serves the share limits its speed, so that a film is
    /// not read in full, and carries out what is written to the control file.
    @Test(.enabled(if: demo["VELOX_DEMO_CONTROL"] != nil))
    func aJumpAfterTheServerIsGoneEndsInAnError() async throws {
        let root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-lost-" + UUID().uuidString, isDirectory: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let host = CoreHost(
            settings: CoreSettings(
                dataDirectory: root.appendingPathComponent("data", isDirectory: true),
                cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
                documentsDirectory: nil, language: "zh-CN"),
            secrets: MemorySecretStore(), bookmarks: PathBookmarks())
        host.start()
        let services = try #require(await host.services())
        let player = PlayerModel.shared
        await withCheckedContinuation { continuation in player.shutdown { continuation.resume() } }
        player.library = { host.library(waitingUpTo: $0) }
        let draft = SourceDraft(
            kind: .webdav, address: try #require(demo["VELOX_DEMO_ADDRESS"]),
            username: demo["VELOX_DEMO_USER"], password: demo["VELOX_DEMO_PASSWORD"])
        let connection = try await CoreSourceSetupClient(host: host).startConnect(draft).result()
        let source = try await connection.save(name: "Demo share", checkOnOpen: false, selections: [])

        player.open(PlayRequest(
            core: services.core,
            target: .file(sourceId: source.id, path: "Movies/1 Short.mp4", fileId: nil), title: "1 Short.mp4"))
        _ = try await untilPicture()
        // The second of the list, with a mode of its own: both must survive.
        try await until("the folder is listed") { player.queueItems.count == 2 }
        player.setQueueMode(.repeatOne)
        player.next()
        try await until("the second") { player.queue?.index == 1 && player.title == "2 Long.mp4" }
        _ = try await untilPicture()
        try await server("stop")
        player.seek(to: 250_000)
        var last = ""
        let start = ContinuousClock.now
        while player.status != .error, ContinuousClock.now - start < .seconds(100) {
            let now = "status \(player.status) seeking \(player.seeking) connection \(player.connection)"
            if now != last { print("velox-lost \(ContinuousClock.now - start) \(now)") }
            last = now
            try await Task.sleep(for: .milliseconds(200))
        }
        print("velox-lost \(ContinuousClock.now - start) ended as \(player.status)")
        #expect(player.status == .error)

        try await server("start")
        let retried = ContinuousClock.now
        player.retry()
        _ = try await untilPicture()
        print("velox-lost retried in \(ContinuousClock.now - retried) at \(player.position.positionMs)")
        #expect(player.position.positionMs >= 249_000)
        #expect(player.queue?.index == 1 && player.queue?.total == 2)
        #expect(player.queue?.mode == .repeatOne && player.title == "2 Long.mp4")
        try await Task.sleep(for: .seconds(3))
        #expect(player.status == .playing && player.position.positionMs >= 251_000)

        await withCheckedContinuation { continuation in player.shutdown { continuation.resume() } }
        player.library = nil
        host.shutdown()
    }

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        let start = ContinuousClock.now
        while !condition() {
            guard ContinuousClock.now - start < .seconds(30) else {
                Issue.record("timed out: \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    private func server(_ command: String) async throws {
        let path = try #require(demo["VELOX_DEMO_CONTROL"])
        try command.write(toFile: path, atomically: true, encoding: .utf8)
        while FileManager.default.fileExists(atPath: path) { try await Task.sleep(for: .milliseconds(100)) }
        try await Task.sleep(for: .seconds(1))
    }

    /// Milliseconds until the player is showing moving picture.
    private func untilPicture(since start: ContinuousClock.Instant = .now) async throws -> Int {
        let player = PlayerModel.shared
        while ContinuousClock.now - start < .seconds(30) {
            if player.status == .playing, await player.debugProperty("core-idle") == "no",
                await player.debugProperty("video-params/w") != nil
            {
                let elapsed = (ContinuousClock.now - start).components
                return Int(elapsed.seconds * 1000 + elapsed.attoseconds / 1_000_000_000_000_000)
            }
            try await Task.sleep(for: .milliseconds(5))
        }
        throw CocoaError(.featureUnsupported)
    }

    private func entry(_ name: String, in folder: FolderRef, host: CoreHost) async throws -> FolderEntry {
        let listing = CoreSourcesClient(host: host).openFolder(folder, order: FolderOrder(), showAll: false)
        defer { listing.cancel() }
        var last: FolderSnapshot?
        while let next = try await listing.next() { last = next }
        return try #require(last?.entries.first { $0.name == name })
    }

    /// The window as the app draws it. This works with the screen locked, when
    /// the system refuses to capture windows, but leaves the video layer out:
    /// `captureFrame` saves that.
    private func capture(_ view: NSView, _ name: String) throws {
        view.layoutSubtreeIfNeeded()
        let bitmap = try #require(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        try save(bitmap, name)
    }

    /// The picture the player last presented.
    private func captureFrame(_ name: String) async throws {
        let (shot, problem) = await PlayerModel.shared.debugScreenshotRaw()
        let frame = try #require(shot, "\(problem ?? "")")
        let provider = try #require(CGDataProvider(data: Data(frame.data) as CFData))
        let image = try #require(
            CGImage(
                width: frame.width, height: frame.height, bitsPerComponent: 8, bitsPerPixel: 32,
                bytesPerRow: frame.stride, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        try save(NSBitmapImageRep(cgImage: image), name)
    }

    private func save(_ bitmap: NSBitmapImageRep, _ name: String) throws {
        let directory = try #require(demo["VELOX_SHOTS"])
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: directory + "/mac-\(name).png"))
    }
}
}
#endif
