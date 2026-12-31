import Foundation
#if os(iOS)
import AVFAudio
import UIKit
#endif

/// Calls, unplugged headphones and leaving the screen. `SystemPauseRules`
/// decides; this feeds it and does what it says.
extension PlayerModel {
    /// The film is running, or about to.
    private var isRunning: Bool {
        !paused && (status == .playing || status == .buffering || status == .loading)
    }

    /// A film with a picture is running, so the screen must stay on.
    public var keepsDisplayAwake: Bool {
        SystemPauseRules.keepsDisplayAwake(
            running: isRunning && status != .loading,
            hasPicture: tracks.contains { $0.type == .video && !$0.isAlbumArt })
    }

    @discardableResult
    func systemEvent(_ event: SystemPauseRules.Event) -> SystemPauseRules.Action? {
        let action = system.handle(event)
        switch action {
        case .play: engine?.play()
        case .pause: engine?.pause()
        case .activate(let ticket): activateAudio(ticket: ticket)
        case .sayCannotPlay:
            // A film just opened may be running without sound.
            engine?.pause()
            cannotPlayCount += 1
        case nil: break
        }
        return action
    }

    /// Called with each state from the player.
    func holdIfStoppedBySystem() {
        if isRunning { systemEvent(.playerRunning) }
    }

    /// Activating can take long, so never on the main thread.
    private func activateAudio(ticket: Int) {
        #if os(iOS)
        Self.audioQueue.async { [weak self] in
            let succeeded = (try? AVAudioSession.sharedInstance().setActive(true)) != nil
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    _ = self?.systemEvent(.activated(ticket: ticket, succeeded: succeeded))
                }
            }
        }
        #else
        systemEvent(.activated(ticket: ticket, succeeded: true))
        #endif
    }

    #if os(iOS)
    private static let audioQueue = DispatchQueue(label: "velox-audio-session", qos: .userInitiated)

    /// Kept for the life of the app, like this model.
    func observeSystem() {
        observe(AVAudioSession.interruptionNotification) { model, info in
            guard let raw = info[AVAudioSessionInterruptionTypeKey] as? UInt,
                  let type = AVAudioSession.InterruptionType(rawValue: raw) else { return }
            switch type {
            case .began:
                let reason = SystemPauseRules.Interruption(
                    reason: info[AVAudioSessionInterruptionReasonKey] as? UInt)
                model.systemEvent(.interruptionBegan(reason, playing: model.isRunning, at: Self.now))
            case .ended:
                let options = AVAudioSession.InterruptionOptions(
                    rawValue: info[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0)
                model.systemEvent(.interruptionEnded(shouldResume: options.contains(.shouldResume)))
            @unknown default:
                break
            }
        }
        observe(AVAudioSession.routeChangeNotification) { model, info in
            guard info[AVAudioSessionRouteChangeReasonKey] as? UInt
                    == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue else { return }
            model.systemEvent(.outputLost(playing: model.isRunning))
        }
        observe(UIApplication.didEnterBackgroundNotification) { model, _ in
            // The system pictures the app both ways up while it is away. A new
            // layer size would make the player draw, which needs the GPU.
            model.layerHost.isHeld = true
            if model.system.handle(.enteredBackground(playing: model.isRunning, at: Self.now)) == .pause {
                // Stopped before this returns, unless the player is stuck.
                model.engine?.pauseAndWait(seconds: 0.3)
            }
        }
        observe(UIApplication.willEnterForegroundNotification) { model, _ in
            model.layerHost.isHeld = false
            model.systemEvent(.enteredForeground)
            model.returnCount += 1
        }
    }

    private static var now: Double { ProcessInfo.processInfo.systemUptime }

    private func observe(
        _ name: Notification.Name,
        _ handle: @escaping @MainActor (PlayerModel, [AnyHashable: Any]) -> Void
    ) {
        _ = NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
            nonisolated(unsafe) let info = note.userInfo ?? [:]
            MainActor.assumeIsolated {
                guard let self else { return }
                handle(self, info)
            }
        }
    }
    #endif
}
