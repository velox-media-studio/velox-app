import AVFoundation
import Foundation
import Testing
@testable import Velox
@testable import VeloxPlayer
#if os(iOS)
import UIKit
#else
import AppKit
#endif

extension SharedPlayerTests {
/// The system's own notifications, against the shared model and the real player.
@MainActor
@Suite("The system stops playback", .serialized)
struct SystemPlaybackTests {
    private let model = PlayerModel.shared

    private func wait(_ timeout: Double = 15, _ condition: @MainActor () -> Bool) async -> Bool {
        await PlayerSelfTest.waitUntil(timeout: timeout, condition: condition)
    }

    private var state: String {
        "status=\(model.status) paused=\(model.paused) at=\(model.position.positionMs) "
            + "interrupted=\(model.system.interrupted) away=\(model.system.inBackground) "
            + "refused=\(model.cannotPlayCount) error=\(model.errorMessage ?? "-")"
    }

    /// Opens 40 seconds of silence and waits until it is running.
    private func playSilence() async throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("velox-\(UUID()).caf")
        let format = try #require(AVAudioFormat(standardFormatWithSampleRate: 8_000, channels: 1))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 320_000))
        buffer.frameLength = buffer.frameCapacity
        try AVAudioFile(forWriting: url, settings: format.settings).write(from: buffer)
        model.open(url: url, title: "Silence")
        #expect(await wait { model.status == .playing && model.position.positionMs > 500 }, "\(state)")
        return url
    }

    private func close(_ url: URL) async {
        model.close()
        _ = await wait(3) { model.status == .idle }
        try? FileManager.default.removeItem(at: url)
    }

    private func stays() async throws -> Bool {
        try await Task.sleep(for: .milliseconds(500))
        let position = model.position.positionMs
        try await Task.sleep(for: .seconds(1))
        return model.paused && model.position.positionMs == position
    }

    private func moves() async -> Bool {
        let position = model.position.positionMs
        return await wait(8) { !model.paused && model.position.positionMs > position + 700 }
    }

    #if os(iOS)
    private func interrupt(_ type: AVAudioSession.InterruptionType, resume: Bool = false) {
        var info: [AnyHashable: Any] = [AVAudioSessionInterruptionTypeKey: type.rawValue]
        if resume {
            info[AVAudioSessionInterruptionOptionKey] = AVAudioSession.InterruptionOptions.shouldResume.rawValue
        }
        NotificationCenter.default.post(
            name: AVAudioSession.interruptionNotification, object: AVAudioSession.sharedInstance(), userInfo: info)
    }

    @Test func anInterruptionPausesAndItsEndResumes() async throws {
        let url = try await playSilence()
        interrupt(.began)
        #expect(await wait(5) { model.paused })
        #expect(try await stays())
        interrupt(.ended, resume: true)
        #expect(await moves(), "\(state)")
        interrupt(.began)
        #expect(await wait(5) { model.paused })
        interrupt(.ended)
        #expect(try await stays())
        await close(url)
    }

    @Test func aLostOutputPauses() async throws {
        let url = try await playSilence()
        NotificationCenter.default.post(
            name: AVAudioSession.routeChangeNotification, object: AVAudioSession.sharedInstance(),
            userInfo: [AVAudioSessionRouteChangeReasonKey:
                AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue])
        #expect(await wait(5) { model.paused })
        #expect(try await stays())
        await close(url)
    }

    @Test func leavingTheScreenStopsThePlayerAtOnce() async throws {
        let url = try await playSilence()
        NotificationCenter.default.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        // Asked in turn after the pause, which must be done already.
        #expect(await model.debugProperty("pause") == "yes")
        #expect(model.layerHost.isHeld)
        let size = model.layerHost.layer.bounds.size
        model.layerHost.update(bounds: CGRect(x: 0, y: 0, width: 111, height: 222), scale: 2)
        #expect(model.layerHost.layer.bounds.size == size)
        NotificationCenter.default.post(name: UIApplication.willEnterForegroundNotification, object: nil)
        #expect(!model.layerHost.isHeld)
        #expect(await wait(5) { model.paused })
        #expect(try await stays())
        model.togglePlayPause()
        #expect(await moves(), "\(state)")
        await close(url)
    }
    #else
    @Test func hidingTheAppDoesNotPause() async throws {
        let url = try await playSilence()
        NotificationCenter.default.post(name: NSApplication.didHideNotification, object: NSApp)
        defer { NotificationCenter.default.post(name: NSApplication.didUnhideNotification, object: NSApp) }
        try await Task.sleep(for: .seconds(1))
        #expect(await moves(), "\(state)")
        await close(url)
    }
    #endif

    /// Ten seconds of grey.
    private func writeFilm(to url: URL) async throws {
        let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 320, AVVideoHeightKey: 180,
        ])
        let frames = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: 320, kCVPixelBufferHeightKey as String: 180,
        ])
        writer.add(input)
        #expect(writer.startWriting())
        writer.startSession(atSourceTime: .zero)
        for frame in 0..<50 {
            while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(2)) }
            var buffer: CVPixelBuffer?
            CVPixelBufferCreate(nil, 320, 180, kCVPixelFormatType_32BGRA, nil, &buffer)
            let pixels = try #require(buffer)
            CVPixelBufferLockBaseAddress(pixels, [])
            memset(CVPixelBufferGetBaseAddress(pixels), 128, CVPixelBufferGetDataSize(pixels))
            CVPixelBufferUnlockBaseAddress(pixels, [])
            frames.append(pixels, withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: 5))
        }
        input.markAsFinished()
        await writer.finishWriting()
    }

    @Test func onlyAFilmInMotionAsksForTheScreen() async throws {
        let sound = try await playSilence()
        #expect(!model.keepsDisplayAwake)
        await close(sound)

        let film = FileManager.default.temporaryDirectory.appendingPathComponent("velox-\(UUID()).mov")
        try await writeFilm(to: film)
        model.open(url: film, title: "Grey")
        #expect(await wait { model.keepsDisplayAwake })
        model.pause()
        #expect(await wait(5) { !model.keepsDisplayAwake })
        await close(film)
    }

    @Test func theScreenStaysOnWhileAnyPageWishesIt() {
        let old = DisplayAwake()
        let new = DisplayAwake()
        #if os(iOS)
        var held: Bool { UIApplication.shared.isIdleTimerDisabled }
        #else
        var held: Bool { DisplayAwake.isHeld }
        #endif
        old.set(true)
        new.set(true)
        old.set(false)
        #expect(held)
        new.set(false)
        new.set(false)
        #expect(!held)
    }
}
}
