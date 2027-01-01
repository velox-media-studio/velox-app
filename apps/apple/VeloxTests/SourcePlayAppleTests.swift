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

extension SharedPlayerTests {
@MainActor
@Suite("Playing a file of a source", .serialized)
struct SourcePlayAppleTests {
    private static let clipSeconds = 150

    @Test func openSeekCloseAndResume() async throws {
        let bench = try await PlayBench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        player.open(bench.request("First"))
        #expect(player.isConnecting)
        try await until("first plays") { player.status == .playing && player.position.positionMs > 0 }
        #expect(!player.isConnecting)
        #expect(player.title == "First.mov")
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

        player.open(bench.request("First"))
        try await until("resumes") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .seconds(1))
        #expect(player.position.positionMs >= 74_000)
        await bench.close()

        player.open(bench.request("First", startAt: .beginning))
        try await until("starts over") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .seconds(1))
        #expect(player.position.positionMs < 10_000)

        // To the end: the next file of the folder follows, and it counts as watched.
        player.seek(to: 149_500)
        try await until("goes on to the next") { player.title == "Second.mov" && player.status == .playing }
        #expect(player.queue?.index == 1 && player.queue?.total == 2)
        await bench.close()
        #expect(try await bench.entry("First").progress?.watched == true)
        await bench.shutDown()
    }

    @Test func closingWhileConnectingAndTwoQuickTaps() async throws {
        let bench = try await PlayBench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        player.open(bench.request("First"))
        await bench.close()
        try await Task.sleep(for: .milliseconds(800))
        #expect(player.status == .idle)
        #expect(player.sourceFailure == nil && player.errorInfo == nil)

        player.open(bench.request("First"))
        player.open(bench.request("Second"))
        try await until("second plays") { player.status == .playing && player.position.positionMs > 0 }
        try await Task.sleep(for: .milliseconds(500))
        #expect(player.title == "Second.mov")
        #expect(player.sourceFailure == nil)
        let path = await player.debugProperty("path")
        #expect(path?.hasSuffix("Second.mov") == true)
        await bench.close()
        await bench.shutDown()
    }

    @Test func aMissingFileSaysSoAndRemovingTheSourceStopsIt() async throws {
        let bench = try await PlayBench(clips: ["First", "Second"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared

        try FileManager.default.removeItem(at: bench.folder.appendingPathComponent("Second.mov"))
        player.open(bench.request("Second"))
        try await until("fails") { player.status == .error }
        let failure = try #require(player.sourceFailure)
        #expect(PlaybackProblem(SourceError(failure)) == .gone)
        await bench.close()

        player.open(bench.request("First"))
        try await until("plays") { player.status == .playing }
        let setup = CoreSourceSetupClient(host: bench.host, willRemove: {
            await PlayerModel.shared.closeSourceFile(of: $0)
        })
        try await setup.remove(source: bench.source)
        #expect(player.status == .idle && player.sourceFile == nil)
        await bench.shutDown()
    }

    @Test func thirtyOpensAndClosesLeaveNothingBehind() async throws {
        let bench = try await PlayBench(clips: ["First"], seconds: 10)
        defer { bench.remove() }
        let player = PlayerModel.shared
        func cycle(_ count: Int) async throws {
            for round in 0..<count {
                player.open(bench.request("First", startAt: .beginning))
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

    /// Something tapped over what is playing takes its place, and a title that
    /// is not there leaves nothing of the earlier one behind.
    @Test func aPlayFromTheLibraryHandsThePlayerOverCleanly() async throws {
        let bench = try await PlayBench(clips: ["First"], seconds: Self.clipSeconds)
        defer { bench.remove() }
        let player = PlayerModel.shared
        let app = bench.app()
        let good = PlayerContext(
            title: "First", startMs: 0, qualityLabelKey: nil,
            target: .file(sourceId: bench.source, path: "First.mov", fileId: nil))
        let gone = PlayerContext(
            title: "Gone", startMs: 0, qualityLabelKey: nil,
            target: .movie(movieId: 999_999, fileId: nil))

        #expect(app.playLibrary(good))
        try await until("plays") { player.status == .playing && player.position.positionMs > 0 }
        #expect(app.playLibrary(gone))
        #expect(player.status == .loading && player.position.positionMs == 0 && player.title == "Gone")
        try await until("fails") { player.status == .error }
        let failure = try #require(player.sourceFailure)
        #expect(PlaybackProblem(SourceError(failure)) == .gone)
        #expect(player.sourceFile == nil && player.errorInfo == nil && player.queue == nil)
        #expect(await player.debugProperty("idle-active") == "yes")

        // Closed while connecting: the answer opens nothing.
        app.dismissPlayer()
        #expect(app.playLibrary(good))
        app.dismissPlayer()
        try await Task.sleep(for: .seconds(1))
        #expect(!app.playerPresented && player.status == .idle && player.openRequest == nil)

        // A file from outside takes over, and another title over that.
        let outside = bench.folder.appendingPathComponent("missing.mov")
        #expect(app.playLibrary(gone))
        app.openLocalFile(outside)
        try await Task.sleep(for: .seconds(1))
        #expect(player.sourceFailure == nil && player.errorInfo?.category == .fileNotFound)
        app.dismissPlayer()

        #expect(app.playLibrary(gone))
        #expect(app.playLibrary(good))
        try await until("the newer one plays") {
            player.status == .playing && player.position.positionMs > 0
        }
        #expect(player.sourceFailure == nil && player.errorInfo == nil && player.title == "First.mov")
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
}

/// A core of its own with one folder source, and the player's surface in a window.
@MainActor
final class PlayBench {
    let root: URL
    let folder: URL
    let host: CoreHost
    let services: CoreServices
    let source: UInt64
    private let window: NSWindow

    /// `files` are written beside the clips, such as what a scan reads a title from.
    init(clips: [String], seconds: Int, files: [String: String] = [:]) async throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("velox-play-" + UUID().uuidString, isDirectory: true)
            .resolvingSymlinksInPath()
        folder = root.appendingPathComponent("clips", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for name in clips {
            try await Self.write(name, in: folder, seconds: seconds)
        }
        for (path, text) in files {
            try text.write(to: folder.appendingPathComponent(path), atomically: true, encoding: .utf8)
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

    private static func write(_ name: String, in folder: URL, seconds: Int) async throws {
        let url = folder.appendingPathComponent(name + ".mov")
        try FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try await writeClip(to: url, seconds: seconds)
    }

    func addClip(_ name: String, seconds: Int) async throws {
        try await Self.write(name, in: folder, seconds: seconds)
    }

    /// Another folder source beside the first.
    func addSource(_ name: String, clips: [String], seconds: Int) async throws -> UInt64 {
        let url = root.appendingPathComponent(name, isDirectory: true)
        for clip in clips { try await Self.write(clip, in: url, seconds: seconds) }
        try await CoreSourcesClient(host: host).addLocalFolder(url)
        return try #require(try await services.sources.list().map(\.id).first { $0 != source })
    }

    func app() -> AppModel {
        AppModel(
            client: CoreLibraryClient(host: host),
            configuration: LaunchConfiguration(arguments: ["-uiLang", "en"]), core: host)
    }

    /// The show the scan found, once all three episodes have their files.
    func episodes() async throws -> (ShowDetail, [EpisodeWithProgress]) {
        let client = CoreLibraryClient(host: host)
        for _ in 0..<300 {
            if let item = try await client.fetchLibrary().first(where: { $0.mediaType == .show }) {
                let detail = try await client.fetchShowDetail(id: item.id)
                let episodes = detail.seasons.flatMap(\.episodes).filter { $0.fileId != nil }
                if episodes.count == 3 { return (detail, episodes) }
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        let found = try await client.fetchLibrary()
        var seen = "\(found.map { "\($0.mediaType) \($0.title)" })"
        if let item = found.first(where: { $0.mediaType == .show }) {
            let detail = try await client.fetchShowDetail(id: item.id)
            seen += " \(detail.seasons.flatMap(\.episodes).map { "\($0.fileId ?? 0)" })"
        }
        Issue.record("the scan found no show with three episodes: \(seen)")
        throw CancellationError()
    }

    func request(_ name: String, startAt: SourcePlayStart = .resume) -> PlayRequest {
        PlayRequest(
            core: services.core,
            target: .file(sourceId: source, path: name + ".mov", fileId: nil), startAt: startAt,
            title: name + ".mov", file: PlayingSourceFile(sourceId: source, path: name + ".mov"))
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
    // A scan passes over videos under 1 MiB, so a short clip is noise at a
    // high bit rate.
    let short = seconds < 30
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: width, AVVideoHeightKey: height,
    ].merging(short ? [AVVideoCompressionPropertiesKey: [AVVideoAverageBitRateKey: 12_000_000]] : [:]) { a, _ in a })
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
        if short {
            arc4random_buf(CVPixelBufferGetBaseAddress(buffer), CVPixelBufferGetDataSize(buffer))
        } else {
            memset(CVPixelBufferGetBaseAddress(buffer), Int32(frame % 256), CVPixelBufferGetDataSize(buffer))
        }
        CVPixelBufferUnlockBaseAddress(buffer, [])
        adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: CMTimeScale(fps)))
    }
    input.markAsFinished()
    await writer.finishWriting()
    guard writer.status == .completed else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
}
#endif
