// The sound and subtitle settings with the real core and player, and where the
// subtitles end up over the controls. macOS only, like the other list tests.
#if os(macOS)
import AVFoundation
import AppKit
import Foundation
import ImageIO
import SwiftUI
import Testing
import UniformTypeIdentifiers
@testable import Velox
@testable import VeloxPlayer

extension SharedPlayerTests.SourcePlayAppleTests {
    @MainActor
    @Suite("The sound and subtitles of what plays")
    struct PlayerSoundSubtitleAppleTests {
        private var player: PlayerModel { .shared }

        private func until(_ what: String, seconds: Double = 20, _ condition: () async -> Bool) async throws {
            let deadline = Date().addingTimeInterval(seconds)
            while !(await condition()) {
                guard Date() < deadline else {
                    Issue.record("timed out: \(what), status \(player.status), error \(String(describing: player.errorInfo))")
                    throw CancellationError()
                }
                try await Task.sleep(for: .milliseconds(30))
            }
        }

        private func property(_ name: String, is wanted: String) async throws {
            try await until("\(name) is \(wanted)") { await player.debugProperty(name) == wanted }
        }

        /// A window of a layout's size showing a dark clip with one line of
        /// subtitles, paused.
        private func staged(
            window size: CGSize, clip: (Int, Int), line: String, _ body: (URL) async throws -> Void
        ) async throws {
            let folder = FileManager.default.temporaryDirectory
                .appendingPathComponent("velox-subtitles-" + UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let video = folder.appendingPathComponent("clip.mov")
            // Not named after the video, so that only the call below loads it.
            let subtitles = folder.appendingPathComponent("lines.srt")
            try await writeDarkClip(to: video, width: clip.0, height: clip.1)
            try "1\n00:00:00,000 --> 00:00:19,000\n\(line)\n".write(to: subtitles, atomically: true, encoding: .utf8)

            let name = "sound-subtitle-tests-\(UUID().uuidString)"
            let defaults = try #require(UserDefaults(suiteName: name))
            let kept = (player.soundStore, player.subtitleStore, player.pictureStore)
            player.soundStore = SoundStore(defaults: defaults)
            player.subtitleStore = SubtitleStore(defaults: defaults)
            player.pictureStore = PictureStore(defaults: defaults)
            let window = NSWindow(
                contentRect: NSRect(origin: NSPoint(x: -20000, y: -20000), size: size),
                styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = NSHostingView(rootView: PlayerSurface(host: player.layerHost))
            window.orderFrontRegardless()
            defer {
                window.close()
                (player.soundStore, player.subtitleStore, player.pictureStore) = kept
                defaults.removePersistentDomain(forName: name)
                try? FileManager.default.removeItem(at: folder)
            }
            player.open(url: video, paused: true)
            try await until("opens") { player.status == .paused && player.video.width > 0 }
            player.addSubtitleFile(subtitles) { added in #expect(added) }
            try await until("has subtitles") { player.activeSubtitleTrackId != nil }
            try await body(folder)
            await withCheckedContinuation { continuation in player.close { continuation.resume() } }
        }

        /// The last frame on the window, saved for a look when asked for.
        private func shot(_ name: String) async throws -> (rows: [Bool], height: Int) {
            try await Task.sleep(for: .milliseconds(500))
            let (frame, problem) = await player.debugScreenshotRaw()
            let shot = try #require(frame, "no screenshot: \(problem ?? "")")
            save(shot, name)
            let rows = (0..<shot.height).map { y in
                (0..<shot.width).contains { x in
                    let at = y * shot.stride + x * 4
                    return shot.data[at] > 170 && shot.data[at + 1] > 170
                }
            }
            return (rows, shot.height)
        }

        private func save(_ shot: MpvSwiftBridge.RawScreenshot, _ name: String) {
            guard let folder = ProcessInfo.processInfo.environment["VELOX_SHOTS"],
                  let provider = CGDataProvider(data: Data(shot.data) as CFData),
                  let image = CGImage(
                      width: shot.width, height: shot.height, bitsPerComponent: 8, bitsPerPixel: 32,
                      bytesPerRow: shot.stride, space: CGColorSpaceCreateDeviceRGB(),
                      bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                      provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
                  let out = CGImageDestinationCreateWithURL(
                      URL(fileURLWithPath: folder).appendingPathComponent("mac-\(name).png") as CFURL,
                      UTType.png.identifier as CFString, 1, nil)
            else { return }
            CGImageDestinationAddImage(out, image, nil)
            CGImageDestinationFinalize(out)
        }

        /// Points from the window's bottom edge to the lowest of the text.
        private func clearance(_ name: String, window: CGSize) async throws -> Double {
            let frame = try await shot(name)
            let lowest = try #require(frame.rows.lastIndex(of: true), "no subtitle on screen")
            return Double(frame.height - 1 - lowest) * window.height / Double(frame.height)
        }

        @Test func theWantedLanguagesPickTheFileBesideTheVideo() async throws {
            let folder = FileManager.default.temporaryDirectory
                .appendingPathComponent("velox-languages-" + UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let video = folder.appendingPathComponent("clip.mov")
            try await writeDarkClip(to: video, width: 320, height: 180)
            try "1\n00:00:00,000 --> 00:00:19,000\nA line\n".write(
                to: folder.appendingPathComponent("clip.chs.srt"), atomically: true, encoding: .utf8)
            let kept = player.trackLanguages
            defer {
                player.trackLanguages = kept
                try? FileManager.default.removeItem(at: folder)
            }

            // The second and third open change the languages of a session that
            // already exists.
            for (wanted, picked) in [([], false), (["zh-Hans-SG"], true), ([], false)] {
                player.trackLanguages = TrackLanguages(subtitle: wanted)
                player.open(url: video, paused: true)
                try await until("opens") { player.status == .paused && player.video.width > 0 }
                try await until("sees the file") { player.tracks.count > 1 }
                try await Task.sleep(for: .milliseconds(500))
                #expect((player.activeSubtitleTrackId != nil) == picked, "\(wanted)")
                await withCheckedContinuation { continuation in player.close { continuation.resume() } }
            }
        }

        @Test func settingsReachThePlayerAndDefaultsChangeNothing() async throws {
            try await staged(window: CGSize(width: 640, height: 360), clip: (320, 180), line: "A line") { _ in
                try await property("af", is: "")
                try await property("sub-pos", is: "100.000000")
                let color = await player.debugProperty("sub-color")
                let outline = await player.debugProperty("sub-outline-size")
                #expect(color == "#FFFFFFFF")
                #expect(Double(outline ?? "") == 1.65)

                player.setSound {
                    $0.night = true
                    $0.boost = 150
                    $0.equalizer = EqualizerPreset.voice.gains
                }
                try await until("filters") {
                    let chain = await player.debugProperty("af") ?? ""
                    return chain.contains("vnight") && chain.contains("veq5") && chain.contains("volume=1.50")
                }
                player.setSubtitleStyle {
                    $0.color = 0xFFE14D
                    $0.outline = 6
                    $0.size = 180
                    $0.position = 40
                }
                try await property("sub-color", is: "#FFFFE14D")
                try await property("sub-pos", is: "60.000000")
                // The larger of the user's place and the lift wins.
                player.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100, minLift: 30)
                try await property("sub-pos", is: "60.000000")
                player.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100, minLift: 55)
                try await property("sub-pos", is: "45.000000")
                player.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100)

                player.setSound { $0 = SoundChoice() }
                try await property("af", is: "")
            }
        }

        nonisolated struct Stage: Sendable, CustomTestStringConvertible {
            let name: String
            let window: CGSize
            let clip: (width: Int, height: Int)
            let controls: Double
            var fit = PictureFit.fit
            var size = 100
            var testDescription: String { name }
        }

        nonisolated static let stages: [Stage] = [
            Stage(name: "mac-16x9", window: CGSize(width: 1180, height: 760), clip: (320, 180), controls: SubtitleLift.mac),
            Stage(name: "mac-239", window: CGSize(width: 1180, height: 760), clip: (430, 180), controls: SubtitleLift.mac),
            Stage(name: "mac-239-stretch", window: CGSize(width: 1180, height: 760), clip: (430, 180), controls: SubtitleLift.mac, fit: .stretch),
            Stage(name: "mac-fill", window: CGSize(width: 1180, height: 760), clip: (430, 180), controls: SubtitleLift.mac, fit: .fill),
            Stage(name: "mac-180", window: CGSize(width: 1180, height: 760), clip: (320, 180), controls: SubtitleLift.mac, size: 180),
            Stage(name: "phone-16x9", window: CGSize(width: 874, height: 402), clip: (320, 180), controls: SubtitleLift.phoneSideways),
            Stage(name: "phone-239", window: CGSize(width: 874, height: 402), clip: (430, 180), controls: SubtitleLift.phoneSideways),
            Stage(name: "phone-239-stretch", window: CGSize(width: 874, height: 402), clip: (430, 180), controls: SubtitleLift.phoneSideways, fit: .stretch),
            Stage(name: "phone-fill", window: CGSize(width: 874, height: 402), clip: (320, 180), controls: SubtitleLift.phoneSideways, fit: .fill),
            Stage(name: "phone-180", window: CGSize(width: 874, height: 402), clip: (430, 180), controls: SubtitleLift.phoneSideways, size: 180),
        ]

        @Test(arguments: stages) func subtitlesClearTheControlsWhilePaused(stage: Stage) async throws {
            // The margin is that of the font, which the language chooses.
            let kept = player.trackLanguages
            player.trackLanguages = TrackLanguages(subtitle: ["en"])
            defer { player.trackLanguages = kept }
            // With a tail below the line, which is the lowest the text reaches.
            try await staged(window: stage.window, clip: stage.clip, line: "Happy ganging joy") { _ in
                player.setPicture { $0.general.fit = stage.fit }
                player.setSubtitleStyle { $0.size = stage.size }
                let before = try await clearance("\(stage.name)-down", window: stage.window)
                let fitted = PlayerStage.fitted(
                    width: stage.window.width, height: stage.window.height,
                    aspect: Double(stage.clip.width) / Double(stage.clip.height))
                let picture = SubtitleLift.seen(
                    window: stage.window, fitted: CGSize(width: fitted.width, height: fitted.height),
                    fit: stage.fit, stage: .full)
                let lift = SubtitleLift.percent(
                    window: stage.window, picture: picture, controls: stage.controls,
                    scale: Double(stage.size) / 100)
                player.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100, minLift: lift)
                let after = try await clearance("\(stage.name)-up", window: stage.window)
                print("LIFT \(stage.name): wanted \(stage.controls), before \(before), after \(after), min lift \(lift)")
                // Text that is high enough already stays where it is.
                #expect(after >= stage.controls && (lift == 0 ? after == before : after <= stage.controls + 6))
                player.placeSubtitles(belowPicture: false, pictureOnTop: false, scalePercent: 100)
            }
        }

        @Test func theOtherFontsOfAMacChangeTheText() async throws {
            try await staged(window: CGSize(width: 874, height: 402), clip: (320, 180), line: "永和九年 字幕样式") { _ in
                var seen: [[Bool]] = []
                for face in SubtitleFace.allCases {
                    player.setSubtitleStyle { $0.face = face; $0.size = 180 }
                    let frame = try await shot("font-\(face.rawValue)")
                    seen.append(frame.rows)
                    print("FONT \(face.rawValue): \(frame.rows.filter { $0 }.count) rows of text")
                }
                #expect(seen.count == 3)
                player.setSubtitleStyle { $0.face = .sans }
            }
        }
    }
}

/// An even, nearly black clip, so that only the subtitles are bright.
private nonisolated func writeDarkClip(to url: URL, width: Int, height: Int) async throws {
    let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: width, AVVideoHeightKey: height,
    ])
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferWidthKey as String: width, kCVPixelBufferHeightKey as String: height,
    ])
    writer.add(input)
    guard writer.startWriting() else { throw writer.error ?? CancellationError() }
    writer.startSession(atSourceTime: .zero)
    for frame in 0..<100 {
        while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(5)) }
        var buffer: CVPixelBuffer?
        CVPixelBufferCreate(nil, width, height, kCVPixelFormatType_32BGRA, nil, &buffer)
        guard let buffer else { throw CancellationError() }
        CVPixelBufferLockBaseAddress(buffer, [])
        memset(CVPixelBufferGetBaseAddress(buffer), 0x30, CVPixelBufferGetDataSize(buffer))
        CVPixelBufferUnlockBaseAddress(buffer, [])
        adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: 5))
    }
    input.markAsFinished()
    await writer.finishWriting()
    if writer.status != .completed { throw writer.error ?? CancellationError() }
}
#endif
