#if os(tvOS)
import AVFoundation
import Foundation
import Libmpv
import UIKit
@preconcurrency import VeloxCoreBindings

/// Thread-safe listener proxy receiving `FfiPlayerSession` callbacks from the
/// Rust event thread and forwarding snapshots onto the main actor.
private final class TVPlayerListenerProxy: FfiPlayerListener, @unchecked Sendable {
    private let lock = NSLock()
    private var closed = false
    private let onState: @Sendable (FfiPlayerState) -> Void
    private let onPosition: @Sendable (UInt64, UInt64?) -> Void

    init(
        onState: @escaping @Sendable (FfiPlayerState) -> Void,
        onPosition: @escaping @Sendable (UInt64, UInt64?) -> Void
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
        onState(state)
    }

    func onPositionChanged(positionMs: UInt64, bufferedMs: UInt64?, openId: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        if closed { return }
        onPosition(positionMs, bufferedMs)
    }
}

/// Owns the Apple TV `FfiPlayerSession` (backed by Rust `MpvCBridge` and
/// `libmpv` `vo=gpu-next` + MoltenVK) and automatically updates
/// `AVDisplayManager.preferredDisplayCriteria` whenever stream HDR metadata
/// (Dolby Vision / HDR10 / HDR10+ / HLG) or video frame rate changes.
@MainActor
public final class TVPlayerEngine: ObservableObject {
    public let layerHost = TVMetalLayerHost()

    @Published public private(set) var status: FfiPlaybackStatus = .idle
    @Published public private(set) var title: String = "Velox"
    @Published public private(set) var hdr: FfiHdrType = .sdr
    @Published public private(set) var fps: Double?
    @Published public private(set) var paused: Bool = false
    @Published public private(set) var positionMs: UInt64 = 0
    @Published public private(set) var durationMs: UInt64?
    @Published public private(set) var errorMessage: String?

    private let controlQueue = DispatchQueue(label: "velox-tv-player-control")
    private let cacheDirectory: String

    // Only touched on `controlQueue`.
    private nonisolated(unsafe) var session: FfiPlayerSession?
    private nonisolated(unsafe) var listener: TVPlayerListenerProxy?
    private nonisolated(unsafe) var destroyed = false

    private var appliedDynamicRange: TVDisplayCriteriaBridge.DynamicRange?
    private var appliedRefreshRateHz: Float = 0

    public init() {
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory())
        let dir = caches.appendingPathComponent("velox-tv-player", isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        self.cacheDirectory = dir.path

        layerHost.onWindowChanged = { [weak self] window in
            self?.syncDisplayCriteria(window: window)
        }
    }

    public var hdrBadgeLabel: String {
        switch hdr {
        case .dolbyVision: return "Dolby Vision"
        case .hdr10Plus: return "HDR10+"
        case .hdr10: return "HDR10"
        case .hlg: return "HLG"
        case .sdr: return "SDR"
        }
    }

    public var isActivePlayback: Bool {
        switch status {
        case .loading, .buffering, .playing, .paused:
            return true
        case .idle, .ended, .error:
            return false
        }
    }

    public func openURL(_ url: URL) {
        let path = url.isFileURL ? url.path : url.absoluteString
        let displayTitle = url.lastPathComponent.isEmpty ? path : url.lastPathComponent
        openPath(path, title: displayTitle)
    }

    public func openPath(_ path: String, title: String? = nil) {
        configureAudioSession()
        errorMessage = nil
        self.title = title ?? (path as NSString).lastPathComponent
        status = .loading

        let wid = layerHost.layerPointer
        let cacheDir = cacheDirectory

        controlQueue.async { [weak self] in
            guard let self else { return }
            do {
                let active = try self.ensureSession(initialWid: wid, cacheDir: cacheDir)
                _ = try active.openLocal(
                    path: path,
                    fileId: nil,
                    title: title,
                    startAt: .beginning,
                    paused: false
                )
            } catch {
                let message = error.localizedDescription
                Task { @MainActor [weak self] in
                    self?.status = .error
                    self?.errorMessage = message
                }
            }
        }
    }

    public func togglePlayPause() {
        controlQueue.async { [weak self] in
            try? self?.session?.togglePlayPause()
        }
    }

    public func seekRelative(deltaMs: Int64) {
        controlQueue.async { [weak self] in
            try? self?.session?.seekRelative(deltaMs: deltaMs, mode: .exact)
        }
    }

    public func stop() {
        controlQueue.async { [weak self] in
            try? self?.session?.stop()
        }
        status = .idle
        hdr = .sdr
        fps = nil
        paused = false
        syncDisplayCriteria(window: layerHost.window)
    }

    public func shutdown() {
        TVDisplayCriteriaBridge.reset(on: layerHost.window)
        appliedDynamicRange = nil
        appliedRefreshRateHz = 0
        controlQueue.async { [weak self] in
            guard let self else { return }
            self.destroyed = true
            let active = self.session
            let proxy = self.listener
            self.session = nil
            self.listener = nil
            if let active {
                try? active.flush()
                try? active.stop()
                try? active.shutdown()
            }
            proxy?.close()
        }
    }

    private nonisolated func ensureSession(
        initialWid: Int64,
        cacheDir: String
    ) throws -> FfiPlayerSession {
        if let session { return session }
        if destroyed {
            throw NSError(domain: "VeloxTVPlayer", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "TV player session has been shut down."
            ])
        }
        // Anchor Libmpv dynamic symbols so Rust's dlsym(RTLD_DEFAULT, ...) resolves mpv_*.
        _ = mpv_client_api_version()

        let proxy = TVPlayerListenerProxy(
            onState: { [weak self] state in
                Task { @MainActor [weak self] in
                    self?.apply(state: state)
                }
            },
            onPosition: { [weak self] posMs, _ in
                Task { @MainActor [weak self] in
                    self?.positionMs = posMs
                }
            }
        )

        let config = defaultPlayerConfig(platform: .tvos)
        #if DEBUG
        let debugLogs = true
        #else
        let debugLogs = false
        #endif

        let created = try FfiPlayerSession.newNative(
            config: config,
            listener: proxy,
            cacheDir: cacheDir,
            initialWid: initialWid,
            debugLogs: debugLogs,
            library: nil
        )
        self.listener = proxy
        self.session = created
        return created
    }

    private func apply(state: FfiPlayerState) {
        status = state.status
        if let incomingTitle = state.title, !incomingTitle.isEmpty {
            title = incomingTitle
        }
        hdr = state.video.hdr
        fps = state.video.fps
        paused = state.paused
        positionMs = state.positionMs
        durationMs = state.durationMs
        errorMessage = state.error?.message ?? state.openError?.message

        syncDisplayCriteria(window: layerHost.window)
    }

    /// Switches Apple TV's HDMI dynamic range (HDR10 / HLG / Dolby Vision) and
    /// refresh rate to match the active stream, and restores default display
    /// criteria once playback stops.
    private func syncDisplayCriteria(window: UIWindow?) {
        guard let window else { return }

        guard isActivePlayback else {
            if appliedDynamicRange != nil || appliedRefreshRateHz != 0 {
                TVDisplayCriteriaBridge.reset(on: window)
                appliedDynamicRange = nil
                appliedRefreshRateHz = 0
            }
            return
        }

        let targetRange: TVDisplayCriteriaBridge.DynamicRange
        switch hdr {
        case .dolbyVision: targetRange = .dolbyVision
        case .hdr10, .hdr10Plus: targetRange = .hdr10
        case .hlg: targetRange = .hlg
        case .sdr: targetRange = .sdr
        }

        let targetHz = Float(fps ?? 0)
        if appliedDynamicRange == targetRange && abs(appliedRefreshRateHz - targetHz) < 0.01 {
            return
        }

        TVDisplayCriteriaBridge.apply(
            to: window,
            refreshRateHz: targetHz,
            dynamicRange: targetRange
        )
        appliedDynamicRange = targetRange
        appliedRefreshRateHz = targetHz
    }

    private func configureAudioSession() {
        let audioSession = AVAudioSession.sharedInstance()
        try? audioSession.setCategory(.playback, mode: .moviePlayback, options: [])
        try? audioSession.setActive(true)
    }
}
#endif
