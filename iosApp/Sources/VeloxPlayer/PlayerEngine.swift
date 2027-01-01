import Foundation
@preconcurrency import VeloxCoreBindings

/// Receives session callbacks on the Rust `velox-events` thread. Closing the
/// proxy waits for any in-flight callback and guarantees no further callback
/// enters afterwards.
final class PlayerListenerProxy: FfiPlayerListener, @unchecked Sendable {
    private let lock = NSLock()
    private var closed = false
    private let onState: @Sendable (PlayerSnapshot) -> Void
    private let onPosition: @Sendable (UInt64, UInt64?, UInt64) -> Void

    init(
        onState: @escaping @Sendable (PlayerSnapshot) -> Void,
        onPosition: @escaping @Sendable (UInt64, UInt64?, UInt64) -> Void
    ) {
        self.onState = onState
        self.onPosition = onPosition
    }

    func close() {
        lock.lock()
        closed = true
        lock.unlock()
    }

    func onStateChanged(state: FfiPlayerState) {
        lock.lock()
        defer { lock.unlock() }
        if closed { return }
        onState(PlayerSnapshot(state))
    }

    func onPositionChanged(positionMs: UInt64, bufferedMs: UInt64?, openId: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        if closed { return }
        onPosition(positionMs, bufferedMs, openId)
    }
}

/// The library to save progress in, once there is one. Waits at most the given
/// number of seconds while it is being opened; never called on the main thread.
public typealias PlayerLibraryProvider = @Sendable (TimeInterval) -> FfiLibrary?

/// Owns the single `MpvSwiftBridge` and `FfiPlayerSession`.
///
/// Every blocking mpv/session call runs on `controlQueue`, a serial background
/// queue. The main thread never synchronously waits for mpv, creating the
/// session, stopping, or destroying it.
final class PlayerEngine: @unchecked Sendable {
    let controlQueue = SerialWorkQueue(label: "velox-player-control")
    private let layerPointer: Int64
    private let cacheDirectory: String
    private let onState: @Sendable (PlayerSnapshot) -> Void
    private let onPosition: @Sendable (UInt64, UInt64?, UInt64) -> Void
    private let library: PlayerLibraryProvider?

    // Only touched on controlQueue.
    private(set) var session: FfiPlayerSession?
    private var savesProgress = false
    private var bridge: MpvSwiftBridge?
    private var listener: PlayerListenerProxy?
    private var destroyed = false
    /// The preference for the next file, and the one the session was made with.
    private var prefersMetal = false
    private var sessionPrefersMetal = false
    private var slowestRead = SlowestReadHold()
    private let previewListener: PreviewListenerProxy?
    private var previewPolicy: FfiPreviewPolicy
    private let wantedPicture = LatestValue<UInt64>()

    init(
        layerPointer: Int64,
        cacheDirectory: String,
        library: PlayerLibraryProvider? = nil,
        previewListener: PreviewListenerProxy? = nil,
        previewPolicy: FfiPreviewPolicy = FfiPreviewPolicy(),
        onState: @escaping @Sendable (PlayerSnapshot) -> Void,
        onPosition: @escaping @Sendable (UInt64, UInt64?, UInt64) -> Void
    ) {
        self.layerPointer = layerPointer
        self.cacheDirectory = cacheDirectory
        self.library = library
        self.previewListener = previewListener
        self.previewPolicy = previewPolicy
        self.onState = onState
        self.onPosition = onPosition
    }

    #if DEBUG
    private static let muteOnOpen = ProcessInfo.processInfo.arguments.contains("-muteForTesting")
    #else
    private static let muteOnOpen = false
    #endif

    private static var platform: FfiPlayerPlatform {
        #if os(iOS)
        return .ios
        #else
        return .macos
        #endif
    }

    private func ensureSession() throws -> FfiPlayerSession {
        if let session { return session }
        guard !destroyed else {
            throw NSError(domain: "VeloxPlayer", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Player session has been shut down."
            ])
        }
        let bridge = try MpvSwiftBridge(layerPointer: layerPointer)
        let listener = PlayerListenerProxy(onState: onState, onPosition: onPosition)
        var config = defaultPlayerConfig(platform: Self.platform)
        config.preferMetal = prefersMetal
        // A file the app was launched with can arrive before the core is open.
        // After a short wait it plays without saving progress.
        let library = self.library?(2)
        let session: FfiPlayerSession
        do {
            if let library {
                session = try FfiPlayerSession.withLibrary(
                    config: config,
                    bridge: bridge,
                    listener: listener,
                    cacheDir: cacheDirectory,
                    library: library
                )
            } else {
                session = try FfiPlayerSession(
                    config: config,
                    bridge: bridge,
                    listener: listener,
                    cacheDir: cacheDirectory
                )
            }
        } catch {
            // Session construction can fail after mpv_initialize; tear down the
            // native handle here on the control queue before rethrowing.
            bridge.terminateMpv()
            throw error
        }
        // Start reading mpv events only after the Rust session exists; queued
        // events and property changes are then delivered in order.
        bridge.startEventLoop(session: session)
        // A playback library without the frame functions says so per drag.
        session.setPreviewPolicy(policy: previewPolicy)
        try? session.setPreviewListener(listener: previewListener)
        self.bridge = bridge
        self.listener = listener
        self.session = session
        sessionPrefersMetal = config.preferMetal
        savesProgress = library != nil
        return session
    }

    /// Stops playback, shuts the Rust session down, stops the mpv event thread
    /// and then destroys mpv. The session needs the player's events until it
    /// has shut down. No callback arrives afterwards.
    private func tearDownSession() {
        let session = self.session
        let bridge = self.bridge
        let listener = self.listener
        self.session = nil
        self.bridge = nil
        self.listener = nil
        savesProgress = false

        if let session {
            // Save the latest progress before tearing down playback.
            try? session.flush()
            try? session.stop()
            try? session.shutdown()
        }
        bridge?.stopEventLoop()
        listener?.close()
        bridge?.terminateMpv()
    }

    func open(
        path: String,
        title: String?,
        startAt: FfiStartAt = .beginning,
        paused: Bool = false,
        fileId: UInt64? = nil,
        picture: FfiPictureSettings,
        sound: FfiSoundSettings,
        style: FfiSubtitleStyle,
        subtitles: FfiSubtitlePlacement,
        completion: @escaping @Sendable (UInt64?, String?) -> Void
    ) {
        controlQueue.async { [weak self] in
            guard let self else { completion(nil, "Player session unavailable."); return }
            do {
                let session = try self.preparedSession()
                self.slowestRead.reset()
                // Before the file, so that no frame shows any other way.
                try? session.setPicture(picture: picture)
                try? session.setSound(sound: sound)
                try? session.setSubtitleStyle(style: style)
                try? session.setSubtitlePlacement(placement: subtitles)
                let openId = try session.openLocal(
                    path: path,
                    fileId: fileId,
                    title: title,
                    startAt: startAt,
                    paused: paused
                )
                completion(openId, nil)
            } catch {
                completion(nil, Self.describe(error))
            }
        }
    }

    /// Opens a target of a source or the library. The session is made on the
    /// control queue; the connecting happens on the core's threads, so that
    /// `stop` is not held up.
    func openTarget(
        _ request: PlayRequest,
        paused: Bool,
        picture: FfiPictureSettings,
        sound: FfiSoundSettings,
        style: FfiSubtitleStyle,
        subtitles: FfiSubtitlePlacement,
        completion: @escaping @Sendable (Result<UInt64, FfiSourceError>) -> Void
    ) {
        controlQueue.async { [weak self] in
            guard let self else { return completion(.failure(.Closed)) }
            let session: FfiPlayerSession
            do {
                session = try self.preparedSession()
            } catch {
                return completion(.failure(.Other))
            }
            self.slowestRead.reset()
            try? session.setPicture(picture: picture)
            try? session.setSound(sound: sound)
            try? session.setSubtitleStyle(style: style)
            try? session.setSubtitlePlacement(placement: subtitles)
            let start: FfiStartAt
            switch request.startAt {
            case .resume: start = .resume
            case .beginning: start = .beginning
            case .position(let milliseconds): start = .position(positionMs: milliseconds)
            }
            Task.detached {
                do {
                    let openId = try await session.playTarget(
                        core: request.core, target: request.target, startAt: start, paused: paused)
                    completion(.success(openId))
                } catch {
                    completion(.failure(error as? FfiSourceError ?? .Other))
                }
            }
        }
    }

    /// The items of the list; nil when they could not be read.
    func queueContents(core: FfiCore, completion: @escaping @Sendable (sending FfiQueueContents?) -> Void) {
        controlQueue.async { [weak self] in
            guard let session = self?.session else { return completion(nil) }
            Task.detached {
                completion(try? await session.queueContents(core: core))
            }
        }
    }

    /// The core's counts of what was read from the source. Every reader goes
    /// through here: reading starts the longest read over, and the playback
    /// record is owed that. Only called on `controlQueue`, from `perform`.
    func sourceStats(_ session: FfiPlayerSession) -> SourceReadStats {
        let stats = session.sourceReadStats()
        slowestRead.note(stats.slowestMs)
        return stats
    }

    /// The same for the playback record, with the longest read since its last one.
    func recordStats(_ session: FfiPlayerSession) -> SourceReadStats {
        var stats = session.sourceReadStats()
        stats.slowestMs = slowestRead.take(stats.slowestMs)
        return stats
    }

    /// The bytes read from the source, in turn like `perform`, but answering
    /// also when there is no session.
    func askSourceBytes(_ answer: @escaping @Sendable (UInt64?) -> Void) {
        controlQueue.async { [weak self] in
            guard let self, let session else { return answer(nil) }
            answer(sourceStats(session).bytesRead)
        }
    }

    /// Runs `command` on the session, in turn with everything else asked of it.
    func perform(_ command: @escaping @Sendable (FfiPlayerSession) -> Void) {
        controlQueue.async { [weak self] in
            guard let session = self?.session else { return }
            command(session)
        }
    }

    /// Only the newest place waits, however fast the finger moves.
    func previewAt(_ milliseconds: UInt64) {
        guard wantedPicture.put(milliseconds) else { return }
        controlQueue.async { [weak self] in
            guard let self, let wanted = self.wantedPicture.take() else { return }
            self.session?.previewAt(positionMs: wanted)
        }
    }

    /// Also for a session made later.
    func setPreviewPolicy(_ policy: FfiPreviewPolicy) {
        controlQueue.async { [weak self] in
            self?.previewPolicy = policy
            self?.session?.setPreviewPolicy(policy: policy)
        }
    }

    /// The session to open with. Only called on `controlQueue`.
    private func preparedSession() throws -> FfiPlayerSession {
        // The library was not there for the last session but is now, or the
        // picture is to be drawn another way, which only a new player can do.
        var carried: FfiPlayerState?
        if let current = self.session,
           sessionPrefersMetal != prefersMetal || (!savesProgress && library?(0) != nil) {
            carried = current.state()
            tearDownSession()
        }
        let session = try ensureSession()
        if let carried {
            carry(carried, to: session)
        }
        if Self.muteOnOpen {
            // Tests must never make sound on the host machine.
            try? session.setVolume(volume: 0)
        }
        return session
    }

    /// What was set on the player that is being replaced.
    private func carry(_ state: FfiPlayerState, to session: FfiPlayerSession) {
        try? session.setVolume(volume: state.volume)
        try? session.setMuted(muted: state.isMuted)
        try? session.setSpeed(speed: state.speed)
        if let queue = state.queue {
            try? session.setQueueMode(mode: queue.mode)
            try? session.setAfterPlayback(after: queue.afterPlayback)
            try? session.setSleepTimer(timer: queue.sleepTimer)
        }
    }

    func setPrefersMetal(_ prefers: Bool) {
        controlQueue.async { [weak self] in
            self?.prefersMetal = prefers
        }
    }

    func stop(completion: (@Sendable () -> Void)? = nil) {
        controlQueue.async { [weak self] in
            guard let self else { completion?(); return }
            if let session = self.session {
                try? session.stop()
            }
            completion?()
        }
    }

    func play() {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.play()
        }
    }

    func pause() {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.pause()
        }
    }

    /// Pauses and waits for it, but never longer than `seconds`.
    func pauseAndWait(seconds: Double) {
        let done = DispatchSemaphore(value: 0)
        let deadline = DispatchTime.now() + seconds
        controlQueue.async { [weak self] in
            defer { done.signal() }
            guard let self, let session = self.session, let bridge = self.bridge else { return }
            try? session.pause()
            // The session only passes the command on; ask the player until it has it.
            while DispatchTime.now() < deadline, (try? bridge.getPropertyString(name: "pause")) == "no" {
                Thread.sleep(forTimeInterval: 0.005)
            }
        }
        _ = done.wait(timeout: deadline)
    }

    func togglePlayPause() {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.togglePlayPause()
        }
    }

    func seek(to milliseconds: UInt64, mode: FfiSeekMode) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.seekTo(positionMs: milliseconds, mode: mode)
        }
    }

    func seekExact(to milliseconds: UInt64) {
        seek(to: milliseconds, mode: .exact)
    }

    func seekRelative(deltaMs: Int64, mode: FfiSeekMode) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.seekRelative(deltaMs: deltaMs, mode: mode)
        }
    }

    func setSpeed(_ speed: Double) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.setSpeed(speed: speed)
        }
    }

    func setVolume(_ volume: Double) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.setVolume(volume: volume)
        }
    }

    func setMuted(_ muted: Bool) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.setMuted(muted: muted)
        }
    }

    func selectAudioTrack(_ trackId: Int64) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.selectAudioTrack(trackId: trackId)
        }
    }

    func selectSubtitleTrack(_ trackId: Int64?) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.selectSubtitleTrack(trackId: trackId)
        }
    }

    func selectSecondarySubtitle(_ trackId: Int64?) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.selectSecondarySubtitle(trackId: trackId)
        }
    }

    func addSubtitleFile(path: String, completion: @escaping @Sendable (Bool) -> Void) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return completion(false) }
            do {
                try session.addSubtitleFile(path: path, title: nil, lang: nil, select: true)
                completion(true)
            } catch {
                completion(false)
            }
        }
    }

    func setSubtitleDelay(_ milliseconds: Int64) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.setSubtitleDelay(delayMs: milliseconds)
        }
    }

    func setAudioDelay(_ milliseconds: Int64) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.setAudioDelay(delayMs: milliseconds)
        }
    }

    func seekToChapter(_ index: UInt32) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { return }
            try? session.seekToChapter(index: index)
        }
    }

    /// Reloads the current open. `completion` receives the error text when the
    /// session cannot reload at all, so the page does not stay loading.
    func retry(completion: @escaping @Sendable (String?) -> Void) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else {
                completion("Player session unavailable.")
                return
            }
            do {
                try session.retry()
                completion(nil)
            } catch {
                completion(Self.describe(error))
            }
        }
    }

#if DEBUG
    func debugProperty(_ name: String, completion: @escaping @Sendable (String?) -> Void) {
        controlQueue.async { [weak self] in
            guard let self, let session = self.session else { completion(nil); return }
            completion(try? session.getPropertyString(name: name))
        }
    }

    func debugScreenshotRaw(completion: @escaping @Sendable (MpvSwiftBridge.RawScreenshot?, String?) -> Void) {
        controlQueue.async { [weak self] in
            guard let self, let bridge = self.bridge else {
                completion(nil, "no bridge")
                return
            }
            do {
                completion(try bridge.screenshotRawWindow(), nil)
            } catch {
                completion(nil, String(describing: error))
            }
        }
    }
#endif

    /// Tears down the session in the documented order on a background thread:
    /// stop playback, stop/join the mpv event thread, shut down the Rust
    /// session, then call `mpv_terminate_destroy`. Afterwards no callback can
    /// be delivered because the listener proxy is closed.
    func shutdown(completion: @escaping @Sendable () -> Void) {
        // Strong on purpose: the owner drops the engine as soon as it asks, and
        // the teardown still has to run before `completion` says it is done.
        controlQueue.async { [self] in
            self.destroyed = true
            self.tearDownSession()
            completion()
            self.controlQueue.stop()
        }
    }

    private static func describe(_ error: Error) -> String {
        if let localized = error as? LocalizedError, let description = localized.errorDescription {
            return description
        }
        return String(describing: error)
    }
}
