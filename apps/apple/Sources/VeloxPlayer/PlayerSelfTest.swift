#if DEBUG
import Darwin
import Foundation
import QuartzCore
import VeloxCoreBindings
#if os(iOS)
import UIKit
#else
import AppKit
import ImageIO
import UniformTypeIdentifiers
#endif

/// Debug-only in-process acceptance harness. It is compiled into Debug builds
/// only and has no entry in Release. Results are written as JSON into the app's
/// Documents directory (or `-veloxTestOut` absolute path on macOS).
@MainActor
public enum PlayerSelfTest {
    struct Failure: Error, CustomStringConvertible {
        let message: String
        var description: String { message }
    }

    struct SeededRNG {
        var state: UInt64
        mutating func next() -> UInt64 {
            state = state &* 6364136223846793005 &+ 1442695040888963407
            return state
        }
        mutating func int(_ range: ClosedRange<Int>) -> Int {
            let span = UInt64(range.upperBound - range.lowerBound + 1)
            return range.lowerBound + Int(next() % span)
        }
    }

    struct FrameAnalysis {
        let frame: Int?
        let cornerErrors: [Int]
        let contentWidth: Int
        let contentHeight: Int
        let hasSideBars: Bool
        let sideBarBlack: Bool
    }

    static func argument(_ flag: String) -> String? {
        let args = ProcessInfo.processInfo.arguments
        guard let index = args.firstIndex(of: flag), args.indices.contains(index + 1) else { return nil }
        return args[index + 1]
    }

    static func flag(_ name: String) -> Bool {
        ProcessInfo.processInfo.arguments.contains(name)
    }

    static func documentsDirectory() -> URL {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory())
    }

    static func resolveOutput(_ raw: String?) -> URL {
        if let raw, raw.hasPrefix("/") { return URL(fileURLWithPath: raw) }
        let docs = documentsDirectory()
        return docs.appendingPathComponent(raw ?? "selftest-result.json")
    }

    static func mediaURL(_ name: String) -> URL? {
        if name.hasPrefix("/") { return URL(fileURLWithPath: name) }
        if let dir = argument("-veloxTestMedia") {
            let candidate = URL(fileURLWithPath: dir).appendingPathComponent(name)
            if FileManager.default.fileExists(atPath: candidate.path) { return candidate }
        }
        if let resource = Bundle.main.url(forResource: name, withExtension: nil) {
            return resource
        }
        let docs = documentsDirectory().appendingPathComponent(name)
        if FileManager.default.fileExists(atPath: docs.path) { return docs }
        return nil
    }

    public static func runFromLaunchArgumentsIfRequested() -> Bool {
        guard let scenario = argument("-veloxSelfTest") else { return false }
        let outURL = resolveOutput(argument("-veloxTestOut"))
        Task { @MainActor in
            // Give the window/scene a moment to attach the shared CAMetalLayer.
            try? await Task.sleep(for: .milliseconds(600))
            var result: [String: Any]
            do {
                switch scenario {
                case "basic": result = try await runBasic()
                case "stress": result = try await runStress()
                case "shutdown": result = try await runShutdown()
                case "bench": result = try await runBench()
                case "idle": result = try await runIdle()
                case "perf": result = try await runPerf()
                case "stale": result = try await runStale()
                case "cycle": result = try await runCycle()
                case "wakeups": result = try await runWakeups()
                case "shot": result = try await runShot()
                default: result = ["ok": false, "error": "unknown scenario \(scenario)"]
                }
            } catch {
                result = ["ok": false, "error": String(describing: error)]
            }
            result["scenario"] = scenario
            writeJSON(result, to: outURL)
            if scenario == "shutdown" || scenario == "idle" || (scenario == "stress" && flag("-veloxHold")) {
                // Keep the process alive briefly so the host can attach `leaks`.
                try? await Task.sleep(for: .seconds(12))
            }
            exit(result["ok"] as? Bool == true ? 0 : 1)
        }
        return true
    }

    static func writeJSON(_ object: [String: Any], to url: URL) {
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let data = try JSONSerialization.data(withJSONObject: object, options: [.prettyPrinted, .sortedKeys])
            let tmp = url.appendingPathExtension("tmp")
            try data.write(to: tmp)
            try? FileManager.default.removeItem(at: url)
            try FileManager.default.moveItem(at: tmp, to: url)
        } catch {
            print("PlayerSelfTest: failed to write \(url.path): \(error)")
        }
    }

    static func waitUntil(timeout: Double, condition: @MainActor () -> Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(25))
        }
        return condition()
    }

    static func openModel(_ url: URL, paused: Bool = false, startAtMs: UInt64? = nil) async throws {
        let model = PlayerModel.shared
        model.open(url: url, title: url.lastPathComponent, startAtMs: startAtMs, paused: paused)
        // Generous on purpose: this catches a stuck open. How long opening takes
        // is measured by the bench scenario, and a busy machine can need well
        // over ten seconds for the first one after a launch.
        let loaded = await waitUntil(timeout: 60) {
            model.status != .loading && model.status != .idle
        }
        if !loaded {
            throw Failure(message: "timeout loading \(url.lastPathComponent), status=\(model.status) error=\(model.errorMessage ?? "")")
        }
        if model.status == .error {
            throw Failure(message: "error loading \(url.lastPathComponent): \(model.errorMessage ?? "")")
        }
    }

    static func waitPlaying(_ model: PlayerModel, timeout: Double = 8) async throws {
        let ok = await waitUntil(timeout: timeout) { model.status == .playing }
        if !ok {
            throw Failure(message: "not playing, status=\(model.status), error=\(model.errorMessage ?? "")")
        }
    }

    static func waitSeekSettled(_ model: PlayerModel, to ms: UInt64, timeout: Double = 6) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        var sawTarget = false
        while Date() < deadline {
            let timePos = await model.debugProperty("time-pos").flatMap { Double($0) }
            if let timePos, abs(timePos * 1000.0 - Double(ms)) <= 120.0, !model.seeking {
                sawTarget = true
                break
            }
            try? await Task.sleep(for: .milliseconds(60))
        }
        guard sawTarget else { return false }
        try? await Task.sleep(for: .milliseconds(220))
        return true
    }

    static func exactSeek(_ model: PlayerModel, to ms: UInt64) async {
        let before = model.debugSeekCompletions
        model.seek(to: ms)
        let done = await waitUntil(timeout: 6.0) { model.debugSeekCompletions > before && !model.seeking }
        if done {
            _ = await waitSeekSettled(model, to: ms)
        } else {
            _ = await waitSeekSettled(model, to: ms)
        }
    }

    static func disableSubtitles(_ model: PlayerModel) async {
        _ = await waitUntil(timeout: 4) {
            model.tracks.contains(where: { $0.type == .subtitle })
        }
        model.selectSubtitleTrack(nil)
        try? await Task.sleep(for: .milliseconds(150))
    }

    // MARK: - Debug probe handshake (simulator screenshots)

    static func probeDirectory() -> URL {
        let dir = documentsDirectory().appendingPathComponent("velox-probe", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    static func probe(
        id: Int,
        label: String,
        expectedFrame: Int
    ) async throws -> Int? {
        guard flag("-veloxProbe") else { return nil }
        let dir = probeDirectory()
        let request: [String: Any] = [
            "id": id,
            "label": label,
            "expectedFrame": expectedFrame,
        ]
        writeJSON(request, to: dir.appendingPathComponent("request.json"))
        let ackURL = dir.appendingPathComponent("ack-\(id).json")
        let acked = await waitUntil(timeout: 15) {
            FileManager.default.fileExists(atPath: ackURL.path)
        }
        guard acked, let data = try? Data(contentsOf: ackURL),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw Failure(message: "probe \(label) timed out waiting for host screenshot")
        }
        try? FileManager.default.removeItem(at: ackURL)
        if let actual = object["actualFrame"] as? Int { return actual }
        return nil
    }

    // MARK: - Screenshot analysis (macOS screenshot-raw)

    static func analyze(_ shot: MpvSwiftBridge.RawScreenshot) -> FrameAnalysis {
        let w = shot.width
        let h = shot.height
        let rowStride = shot.stride
        func pixel(_ x: Int, _ y: Int) -> (r: Int, g: Int, b: Int) {
            let xx = max(0, min(w - 1, x))
            let yy = max(0, min(h - 1, y))
            let offset = yy * rowStride + xx * 4
            if offset + 2 >= shot.data.count { return (0, 0, 0) }
            // screenshot-raw rgba returns R,G,B,A.
            return (Int(shot.data[offset]), Int(shot.data[offset + 1]), Int(shot.data[offset + 2]))
        }
        func isContent(_ p: (r: Int, g: Int, b: Int)) -> Bool {
            // Only the four saturated corner patches identify the video rect;
            // white status-bar/player controls and black letterbox bars do not.
            let hi = max(p.r, max(p.g, p.b))
            let lo = min(p.r, min(p.g, p.b))
            return hi - lo > 60
        }
        var minX = w, maxX = 0, minY = h, maxY = 0
        for y in stride(from: 0, to: h, by: 2) {
            for x in stride(from: 0, to: w, by: 2) {
                if isContent(pixel(x, y)) {
                    minX = min(minX, x); maxX = max(maxX, x)
                    minY = min(minY, y); maxY = max(maxY, y)
                }
            }
        }
        guard maxX > minX, maxY > minY else {
            return FrameAnalysis(frame: nil, cornerErrors: [999, 999, 999, 999], contentWidth: 0, contentHeight: 0, hasSideBars: false, sideBarBlack: true)
        }
        let bw = maxX - minX + 1
        let bh = maxY - minY + 1
        let expected: [(Int, Int, Int)] = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)]
        let insetX = max(4, bw / 20)
        let insetY = max(4, bh / 20)
        let points = [
            (minX + insetX, minY + insetY),
            (maxX - insetX, minY + insetY),
            (minX + insetX, maxY - insetY),
            (maxX - insetX, maxY - insetY),
        ]
        var errors: [Int] = []
        for (index, point) in points.enumerated() {
            let p = pixel(point.0, point.1)
            let e = expected[index]
            errors.append(max(abs(p.r - e.0), max(abs(p.g - e.1), abs(p.b - e.2))))
        }
        // Decode 4x3 bit grid centered in the video content. The grid is laid
        // out relative to the short side, matching gen-test-media.swift.
        let shortSide = Double(min(bw, bh))
        let block = shortSide / 18.0
        let gap = block / 8.0
        let centerX = Double(minX) + Double(bw) / 2.0
        let centerY = Double(minY) + Double(bh) / 2.0
        var frame = 0
        for bit in 0..<12 {
            let col = bit % 4
            let row = bit / 4
            let cx = centerX + (Double(col) - 1.5) * (block + gap)
            let cy = centerY + (Double(row) - 1.0) * (block + gap)
            let p = pixel(Int(cx.rounded()), Int(cy.rounded()))
            let luma = (p.r + p.g + p.b) / 3
            if luma > 128 { frame |= (1 << bit) }
        }
        // Compared by width, not aspect ratio: a 4:3 clip leaves only narrow bars
        // in a window that is not much wider than it.
        let sideBars = Double(bw) < Double(w) * 0.95
        let leftPixel = pixel(2, h / 2)
        let sideBarBlack = max(leftPixel.r, max(leftPixel.g, leftPixel.b)) <= 8
        return FrameAnalysis(
            frame: frame,
            cornerErrors: errors,
            contentWidth: bw,
            contentHeight: bh,
            hasSideBars: sideBars,
            sideBarBlack: sideBarBlack
        )
    }

    #if os(macOS)
    static func savePNG(_ shot: MpvSwiftBridge.RawScreenshot, to url: URL) {
        let w = shot.width
        let h = shot.height
        var bytes = [UInt8](repeating: 255, count: w * h * 4)
        for y in 0..<h {
            for x in 0..<w {
                let src = y * shot.stride + x * 4
                let dst = y * w * 4 + x * 4
                if src + 3 < shot.data.count {
                    bytes[dst] = shot.data[src]
                    bytes[dst + 1] = shot.data[src + 1]
                    bytes[dst + 2] = shot.data[src + 2]
                }
            }
        }
        let data = Data(bytes)
        guard let provider = CGDataProvider(data: data as CFData),
              let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
              let image = CGImage(
                width: w,
                height: h,
                bitsPerComponent: 8,
                bitsPerPixel: 32,
                bytesPerRow: w * 4,
                space: colorSpace,
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                provider: provider,
                decode: nil,
                shouldInterpolate: false,
                intent: .defaultIntent
              ) else { return }
        guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else { return }
        CGImageDestinationAddImage(dest, image, nil)
        CGImageDestinationFinalize(dest)
    }
    #endif

    static func assetsDirectory() -> URL {
        if let raw = argument("-veloxTestAssets"), raw.hasPrefix("/") {
            let dir = URL(fileURLWithPath: raw, isDirectory: true)
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            return dir
        }
        let dir = documentsDirectory().appendingPathComponent("velox-selftest-assets", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    static func saveDebugScreenshot(_ shot: MpvSwiftBridge.RawScreenshot?, label: String) {
        #if os(macOS)
        guard let shot else { return }
        savePNG(shot, to: assetsDirectory().appendingPathComponent("\(label).png"))
        #else
        _ = (shot, label)
        #endif
    }

    // MARK: - Scenarios

    static func runBasic() async throws -> [String: Any] {
        let model = PlayerModel.shared
        var details: [String: Any] = [:]
        let clipNames = ["h264_1080p.mov", "hevc10_1080p.mov", "portrait_90.mov", "ratio_4_3.mov"]
        let fps = Double(argument("-veloxFps") ?? "24") ?? 24
        var probeID = 0

        for name in clipNames {
            guard let url = mediaURL(name) else { throw Failure(message: "missing test media \(name)") }
            try await openModel(url, paused: true)
            await disableSubtitles(model)
            _ = await waitUntil(timeout: 4) { model.tracks.filter { $0.type == .audio }.count >= 2 }
            let tracks = model.tracks
            let audioCount = tracks.filter { $0.type == .audio }.count
            if audioCount < 2 { throw Failure(message: "\(name): expected 2 audio tracks, got \(audioCount)") }
            let targetFrame = 12
            let targetMs = UInt64(max(0.0, (Double(targetFrame) - 0.1) / fps * 1000.0))
            await exactSeek(model, to: targetMs)
            var analysis: [String: Any] = [:]
            #if os(macOS)
            let (shot, error) = await model.debugScreenshotRaw()
            if let error { throw Failure(message: "\(name): screenshot-raw failed: \(error)") }
            guard let shot else { throw Failure(message: "\(name): no screenshot") }
            let result = analyze(shot)
            saveDebugScreenshot(shot, label: "basic-\(name)")
            if let frame = result.frame, abs(frame - targetFrame) > 0 {
                throw Failure(message: "\(name): frame mismatch got \(frame) expected \(targetFrame) corners=\(result.cornerErrors)")
            }
            if result.cornerErrors.contains(where: { $0 > 12 }) {
                throw Failure(message: "\(name): corner color error \(result.cornerErrors)")
            }
            if name == "ratio_4_3.mov" || name == "portrait_90.mov" {
                if !result.hasSideBars || !result.sideBarBlack {
                    throw Failure(message: "\(name): expected black side bars, bars=\(result.hasSideBars), black=\(result.sideBarBlack)")
                }
            }
            analysis = [
                "frame": result.frame ?? -1,
                "cornerErrors": result.cornerErrors,
                "contentWidth": result.contentWidth,
                "contentHeight": result.contentHeight,
                "sideBars": result.hasSideBars,
            ]
            #else
            if let actual = try await probe(id: probeID, label: "basic-\(name)-f\(targetFrame)", expectedFrame: targetFrame) {
                if actual != targetFrame {
                    throw Failure(message: "\(name): probe frame mismatch got \(actual) expected \(targetFrame)")
                }
                analysis["probeFrame"] = actual
            }
            probeID += 1
            #endif
            details[name] = analysis

            // Pause stability for 3 seconds.
            model.pause()
            try? await Task.sleep(for: .milliseconds(300))
            let pausedPos = model.position.positionMs
            let pausedStatus = model.status
            try? await Task.sleep(for: .seconds(3))
            if model.position.positionMs != pausedPos || model.status != pausedStatus {
                throw Failure(message: "\(name): pause changed state/pos from \(pausedPos) to \(model.position.positionMs), status \(pausedStatus)->\(model.status)")
            }
            #if os(macOS)
            let (shotAfter, _) = await model.debugScreenshotRaw()
            if let b = shotAfter {
                let a = shot
                // Compare a sample of pixels away from subtitle/OSD areas.
                var diff = 0
                var samples = 0
                let step = max(1, a.data.count / 4096)
                for i in stride(from: 0, to: min(a.data.count, b.data.count), by: step) {
                    samples += 1
                    if abs(Int(a.data[i]) - Int(b.data[i])) > 2 { diff += 1 }
                }
                if samples > 0, diff > samples / 20 {
                    throw Failure(message: "\(name): paused picture changed after 3s (\(diff)/\(samples) samples)")
                }
            }
            #endif
            model.close()
            _ = await waitUntil(timeout: 2) { model.status == .idle }
        }

        // Exact seek 20 random positions and fast keyframe seek.
        guard let h264 = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing h264 clip") }
        try await openModel(h264, paused: true)
        await disableSubtitles(model)
        let durationSec = Double(model.durationMs ?? 0) / 1000.0
        let frameCount = max(10, Int(durationSec * fps))
        var rng = SeededRNG(state: UInt64(argument("-veloxTestSeed") ?? "12345") ?? 12345)
        var exactResults: [[String: Any]] = []
        var maxExactError = 0
        for index in 0..<20 {
            let frame = rng.int(1...(frameCount - 2))
            let targetMs = UInt64(max(0.0, (Double(frame) - 0.1) / fps * 1000.0))
            await exactSeek(model, to: targetMs)
            var frameError = 0
            var actual = frame
            #if os(macOS)
            let (shot, error) = await model.debugScreenshotRaw()
            if let error { throw Failure(message: "exact seek screenshot failed: \(error)") }
            let analysis = analyze(shot!)
            actual = analysis.frame ?? -999
            saveDebugScreenshot(shot, label: "exact-\(index)-f\(frame)-a\(actual)")
            frameError = abs(actual - frame)
            if analysis.cornerErrors.contains(where: { $0 > 12 }) {
                throw Failure(message: "exact seek: corner error \(analysis.cornerErrors) at frame \(frame)")
            }
            #else
            if let probed = try await probe(id: probeID, label: "exact-\(index)-f\(frame)", expectedFrame: frame) {
                actual = probed
                frameError = abs(actual - frame)
            }
            probeID += 1
            #endif
            maxExactError = max(maxExactError, frameError)
            exactResults.append(["index": index, "targetFrame": frame, "error": frameError])
            if frameError != 0 {
                let tp = await model.debugProperty("time-pos") ?? "nil"
                let vfi = await model.debugProperty("video-frame-info") ?? "nil"
                throw Failure(message: "exact seek frame error \(frameError): target \(frame) actual \(actual) pos=\(model.position.positionMs) time-pos=\(tp) vfi=\(vfi) seeking=\(model.seeking)")
            }
        }
        _ = exactResults
        var fastResults: [[String: Any]] = []
        for index in 0..<5 {
            let frame = rng.int(1...(frameCount - 2))
            let targetMs = UInt64(max(0.0, (Double(frame) - 0.1) / fps * 1000.0))
            let targetFrame = frame
            #if DEBUG
            let beforeFast = model.debugSeekCompletions
            model.debugSeekFast(to: targetMs)
            #endif
            _ = await waitUntil(timeout: 5.0) { model.debugSeekCompletions > beforeFast && !model.seeking }
            try? await Task.sleep(for: .milliseconds(250))
            var actual = targetFrame
            #if os(macOS)
            let (shot, _) = await model.debugScreenshotRaw()
            if let shot, let frameNum = analyze(shot).frame { actual = frameNum }
            #else
            if let frameNum = try await probe(id: probeID, label: "fast-\(index)-f\(targetFrame)", expectedFrame: targetFrame) {
                actual = frameNum
            }
            probeID += 1
            #endif
            if actual > targetFrame || targetFrame - actual > Int(fps) + 1 {
                throw Failure(message: "fast seek landed at \(actual), target \(targetFrame) (not on/before keyframe)")
            }
            fastResults.append(["targetFrame": targetFrame, "frame": actual])
        }

        // Audio track switching + current-ao.
        let audioTracks = model.tracks.filter { $0.type == .audio }
        guard audioTracks.count >= 2 else { throw Failure(message: "audio track count \(audioTracks.count)") }
        let firstAudio = audioTracks[0].id
        let secondAudio = audioTracks[1].id
        model.selectAudioTrack(secondAudio)
        var switched = await waitUntil(timeout: 3) { model.activeAudioTrackId == secondAudio }
        if !switched {
            model.selectAudioTrack(firstAudio)
            switched = await waitUntil(timeout: 3) { model.activeAudioTrackId == firstAudio }
        }
        if !switched { throw Failure(message: "audio track switch failed") }
        let currentAO = await model.debugProperty("current-ao") ?? ""
        #if os(iOS)
        if !currentAO.lowercased().contains("audiounit") {
            throw Failure(message: "current-ao unexpected: \(currentAO)")
        }
        #else
        if !currentAO.lowercased().contains("coreaudio") {
            throw Failure(message: "current-ao unexpected: \(currentAO)")
        }
        #endif

        // Subtitles: SRT + ASS Chinese, switch and off.
        try await openModel(h264, paused: true)
        let gotSubtitles = await waitUntil(timeout: 6) {
            model.tracks.filter { $0.type == .subtitle }.count >= 2
        }
        if !gotSubtitles { throw Failure(message: "companion subtitles not found, tracks=\(model.tracks.map { "\($0.type):\($0.title ?? $0.lang ?? "")" })") }
        let subtitleTracks = model.tracks.filter { $0.type == .subtitle }
        var subtitleSeen: [String: Any] = [:]
        for (index, track) in subtitleTracks.enumerated() {
            model.selectSubtitleTrack(track.id)
            _ = await waitUntil(timeout: 2) { model.activeSubtitleTrackId == track.id }
            await exactSeek(model, to: 1200)
            let text = await model.debugProperty("sub-text") ?? ""
            if !text.contains("你好") && !text.contains("世界") && !text.contains("字幕") {
                throw Failure(message: "subtitle track \(index) text missing: '\(text)'")
            }
            #if os(macOS)
            let (shot, _) = await model.debugScreenshotRaw()
            saveDebugScreenshot(shot, label: "subtitle-\(track.id)")
            // Compare subtitle-on against subtitle-off in the lower center.
            model.selectSubtitleTrack(nil)
            try? await Task.sleep(for: .milliseconds(250))
            let (offShot, _) = await model.debugScreenshotRaw()
            if let on = shot, let off = offShot {
                var diffPixels = 0
                let y0 = on.height * 65 / 100
                let y1 = on.height * 95 / 100
                let x0 = on.width / 4
                let x1 = on.width * 3 / 4
                for y in y0..<y1 {
                    for x in x0..<x1 {
                        let offIdx = y * on.stride + x * 4
                        let onIdx = y * off.stride + x * 4
                        if abs(Int(on.data[onIdx]) - Int(off.data[offIdx])) > 20
                            || abs(Int(on.data[onIdx + 1]) - Int(off.data[offIdx + 1])) > 20
                            || abs(Int(on.data[onIdx + 2]) - Int(off.data[offIdx + 2])) > 20 {
                            diffPixels += 1
                        }
                    }
                }
                if diffPixels < 50 {
                    throw Failure(message: "subtitle track \(track.id) not visible on screen (diff=\(diffPixels))")
                }
                subtitleSeen["track-\(track.id)-diff"] = diffPixels
            }
            #endif
            subtitleSeen["track-\(track.id)"] = text
            #if !os(macOS)
            _ = try await probe(id: probeID, label: "subtitle-\(track.id)", expectedFrame: -1)
            probeID += 1
            #endif
        }
        model.selectSubtitleTrack(nil)
        try? await Task.sleep(for: .milliseconds(350))
        let offText = await model.debugProperty("sub-text") ?? ""
        if !offText.isEmpty {
            // mpv may retain the last sub-text until redraw; wait briefly and re-check.
            try? await Task.sleep(for: .milliseconds(250))
            let retry = await model.debugProperty("sub-text") ?? ""
            if !retry.isEmpty { throw Failure(message: "subtitle did not turn off: '\(retry)'") }
        }
        #if !os(macOS)
        _ = try await probe(id: probeID, label: "subtitle-off", expectedFrame: -1)
        probeID += 1
        #endif

        // End of file -> Ended -> play restarts from beginning.
        let duration = model.durationMs ?? 0
        if duration > 600 {
            await exactSeek(model, to: duration - 350)
            model.play()
            let ended = await waitUntil(timeout: 6) { model.status == .ended }
            if !ended { throw Failure(message: "expected ended status, got \(model.status)") }
            model.play()
            let playedAgain = await waitUntil(timeout: 5) {
                model.status == .playing || model.status == .paused
            }
            if !playedAgain { throw Failure(message: "replay after ended failed, status=\(model.status)") }
            try? await Task.sleep(for: .milliseconds(600))
            if model.position.positionMs > 3000 {
                throw Failure(message: "replay did not restart near beginning: \(model.position.positionMs)ms")
            }
        }
        model.close()
        _ = await waitUntil(timeout: 2) { model.status == .idle }

        // Error cases: missing, corrupt, unreadable, then recover with a real file.
        let docs = FileManager.default.temporaryDirectory
        let missing = docs.appendingPathComponent("missing-file.mp4")
        try? FileManager.default.removeItem(at: missing)
        model.open(url: missing)
        _ = await waitUntil(timeout: 10) { model.status == .error }
        if model.status != .error || (model.errorMessage ?? "").isEmpty {
            throw Failure(message: "missing file did not error with text")
        }
        let corrupt = docs.appendingPathComponent("corrupt-file.mp4")
        try Data("not a video file".utf8).write(to: corrupt)
        model.open(url: corrupt)
        _ = await waitUntil(timeout: 12) { model.status == .error }
        if model.status != .error || (model.errorMessage ?? "").isEmpty {
            throw Failure(message: "corrupt file did not error: status=\(model.status) msg=\(model.errorMessage ?? "")")
        }
        let unreadable = docs.appendingPathComponent("unreadable-file.mp4")
        try? FileManager.default.removeItem(at: unreadable)
        try Data("secret".utf8).write(to: unreadable)
        try? FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: unreadable.path)
        model.open(url: unreadable)
        _ = await waitUntil(timeout: 10) { model.status == .error }
        let unreadableOK = model.status == .error && !(model.errorMessage ?? "").isEmpty
        try? FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: unreadable.path)
        if !unreadableOK { throw Failure(message: "unreadable file did not error") }
        try await openModel(h264, paused: false)
        try await waitPlaying(model)
        model.close()

        details["sync"] = ["audioTrackId": firstAudio, "currentAO": currentAO]
        details["exactSeekMaxError"] = maxExactError
        details["fastSeeks"] = fastResults
        details["subtitles"] = subtitleSeen
        details["errorRecovery"] = true
        details["securityScope"] = ["starts": model.securityScopeStarts, "stops": model.securityScopeStops]
        return ["ok": true, "details": details]
    }

    static func threadNames() -> [String] {
        var threadList: thread_act_array_t?
        var threadCount: mach_msg_type_number_t = 0
        guard task_threads(mach_task_self_, &threadList, &threadCount) == KERN_SUCCESS, let threadList else { return [] }
        defer {
            vm_deallocate(mach_task_self_, vm_address_t(bitPattern: threadList), vm_size_t(Int(threadCount) * MemoryLayout<thread_t>.stride))
        }
        var names: [String] = []
        for index in 0..<Int(threadCount) {
            var buffer = [CChar](repeating: 0, count: 64)
            if let pthread = pthread_from_mach_thread_np(threadList[index]),
               pthread_getname_np(pthread, &buffer, buffer.count) == 0 {
                let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
                names.append(String(decoding: bytes, as: UTF8.self))
            }
        }
        return names.sorted()
    }

    static func taskMetrics() -> (rssMB: Double, threads: Int) {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        let footprint = kr == KERN_SUCCESS ? Double(info.phys_footprint) / (1024 * 1024) : 0
        var threadList: thread_act_array_t?
        var threadCount: mach_msg_type_number_t = 0
        let tr = task_threads(mach_task_self_, &threadList, &threadCount)
        if tr == KERN_SUCCESS, let threadList {
            vm_deallocate(mach_task_self_, vm_address_t(bitPattern: threadList), vm_size_t(Int(threadCount) * MemoryLayout<thread_t>.stride))
        }
        return (footprint, Int(threadCount))
    }

    final class MainStallMonitor: @unchecked Sendable {
        private var timer: DispatchSourceTimer?
        private var lastTick = CACurrentMediaTime()
        private(set) var maxGapMs: Double = 0

        func start() {
            lastTick = CACurrentMediaTime()
            let timer = DispatchSource.makeTimerSource(queue: .main)
            timer.schedule(deadline: .now() + .milliseconds(10), repeating: .milliseconds(10), leeway: .milliseconds(2))
            timer.setEventHandler { [weak self] in
                guard let self else { return }
                let now = CACurrentMediaTime()
                let gap = (now - self.lastTick) * 1000
                if gap > self.maxGapMs { self.maxGapMs = gap }
                self.lastTick = now
            }
            timer.resume()
            self.timer = timer
        }

        func stop() {
            timer?.cancel()
            timer = nil
        }
    }

    static func runStress() async throws -> [String: Any] {
        let model = PlayerModel.shared
        let seed = UInt64(argument("-veloxTestSeed") ?? "1234567") ?? 1234567
        var rng = SeededRNG(state: seed)
        let clipFilter = argument("-veloxStressClip")
        let clips = (clipFilter.map { [$0] } ?? ["h264_1080p.mov", "hevc10_1080p.mov", "portrait_90.mov", "ratio_4_3.mov"])
            .compactMap { mediaURL($0) }
        guard !clips.isEmpty else { throw Failure(message: "no test media for stress") }
        let monitor = MainStallMonitor()
        monitor.start()
        var metrics10: (rssMB: Double, threads: Int)?
        var metrics50: (rssMB: Double, threads: Int)?
        var operationLog: [String] = []
        var samples: [String: Double] = [:]
        var detailsThreads: [String: [String]] = [:]
        var namedThreads10: [String] = []
        var namedThreads50: [String] = []
        var resizeCount = 0

        for openIndex in 1...50 {
            let clip = clips[rng.int(0...(clips.count - 1))]
            model.open(url: clip, paused: rng.int(0...1) == 1)
            _ = await waitUntil(timeout: 8) {
                model.status != .loading && model.status != .idle
            }
            // A few random operations per cycle to reach 300 total.
            for _ in 0..<6 {
                switch rng.int(0...8) {
                case 0:
                    model.togglePlayPause()
                    operationLog.append("toggle")
                case 1:
                    let target = UInt64(rng.int(0...3000))
                    model.seek(to: target)
                    operationLog.append("seek:\(target)")
                case 2:
                    let tracks = model.tracks.filter { $0.type == .audio }
                    if let track = tracks.randomElementElement(using: &rng) {
                        model.selectAudioTrack(track.id)
                        operationLog.append("audio:\(track.id)")
                    }
                case 3:
                    let speeds: [Double] = [0.5, 1.0, 1.25, 1.5, 2.0]
                    model.setSpeed(speeds[rng.int(0...(speeds.count - 1))])
                    operationLog.append("speed")
                case 4:
                    let w = [320, 480, 640, 800][rng.int(0...3)]
                    let h = [180, 270, 360, 450][rng.int(0...3)]
                    let scale = rng.int(1...3) == 1 ? 1 : 2
                    if rng.int(0...3) == 0, !flag("-veloxNoResize") {
                        model.debugResizeLayer(width: w, height: h, scale: Double(scale))
                        resizeCount += 1
                    }
                    operationLog.append("resize:\(w)x\(h)")
                case 5:
                    model.togglePlayPause()
                    operationLog.append("pause")
                case 6:
                    model.skip(by: rng.int(0...1) == 1 ? 10_000 : -10_000)
                    operationLog.append("skip")
                case 7:
                    model.selectSubtitleTrack(nil)
                    operationLog.append("subOff")
                default:
                    model.pause()
                    operationLog.append("pause")
                }
                try? await Task.sleep(for: .milliseconds(15))
            }
            model.close()
            _ = await waitUntil(timeout: 2) { model.status == .idle }
            try? await Task.sleep(for: .milliseconds(150))
            if openIndex == 10 || openIndex == 50 {
                // Wait for short-lived session worker threads to exit so the
                // thread count reflects steady state rather than scheduling noise.
                try? await Task.sleep(for: .seconds(1))
                var lastThreads = -1
                var stable = 0
                for _ in 0..<40 {
                    let m = taskMetrics()
                    if m.threads == lastThreads { stable += 1 } else { stable = 0; lastThreads = m.threads }
                    if stable >= 6 { break }
                    try? await Task.sleep(for: .milliseconds(100))
                }
            } else {
                try? await Task.sleep(for: .milliseconds(100))
            }
            var metrics = taskMetrics()
            if openIndex == 10 || openIndex == 50 {
                // Take the minimum of a few readings so transient allocator or
                // system thread-pool spikes do not masquerade as retained growth.
                for _ in 0..<5 {
                    try? await Task.sleep(for: .milliseconds(120))
                    let sample = taskMetrics()
                    if sample.rssMB < metrics.rssMB { metrics.rssMB = sample.rssMB }
                }
            }
            if openIndex % 10 == 0 {
                samples["rss\(openIndex)"] = metrics.rssMB
                samples["threads\(openIndex)"] = Double(metrics.threads)
            }
            if openIndex == 10 {
                metrics10 = metrics
                let names = threadNames()
                namedThreads10 = names.filter { $0.hasPrefix("velox-") || $0 == "vo" || $0 == "core" || $0 == "dnd" }
                detailsThreads["names10"] = names
            }
            if openIndex == 50 {
                metrics50 = metrics
                let names = threadNames()
                namedThreads50 = names.filter { $0.hasPrefix("velox-") || $0 == "vo" || $0 == "core" || $0 == "dnd" }
                detailsThreads["names50"] = names
            }
        }
        monitor.stop()
        guard let m10 = metrics10, let m50 = metrics50 else {
            throw Failure(message: "failed to collect metrics")
        }
        let growth = m50.rssMB - m10.rssMB
        var problems: [String] = []
        if growth > 30 {
            problems.append("memory growth \(growth) MB > 30 MB (10th=\(m10.rssMB), 50th=\(m50.rssMB))")
        }
        if namedThreads50 != namedThreads10 {
            problems.append("app thread set changed \(namedThreads10) -> \(namedThreads50)")
        }
        if m50.threads > m10.threads + 12 {
            problems.append("thread count grew \(m10.threads) -> \(m50.threads)")
        }
        if monitor.maxGapMs > 100 {
            problems.append("main thread stalled \(monitor.maxGapMs) ms > 100 ms")
        }
        return [
            "ok": problems.isEmpty,
            "problems": problems,
            "seed": seed,
            "operations": operationLog.count,
            "rss10MB": m10.rssMB,
            "rss50MB": m50.rssMB,
            "rssGrowthMB": growth,
            "threads10": m10.threads,
            "threads50": m50.threads,
            "maxMainStallMs": monitor.maxGapMs,
            "samples": samples,
            "threadNames": detailsThreads,
            "resizeCount": resizeCount,
        ]
    }

    static func runShutdown() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let clip = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing clip") }
        try await openModel(clip)
        try await waitPlaying(model)
        let callbacksBefore = model.debugCallbackCount
        let start = CACurrentMediaTime()
        model.shutdown()
        let shut = await waitUntil(timeout: 6) { model.isShutDown }
        let elapsed = CACurrentMediaTime() - start
        if !shut { throw Failure(message: "shutdown did not complete") }
        let callbacksAtShutdown = model.debugCallbackCount
        try? await Task.sleep(for: .seconds(1))
        let callbacksAfter = model.debugCallbackCount
        if callbacksAfter != callbacksAtShutdown {
            throw Failure(message: "callbacks continued after shutdown: \(callbacksAtShutdown) -> \(callbacksAfter)")
        }
        #if os(macOS)
        if elapsed > 1.0 { throw Failure(message: "shutdown took \(elapsed)s > 1s") }
        #endif
        return [
            "ok": true,
            "shutdownSeconds": elapsed,
            "callbacksBefore": callbacksBefore,
            "callbacksAfter": callbacksAfter,
            "scopeStarts": model.securityScopeStarts,
            "scopeStops": model.securityScopeStops,
        ]
    }


    static func runBench() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let clip = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing clip") }
        var closeTimes: [Double] = []
        var openTimes: [Double] = []
        for index in 0..<5 {
            let openStart = CACurrentMediaTime()
            try await openModel(clip)
            try await waitPlaying(model)
            let openElapsed = CACurrentMediaTime() - openStart
            openTimes.append(openElapsed)
            let closeElapsed = await model.debugCloseAndWait()
            closeTimes.append(closeElapsed)
            _ = index
        }
        let avgOpen = openTimes.reduce(0, +) / Double(openTimes.count)
        let avgClose = closeTimes.reduce(0, +) / Double(closeTimes.count)
        return [
            "ok": true,
            "openSecondsAvg": avgOpen,
            "openSecondsMax": openTimes.max() ?? 0,
            "closeSecondsAvg": avgClose,
            "closeSecondsMax": closeTimes.max() ?? 0,
            "openSamples": openTimes,
            "closeSamples": closeTimes,
        ]
    }

    static func runIdle() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let clip = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing clip") }
        try await openModel(clip)
        try await waitPlaying(model)
        _ = await model.debugCloseAndWait()
        return ["ok": true, "status": "\(model.status)"]
    }

    static func runPerf() async throws -> [String: Any] {
        if let path = argument("-veloxTestFile") {
            return try await runPerf(url: URL(fileURLWithPath: path))
        }
        guard let clip = mediaURL("perf4k_hevc10_60s.mov") else {
            throw Failure(message: "missing perf4k_hevc10_60s.mov")
        }
        return try await runPerf(url: clip)
    }

    static func runPerf(url: URL) async throws -> [String: Any] {
        let model = PlayerModel.shared
        try await openModel(url)
        try await waitPlaying(model, timeout: 12)
        let started = Date()
        try? await Task.sleep(for: .seconds(2))
        let hwdec = await model.debugProperty("hwdec-current") ?? ""
        try? await Task.sleep(for: .seconds(58))
        let dropped = await model.debugProperty("frame-drop-count") ?? ""
        let hwdec2 = await model.debugProperty("hwdec-current") ?? ""
        let position = model.position.positionMs
        let status = "\(model.status)"
        try? await Task.sleep(for: .milliseconds(100))
        let elapsed = Date().timeIntervalSince(started)
        model.close()
        return [
            "ok": true,
            "hwdec": hwdec2.isEmpty ? hwdec : hwdec2,
            "droppedFrames": dropped,
            "positionMs": position,
            "status": status,
            "elapsedSeconds": elapsed,
        ]
    }

    /// Rapidly alternates two opens (plus a same-file reopen and an error
    /// followed by a good file) and checks that no state, position, duration,
    /// or error from the previous open reaches the final page.
    static func runStale() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let a = mediaURL("h264_1080p.mov"), let b = mediaURL("ratio_4_3.mov") else {
            throw Failure(message: "missing clips for stale test")
        }
        let slowURL = argument("-veloxTestSlowFile").map { URL(fileURLWithPath: $0) }

        // Baseline B duration.
        model.open(url: b, title: "Baseline", startAtMs: 0, paused: true)
        let baselineLoaded = await waitUntil(timeout: 15) {
            model.status == .paused && model.durationMs != nil
        }
        guard baselineLoaded, let expectedBDuration = model.durationMs, expectedBDuration > 0 else {
            throw Failure(message: "baseline B did not load: status=\(model.status) duration=\(String(describing: model.durationMs))")
        }
        model.close()
        _ = await waitUntil(timeout: 2) { model.status == .idle }

        let iterations = 100
        for index in 0..<iterations {
            if index % 2 == 0 {
                let url = (slowURL != nil && index % 20 == 0) ? slowURL! : a
                model.open(url: url, title: "Alpha \(index)", startAtMs: 2500, paused: true)
            } else {
                model.open(url: b, title: "Beta \(index)", startAtMs: 0, paused: true)
            }
            if index % 10 == 9 {
                _ = await waitUntil(timeout: 8) {
                    model.status == .paused || model.status == .playing || model.status == .error
                }
            } else {
                try? await Task.sleep(for: .milliseconds(index % 3 == 0 ? 2 : 8))
            }
        }

        model.open(url: b, title: "Beta Final", startAtMs: 0, paused: true)
        let finalLoaded = await waitUntil(timeout: 20) {
            model.status == .paused && model.durationMs != nil
        }
        guard finalLoaded else {
            throw Failure(message: "final B did not load: status=\(model.status) error=\(model.errorMessage ?? "")")
        }
        // Give late callbacks from earlier opens time to arrive.
        try? await Task.sleep(for: .milliseconds(1200))
        var problems: [String] = []
        if model.title != "Beta Final" { problems.append("title=\(model.title ?? "nil")") }
        if model.status == .error { problems.append("status=error") }
        if let error = model.errorInfo { problems.append("error=\(error.detail)") }
        if model.durationMs != expectedBDuration {
            problems.append("duration=\(String(describing: model.durationMs)) expected=\(expectedBDuration)")
        }
        if model.position.positionMs > 500 {
            problems.append("position=\(model.position.positionMs)ms")
        }
        if let slowURL, model.durationMs == expectedBDuration {
            // The slow file is longer; stale state from it must not survive.
            let probe = model.durationMs ?? 0
            if probe == expectedBDuration, slowURL.lastPathComponent.contains("perf") {
                // Nothing to assert beyond the generation gate; keep the file exercised.
            }
        }

        // Same file opened twice in a row: the second title and position win.
        model.open(url: a, title: "Same First", startAtMs: 2500, paused: true)
        _ = await waitUntil(timeout: 12) { model.status == .paused || model.status == .playing }
        model.open(url: a, title: "Same Second", startAtMs: 0, paused: true)
        let sameLoaded = await waitUntil(timeout: 12) { model.status == .paused && model.durationMs != nil }
        guard sameLoaded else { throw Failure(message: "same-file reopen did not load") }
        try? await Task.sleep(for: .milliseconds(700))
        if model.title != "Same Second" { problems.append("same title=\(model.title ?? "nil")") }
        if model.errorInfo != nil { problems.append("same error=\(model.errorInfo?.detail ?? "")") }
        if model.position.positionMs > 500 { problems.append("same position=\(model.position.positionMs)ms") }

        // Error followed immediately by a good file.
        let missing = FileManager.default.temporaryDirectory.appendingPathComponent("velox-stale-missing.mp4")
        try? FileManager.default.removeItem(at: missing)
        model.open(url: missing, title: "Missing")
        model.open(url: b, title: "After Error", startAtMs: 0, paused: true)
        let recovered = await waitUntil(timeout: 15) { model.status == .paused && model.durationMs != nil }
        guard recovered else {
            throw Failure(message: "recovery after missing did not load: status=\(model.status) error=\(model.errorMessage ?? "")")
        }
        try? await Task.sleep(for: .milliseconds(700))
        if model.title != "After Error" { problems.append("recovery title=\(model.title ?? "nil")") }
        if model.errorInfo != nil { problems.append("recovery error=\(model.errorInfo?.detail ?? "")") }
        if model.position.positionMs > 500 { problems.append("recovery position=\(model.position.positionMs)ms") }
        model.close()

        return [
            "ok": problems.isEmpty,
            "problems": problems,
            "iterations": iterations,
            "expectedBDurationMs": expectedBDuration,
            "usedSlowFile": slowURL != nil,
        ]
    }

    /// Opens and closes the same file 200 times; reports the slowest cycle so a
    /// stuck event-loop teardown shows up as a timing regression.
    static func runCycle() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let clip = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing clip") }
        var cycleTimes: [Double] = []
        var openTimes: [Double] = []
        let cycles = 200
        for _ in 0..<cycles {
            let cycleStart = CACurrentMediaTime()
            let openStart = CACurrentMediaTime()
            model.open(url: clip, paused: true)
            let opened = await waitUntil(timeout: 10) {
                model.status == .paused || model.status == .playing || model.status == .ended
            }
            let openElapsed = CACurrentMediaTime() - openStart
            if !opened {
                throw Failure(message: "cycle open timed out: status=\(model.status) error=\(model.errorMessage ?? "")")
            }
            openTimes.append(openElapsed)
            model.close()
            let closed = await waitUntil(timeout: 5) { model.status == .idle }
            if !closed { throw Failure(message: "cycle close timed out") }
            cycleTimes.append(CACurrentMediaTime() - cycleStart)
        }
        let maxCycle = cycleTimes.max() ?? 0
        let maxOpen = openTimes.max() ?? 0
        let avgOpen = openTimes.reduce(0, +) / Double(openTimes.count)
        return [
            "ok": true,
            "cycles": cycles,
            "maxCycleSeconds": maxCycle,
            "maxOpenSeconds": maxOpen,
            "avgOpenSeconds": avgOpen,
        ]
    }

    static func wakeupCounters() -> (interrupt: UInt64, idle: UInt64) {
        var info = task_power_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_power_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_POWER_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return (0, 0) }
        return (info.task_interrupt_wakeups, info.task_platform_idle_wakeups)
    }

    /// Measures process wakeups while paused for 10 seconds.
    static func runWakeups() async throws -> [String: Any] {
        let model = PlayerModel.shared
        guard let clip = mediaURL("h264_1080p.mov") else { throw Failure(message: "missing clip") }
        try await openModel(clip)
        try await waitPlaying(model)
        model.pause()
        let paused = await waitUntil(timeout: 4) { model.status == .paused }
        if !paused { throw Failure(message: "did not pause, status=\(model.status)") }
        try? await Task.sleep(for: .seconds(1))
        let before = wakeupCounters()
        let start = Date()
        try? await Task.sleep(for: .seconds(10))
        let elapsed = Date().timeIntervalSince(start)
        let after = wakeupCounters()
        let interruptDelta = after.interrupt >= before.interrupt ? after.interrupt - before.interrupt : 0
        let idleDelta = after.idle >= before.idle ? after.idle - before.idle : 0
        model.close()
        return [
            "ok": true,
            "seconds": elapsed,
            "interruptWakeups": interruptDelta,
            "idleWakeups": idleDelta,
            "interruptPerSecond": Double(interruptDelta) / elapsed,
            "idlePerSecond": Double(idleDelta) / elapsed,
        ]
    }

    static func applyShotOrientation() async {
        #if os(iOS)
        if let orientation = argument("-veloxOrientation"), orientation == "landscape" {
            if let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first {
                scene.requestGeometryUpdate(.iOS(interfaceOrientations: .landscapeRight))
                try? await Task.sleep(for: .milliseconds(1400))
            }
        }
        #endif
    }

    static func runShotError() async throws -> [String: Any] {
        let model = PlayerModel.shared
        let missing = FileManager.default.temporaryDirectory.appendingPathComponent("velox-error-shot-missing.mp4")
        try? FileManager.default.removeItem(at: missing)
        model.open(url: missing)
        _ = await waitUntil(timeout: 10) { model.status == .error }
        await applyShotOrientation()
        let docs = documentsDirectory()
        let ready: [String: Any] = [
            "file": missing.lastPathComponent,
            "status": "\(model.status)",
            "error": model.errorMessage ?? "",
        ]
        writeJSON(ready, to: docs.appendingPathComponent("shot-ready.json"))
        if flag("-veloxWaitForHost") {
            _ = await waitUntil(timeout: 30) {
                FileManager.default.fileExists(atPath: docs.appendingPathComponent("shot-quit").path)
            }
        } else {
            try? await Task.sleep(for: .milliseconds(800))
        }
        return ["ok": true, "status": "\(model.status)", "error": model.errorMessage ?? ""]
    }

    static func runShot() async throws -> [String: Any] {
        if flag("-veloxTestError") {
            return try await runShotError()
        }
        let model = PlayerModel.shared
        let file = argument("-veloxTestFile") ?? "h264_1080p.mov"
        guard let url = mediaURL(file) else { throw Failure(message: "missing shot file \(file)") }
        let atMs = UInt64(argument("-veloxTestAtMs") ?? "1500") ?? 1500
        let subtitle = flag("-veloxTestSubtitle") || argument("-veloxTestSubtitle") == "1"
        try await openModel(url, paused: true)
        await disableSubtitles(model)
        if subtitle {
            _ = await waitUntil(timeout: 6) { model.tracks.filter { $0.type == .subtitle }.count >= 1 }
            let subtitles = model.tracks.filter { $0.type == .subtitle }
            let subtitleIndex = Int(argument("-veloxTestSubtitleIndex") ?? "0") ?? 0
            if subtitleIndex < subtitles.count {
                let track = subtitles[subtitleIndex]
                model.selectSubtitleTrack(track.id)
                _ = await waitUntil(timeout: 2) { model.activeSubtitleTrackId == track.id }
            }
        }
        await exactSeek(model, to: atMs)
        let text = await model.debugProperty("sub-text") ?? ""
        await applyShotOrientation()
        #if os(macOS)
        let (shot, error) = await model.debugScreenshotRaw()
        if let error { throw Failure(message: "shot failed: \(error)") }
        saveDebugScreenshot(shot, label: argument("-veloxTestLabel") ?? "mac-player")
        #endif
        let docs = documentsDirectory()
        let ready: [String: Any] = [
            "file": file,
            "atMs": atMs,
            "subtitle": subtitle,
            "subText": text,
            "tracks": model.tracks.count,
            "status": "\(model.status)",
        ]
        writeJSON(ready, to: docs.appendingPathComponent("shot-ready.json"))
        if flag("-veloxWaitForHost") {
            _ = await waitUntil(timeout: 30) {
                FileManager.default.fileExists(atPath: docs.appendingPathComponent("shot-quit").path)
            }
        } else {
            try? await Task.sleep(for: .milliseconds(800))
        }
        return ["ok": true, "subText": text, "atMs": atMs]
    }
}

private extension Array where Element == PlayerTrackInfo {
    func randomElementElement(using rng: inout PlayerSelfTest.SeededRNG) -> PlayerTrackInfo? {
        guard !isEmpty else { return nil }
        return self[rng.int(0...(count - 1))]
    }
}
#endif
