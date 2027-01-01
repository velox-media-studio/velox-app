// Calls that adjust what is playing: the picture, the A-B loop and single frames. Each one
// goes to the player's queue, so nothing is waited for on the main thread.
import Foundation
@preconcurrency import VeloxCoreBindings

extension FfiPictureSettings {
    init(_ choice: PictureChoice) {
        let general = choice.general
        let fit: FfiVideoFit = switch general.fit {
        case .fit: .fit
        case .fill: .fill
        case .stretch: .stretch
        }
        let deinterlace: FfiDeinterlace = switch general.deinterlace {
        case .auto: .auto
        case .on: .on
        case .off: .off
        }
        self.init(
            fit: fit, aspect: choice.shape.aspect.ratio, rotation: UInt32(choice.shape.rotation),
            brightness: Int32(general.brightness), contrast: Int32(general.contrast),
            saturation: Int32(general.saturation), gamma: Int32(general.gamma), hue: Int32(general.hue),
            hdrPassthrough: general.hdrPassthrough, deinterlace: deinterlace,
            hardwareDecoding: general.hardwareDecoding, cropBars: general.cropBars)
    }
}

extension FfiSoundSettings {
    init(_ choice: SoundChoice) {
        self.init(boostPercent: UInt32(choice.boost), nightMode: choice.night, equalizer: choice.equalizer)
    }
}

extension FfiSubtitleStyle {
    init(_ choice: SubtitleChoice) {
        let background: FfiSubtitleBackground = switch choice.backing {
        case .none: .none
        case .translucent: .translucent
        case .black: .black
        }
        self.init(
            font: choice.face.family, sizePercent: UInt32(choice.size), lift: UInt32(choice.position),
            color: choice.color, outline: choice.playerOutline, background: background)
    }
}

extension PictureChoice {
    init(_ settings: FfiPictureSettings) {
        self.init()
        general.fit = switch settings.fit {
        case .fit: .fit
        case .fill: .fill
        case .stretch: .stretch
        }
        general.deinterlace = switch settings.deinterlace {
        case .auto: .auto
        case .on: .on
        case .off: .off
        }
        general.brightness = Int(settings.brightness)
        general.contrast = Int(settings.contrast)
        general.saturation = Int(settings.saturation)
        general.gamma = Int(settings.gamma)
        general.hue = Int(settings.hue)
        general.hdrPassthrough = settings.hdrPassthrough
        general.hardwareDecoding = settings.hardwareDecoding
        general.cropBars = settings.cropBars
        shape = PictureShape(aspect: PictureAspect(ratio: settings.aspect), rotation: Int(settings.rotation))
    }
}

extension PlayerModel {
    /// Changes the picture, remembers it and sends the whole group.
    public func setPicture(_ change: (inout PictureChoice) -> Void) {
        var wanted = picture
        change(&wanted)
        guard wanted != picture else { return }
        let reshaped = wanted.shape != picture.shape
        picture = wanted
        pictureStore.general = wanted.general
        if reshaped, let pictureKey { pictureStore.setShape(wanted.shape, for: pictureKey) }
        sendPicture()
    }

    /// Puts text subtitles under the picture or on it, at a share of their size.
    /// `minLift` keeps them clear of the controls.
    public func placeSubtitles(belowPicture: Bool, pictureOnTop: Bool, scalePercent: UInt32, minLift: Double = 0) {
        let wanted = FfiSubtitlePlacement(
            belowPicture: belowPicture, scalePercent: scalePercent, pictureOnTop: pictureOnTop, minLift: minLift)
        guard wanted != subtitlePlacement else { return }
        subtitlePlacement = wanted
        engine?.perform { try? $0.setSubtitlePlacement(placement: wanted) }
    }

    /// Changes the sound, remembers it and sends the whole group, not more
    /// often than a drag needs.
    public func setSound(_ change: (inout SoundChoice) -> Void) {
        var wanted = sound
        change(&wanted)
        guard wanted != sound else { return }
        sound = wanted
        soundStore.choice = wanted
        switch soundGate.changed(at: ProcessInfo.processInfo.systemUptime) {
        case .send: sendSound()
        case .wait(let seconds):
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.soundGate.due(at: ProcessInfo.processInfo.systemUptime)
                    self.sendSound()
                }
            }
        case .covered: break
        }
    }

    private func sendSound() {
        let settings = FfiSoundSettings(sound)
        engine?.perform { try? $0.setSound(sound: settings) }
    }

    /// Changes the look of text subtitles and remembers it.
    public func setSubtitleStyle(_ change: (inout SubtitleChoice) -> Void) {
        var wanted = subtitleStyle
        change(&wanted)
        guard wanted != subtitleStyle else { return }
        subtitleStyle = wanted
        subtitleStore.choice = wanted
        let style = FfiSubtitleStyle(wanted)
        engine?.perform { try? $0.setSubtitleStyle(style: style) }
    }

    /// Jumps to the line before or after this one.
    public func jumpToSubtitleLine(back: Bool) {
        engine?.perform { session in
            if back {
                try? session.previousSubtitleLine()
            } else {
                try? session.nextSubtitleLine()
            }
        }
    }

    /// Takes what is remembered for another item.
    func usePictureKey(_ key: String?) {
        pictureKey = key
        picture = pictureStore.choice(for: key)
    }

    /// The list moved on, or has now told what its episodes belong to.
    func followPicture() {
        guard openRequest != nil, let current = queue?.currentKey else { return }
        if case .episode(let show, _, _, _, _) = queueItems.first(where: { $0.key == current })?.kind {
            listShow = show
        }
        let key = PictureRules.memoryKey(queueKey: current, show: listShow)
        guard key != pictureKey else { return }
        let before = picture
        // Set by hand while the show was still unknown.
        if pictureKey == nil, let key, picture.shape != PictureShape() {
            pictureKey = key
            pictureStore.setShape(picture.shape, for: key)
            return
        }
        usePictureKey(key)
        if picture != before { sendPicture() }
    }

    private func sendPicture() {
        let settings = FfiPictureSettings(picture)
        engine?.perform { [weak self] session in
            do {
                try session.setPicture(picture: settings)
            } catch {
                // Refused: show what the player still has.
                let kept = session.state().picture
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { self?.takePicture(PictureChoice(kept)) }
                }
            }
        }
    }

    private func takePicture(_ kept: PictureChoice) {
        picture = kept
        pictureStore.general = kept.general
        if let pictureKey { pictureStore.setShape(kept.shape, for: pictureKey) }
    }

    /// Whether points can be set and frames stepped back.
    public var canLoop: Bool {
        seekable && durationMs != nil && status != .loading && status != .error && status != .idle
    }

    public var canStepForward: Bool {
        durationMs != nil && status != .loading && status != .error && status != .idle
    }

    /// Sets or clears the points at what is shown now. `done` hears what came
    /// of it.
    public func pressLoop(_ press: LoopPress, done: @escaping @MainActor (LoopOutcome) -> Void) {
        guard canLoop, let duration = durationMs else { return done(.unavailable) }
        let shown = position.shownMs
        engine?.perform { session in
            // Read here, behind the calls of earlier presses: two quick presses
            // must not both work on the loop from before the first.
            let state = session.state()
            let old = ABLoop(start: state.loopStartMs, end: state.loopEndMs)
            var (new, outcome) = LoopRules.press(press, at: shown, loop: old, durationMs: duration)
            do {
                for call in LoopRules.calls(from: old, to: new) {
                    switch call {
                    case .start(let ms): try session.setLoopStart(positionMs: ms)
                    case .end(let ms): try session.setLoopEnd(positionMs: ms)
                    case .clear: try session.clearLoop()
                    }
                }
            } catch {
                outcome = .unavailable
            }
            let said = outcome
            DispatchQueue.main.async { MainActor.assumeIsolated { done(said) } }
        }
    }

    /// Pauses and shows the frame beside this one. False when the step before
    /// is still on its way.
    @discardableResult
    public func stepFrame(backward: Bool) -> Bool {
        guard backward ? canLoop : canStepForward,
              framePacer.allows(position: position.positionMs, now: ProcessInfo.processInfo.systemUptime)
        else { return false }
        engine?.perform { session in
            if backward {
                try? session.stepFrameBackward()
            } else {
                try? session.stepFrameForward()
            }
        }
        return true
    }
}
