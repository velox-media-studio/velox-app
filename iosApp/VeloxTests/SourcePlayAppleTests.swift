// The real player on the real core, playing from a folder source. macOS only:
// it runs inside the app, with the player's surface in a window off screen.
#if os(macOS)
import AppKit
import AVFoundation
import Foundation
import SwiftUI
import Testing
@preconcurrency import VeloxCoreBindings
@testable import Velox
@testable import VeloxPlayer

@MainActor
@Suite("Playing a file of a source", .serialized)
struct SourcePlayAppleTests {
    private static let clipSeconds = 150

    @Test func openSeekCloseAndResume() async throws {
        let bench = try await Bench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        player.openSourceFile(bench.request("First"))
        #expect(player.isConnecting)
        try await until("first plays") { player.status == .playing && player.position.positionMs > 0 }
        #expect(!player.isConnecting)
        #expect(player.title == "First")
        #expect((player.durationMs ?? 0) > 149_000)

        // Past the first minute, so that it counts as started.
        player.seek(to: 75_000)
        try await until("seeked") { player.position.positionMs >= 75_000 }
        try await Task.sleep(for: .seconds(1))
        await bench.close()
        #expect(player.status == .idle && player.sourceFile == nil)

        // What the folder page shows right after closing.
        let saved = try await bench.entry("First")
        #expect((saved.progress?.positionMs ?? 0) >= 74_000)

        player.openSourceFile(bench.request("First"))
        try await until("resumes") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .seconds(1))
        #expect(player.position.positionMs >= 74_000)
        await bench.close()

        player.openSourceFile(bench.request("First", startAt: .beginning))
        try await until("starts over") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .seconds(1))
        #expect(player.position.positionMs < 10_000)

        // To the end: it counts as watched.
        player.seek(to: 149_500)
        try await until("ends") { player.status == .ended }
        await bench.close()
        #expect(try await bench.entry("First").progress?.watched == true)
        await bench.shutDown()
    }

    @Test func closingWhileConnectingAndTwoQuickTaps() async throws {
        let bench = try await Bench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        player.openSourceFile(bench.request("First"))
        await bench.close()
        try await Task.sleep(for: .milliseconds(800))
        #expect(player.status == .idle)
        #expect(player.sourceFailure == nil && player.errorInfo == nil)

        player.openSourceFile(bench.request("First"))
        player.openSourceFile(bench.request("Second"))
        try await until("second plays") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .milliseconds(500))
        #expect(player.title == "Second")
        #expect(player.sourceFailure == nil)
        let path = await player.debugProperty("path")
        #expect(path?.hasSuffix("Second.mov") == true)
        await bench.close()
        await bench.shutDown()
    }

    @Test func aMissingFileSaysSoAndRemovingTheSourceStopsIt() async throws {
        let bench = try await Bench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        try FileManager.default.removeItem(at: bench.folder.appendingPathComponent("Second.mov"))
        player.openSourceFile(bench.request("Second"))
        try await until("fails") { player.status == .error }
        let failure = try #require(player.sourceFailure)
        #expect(PlaybackProblem(SourceError(failure)) == .gone)
        await bench.close()

        player.openSourceFile(bench.request("First"))
        try await until("plays") { player.status == .playing }
        let setup = CoreSourceSetupClient(host: bench.host, willRemove: {
            await PlayerModel.shared.closeSourceFile(of: $0)
        })
        try await setup.remove(source: bench.source)
        #expect(player.status == .idle && player.sourceFile == nil)
        await bench.shutDown()
    }

    @Test func thirtyOpensAndClosesLeaveNothingBehind() async throws {
        let bench = try await Bench(clips: ["First"], seconds: 10)
        defer { bench.remove() }
        let player = PlayerModel.shared
        func cycle(_ count: Int) async throws {
            for round in 0..<count {
                player.openSourceFile(bench.request("First", startAt: .beginning))
                // Every third one is given up while still connecting.
                if round % 3 != 2 {
                    try await until("round \(round) plays") { player.status == .playing }
                }
                await bench.close()
            }
        }
        try await cycle(5)
        try await Task.sleep(for: .seconds(2))
        let before = (threads: threadCount(), files: openFileCount())
        try await cycle(30)
        try await Task.sleep(for: .seconds(2))
        let after = (threads: threadCount(), files: openFileCount())
        print("velox-leak threads \(before.threads) -> \(after.threads), files \(before.files) -> \(after.files)")
        // Pools of the system grow and shrink by a few; 30 rounds of a leak
        // would be 30 more.
        #expect(after.threads < before.threads + 15)
        #expect(after.files < before.files + 10)
        await bench.shutDown()
    }

    private func threadCount() -> Int {
        var list: thread_act_array_t?
        var count: mach_msg_type_number_t = 0
        guard task_threads(mach_task_self_, &list, &count) == KERN_SUCCESS else { return 0 }
        if let list {
            for index in 0..<Int(count) { mach_port_deallocate(mach_task_self_, list[index]) }
            vm_deallocate(
                mach_task_self_, vm_address_t(bitPattern: list),
                vm_size_t(count) * vm_size_t(MemoryLayout<thread_t>.stride))
        }
        return Int(count)
    }

    private func openFileCount() -> Int {
        (0..<getdtablesize()).filter { fcntl($0, F_GETFD) != -1 }.count
    }

    /// The library puts the player page up first and looks the file up after.
    /// Nothing of an earlier open, and no spinner, may stay behind.
    @Test func aLibraryLookupHandsThePlayerOverCleanly() async throws {
        let bench = try await Bench(clips: ["First"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared
        let app = AppModel(
            client: CoreLibraryClient(host: bench.host),
            configuration: LaunchConfiguration(arguments: []), core: bench.host)
        let playback = try #require(app.playback)
        // A file of a folder gets its record when it is first played.
        player.openSourceFile(bench.request("First"))
        try await until("plays once") { player.status == .playing && player.position.positionMs > 0 }
        await bench.close()
        let listed = try await bench.entry("First").fileId
        let good = PlayerContext(
            title: "First", startMs: 0, qualityLabelKey: nil, fileId: try #require(listed))
        let gone = PlayerContext(title: "Gone", startMs: 0, qualityLabelKey: nil, fileId: 999_999)

        // Not found, after a film that was playing: its picture and state go at
        // once, and the page ends in an error of its own.
        #expect(app.playLibrary(good))
        try await until("plays") { player.status == .playing && player.position.positionMs > 0 }
        #expect(app.playLibrary(gone))
        #expect(player.status == .loading && player.sourceFile == nil && player.position.positionMs == 0)
        await playback.finishLookup()
        try await Task.sleep(for: .seconds(1))
        #expect(player.status == .error && playback.problem == .gone)
        #expect(player.sourceFile == nil && player.errorInfo == nil && player.sourceFailure == nil)
        #expect(await player.debugProperty("idle-active") == "yes")

        // Closed while looking: the answer opens nothing.
        app.dismissPlayer()
        #expect(app.playLibrary(good))
        app.dismissPlayer()
        try await Task.sleep(for: .seconds(1))
        #expect(!app.playerPresented && player.status == .idle && player.sourceFile == nil)
        #expect(playback.problem == nil)

        // Something else tapped while looking: a file from outside, after which
        // the failed lookup says nothing, and another title, which plays.
        let outside = bench.folder.appendingPathComponent("missing.mov")
        #expect(app.playLibrary(gone))
        app.openLocalFile(outside)
        try await Task.sleep(for: .seconds(1))
        #expect(playback.problem == nil && player.errorInfo?.category == .fileNotFound)
        app.dismissPlayer()

        #expect(app.playLibrary(gone))
        #expect(app.playLibrary(good))
        try await until("the newer one plays") {
            player.status == .playing && player.position.positionMs > 0
        }
        #expect(playback.problem == nil && player.errorInfo == nil && player.title == "First")
        app.dismissPlayer()
        await bench.close()
        await bench.shutDown()
    }

    private func until(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            guard Date() < deadline else {
                Issue.record("timed out: \(what), status \(PlayerModel.shared.status)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}

/// A core of its own with one folder source, and the player's surface in a window.
@MainActor
private final class Bench {
    let root: URL
    let folder: URL
    let host: CoreHost
    let services: CoreServices
    let source: UInt64
    private let window: NSWindow

    init(clips: [String], seconds: Int) async throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-play-" + UUID().uuidString, isDirectory: true)
            .resolvingSymlinksInPath()
        folder = root.appendingPathComponent("clips", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for name in clips {
            try await writeClip(to: folder.appendingPathComponent(name + ".mov"), seconds: seconds)
        }
        host = CoreHost(
            settings: CoreSettings(
                dataDirectory: root.appendingPathComponent("data", isDirectory: true),
                cacheDirectory: root.appendingPathComponent("cache", isDirectory: true),
                documentsDirectory: nil, language: "en-US"),
            secrets: MemorySecretStore(), bookmarks: PathBookmarks())
        host.start()
        services = try #require(await host.services())
        try await CoreSourcesClient(host: host).addLocalFolder(folder)
        source = try #require(try await services.sources.list().first).id

        window = NSWindow(
            contentRect: NSRect(x: -20000, y: -20000, width: 640, height: 360),
            styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: PlayerSurface(host: PlayerModel.shared.layerHost))
        window.orderFrontRegardless()
        // The player's session saves into the library it was made with, and
        // this core has a new one.
        await withCheckedContinuation { continuation in
            PlayerModel.shared.shutdown { continuation.resume() }
        }
        let host = host
        PlayerModel.shared.library = { host.library(waitingUpTo: $0) }
    }

    func request(_ name: String, startAt: SourcePlayStart = .resume) -> SourceFileRequest {
        SourceFileRequest(
            core: services.core, sourceId: source, path: name + ".mov", fileId: nil, title: name,
            startAt: startAt)
    }

    func close() async {
        await withCheckedContinuation { continuation in
            PlayerModel.shared.close { continuation.resume() }
        }
    }

    func entry(_ name: String) async throws -> FolderEntry {
        let listing = CoreSourcesClient(host: host).openFolder(
            FolderRef(sourceId: source), order: FolderOrder(), showAll: false)
        defer { listing.cancel() }
        var last: FolderSnapshot?
        while let next = try await listing.next() { last = next }
        return try #require(last?.entries.first { $0.name == name + ".mov" })
    }

    func shutDown() async {
        await withCheckedContinuation { continuation in
            PlayerModel.shared.shutdown { continuation.resume() }
        }
        PlayerModel.shared.library = nil
        host.shutdown()
    }

    func remove() {
        window.close()
        try? FileManager.default.removeItem(at: root)
    }
}

/// An H.264 clip whose brightness changes, without sound.
private nonisolated func writeClip(to url: URL, seconds: Int) async throws {
    let width = 320, height = 180, fps = 5
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: width, AVVideoHeightKey: height,
    ])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey as String: width, kCVPixelBufferHeightKey as String: height,
    ])
    writer.add(input)
    guard writer.startWriting() else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
    writer.startSession(atSourceTime: .zero)
    for frame in 0..<(seconds * fps) {
        while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(2)) }
        var buffer: CVPixelBuffer?
        CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_32BGRA, nil, &buffer)
        guard let buffer else { throw CocoaError(.fileWriteUnknown) }
        CVPixelBufferLockBaseAddress(buffer, [])
        memset(CVPixelBufferGetBaseAddress(buffer), Int32(frame % 256), CVPixelBufferGetDataSize(buffer))
        CVPixelBufferUnlockBaseAddress(buffer, [])
        adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: CMTimeScale(fps)))
    }
    input.markAsFinished()
    await writer.finishWriting()
    guard writer.status == .completed else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
}
#endif
