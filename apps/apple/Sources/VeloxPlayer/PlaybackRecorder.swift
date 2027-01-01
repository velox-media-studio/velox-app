import Foundation
import QuartzCore
@preconcurrency import VeloxCoreBindings
#if os(iOS)
import UIKit
#else
import AppKit
#endif

/// The layer the player draws into. With no `frames` it behaves as a plain one.
/// The player asks for drawables on its own threads.
nonisolated final class PacedMetalLayer: CAMetalLayer {
    private(set) var frames: FrameTimes?

    init(frames: FrameTimes?) {
        self.frames = frames
        super.init()
        contentsGravity = .resizeAspect
    }

    /// Until the player has drawn at a new size the last frame stays up, and
    /// stretched to the new shape it looks squashed. MoltenVK asks for that with
    /// every swapchain, so what is set is ignored.
    override var contentsGravity: CALayerContentsGravity {
        get { super.contentsGravity }
        set { super.contentsGravity = .resizeAspect }
    }

    /// Core Animation copies layers through this.
    override init(layer: Any) {
        super.init(layer: layer)
    }

    required init?(coder: NSCoder) { nil }

    override func nextDrawable() -> (any CAMetalDrawable)? {
        let drawable = super.nextDrawable()
        #if !targetEnvironment(simulator)
        if let frames, let drawable {
            drawable.addPresentedHandler { frames.add($0.presentedTime) }
        }
        #endif
        return drawable
    }
}

/// Writes a line about how playback is going every ten seconds, to
/// `Library/Caches/playback-record.jsonl`. It exists only in builds made with
/// `VELOX_PLAYBACK_RECORD = YES`.
@MainActor
final class PlaybackRecorder {
    static var isSwitchedOn: Bool {
        Bundle.main.object(forInfoDictionaryKey: "VeloxPlaybackRecord") as? String == "YES"
    }

    let frames = FrameTimes()
    private weak var model: PlayerModel?
    private var timer: Timer?
    private var opened: UInt64?
    private var speed = 1.0
    private let started = ProcessInfo.processInfo.systemUptime
    private var sampled: (uptime: Double, cpu: Double)?
    private let totals = LinkTotals()
    private var countedNetworkChanges = 0
    private nonisolated static let writing = DispatchQueue(label: "velox-playback-record", qos: .utility)

    /// Called with each state from the player.
    func follow(_ model: PlayerModel, _ snapshot: PlayerSnapshot) {
        if timer == nil { start(model) }
        if opened != snapshot.openId || speed != snapshot.speed {
            opened = snapshot.openId
            speed = snapshot.speed
            frames.clear()
        }
        let moving = snapshot.status == .playing || snapshot.status == .buffering
        frames.setRunning(moving && !snapshot.paused && !snapshot.seeking)
    }

    private func start(_ model: PlayerModel) {
        self.model = model
        sampled = (started, Self.cpuSeconds())
        #if os(iOS)
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { [frames] _ in frames.restart() }
        #endif
        let timer = Timer(timeInterval: 10, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.record() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    private func record() {
        let uptime = ProcessInfo.processInfo.systemUptime
        let cpu = Self.cpuSeconds()
        let previous = sampled
        sampled = (uptime, cpu)
        guard let model, model.status != .idle, model.status != .ended,
              let engine = model.engine else { return }
        // Opening, paused and failed states are worth a line only when data
        // was still being asked for.
        let moving = model.status == .playing || model.status == .buffering

        var link = LinkRecord()
        link.status = String(describing: model.status)
        link.connection = String(describing: model.connection)
        link.seeking = model.seeking
        #if os(iOS)
        link.background = UIApplication.shared.applicationState == .background
        #endif
        link.networkChanges = model.networkChanges - countedNetworkChanges
        countedNetworkChanges = model.networkChanges
        let openId = opened ?? 0

        var line = PlaybackRecordLine()
        line.seconds = uptime - started
        line.appVersion = Self.appVersion
        line.screenHz = screenHz(model)
        line.lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        line.thermal = Self.thermal
        line.memoryMB = Self.footprintMB()
        if let previous, uptime > previous.uptime {
            line.cpuPercent = (cpu - previous.cpu) / (uptime - previous.uptime) * 100
        }
        line.speed = speed
        let times = frames.drain()
        (line.screenPotentialEDR, line.screenCurrentEDR) = screenEDR(model)
        let screenShowsHdr = model.screenShowsHdr
        let speed = speed
        let file = URL.cachesDirectory.appending(path: "playback-record.jsonl")

        // Reading blocks, so it takes its turn on the player's queue.
        engine.perform { [line, link, totals] session in
            var line = line
            var link = link
            let stats = engine.recordStats(session)
            let grown = totals.grown(
                [stats.bytesRead, stats.requests, stats.timeouts, stats.reconnects,
                 stats.reconnectMs, stats.wastedBytes],
                openId: openId)
            link.bytesRead = grown[0]
            link.requests = grown[1]
            link.timeouts = grown[2]
            link.reconnects = grown[3]
            link.reconnectMs = grown[4]
            link.wastedBytes = grown[5]
            // The longest since the line before: reading it starts it over.
            link.slowestMs = stats.slowestMs
            link.speed = stats.speed
            link.lanes = stats.lanes
            link.laneSpeeds = stats.laneSpeeds
            link.trialBefore = stats.trialBefore
            link.trialAfter = stats.trialAfter
            link.rttMs = stats.rttMs
            link.waitedMs = stats.waitedMs
            guard moving || link.sawActivity else { return }
            line.link = link
            for name in PlaybackRecordRules.properties {
                line.player[name] = try? session.getPropertyString(name: name)
            }
            let details = session.playbackDetails()
            line.hdrTag = PlaybackRecordRules.hdrTag(
                sourceIsHdr: details.badges.contains {
                    switch $0 {
                    case .dolbyVision, .hdr10Plus, .hdr10, .hlg: true
                    default: false
                    }
                },
                outputIsHdr: details.video?.outputIsHdr,
                screenShowsHdr: screenShowsHdr)
            Self.writing.async { [line] in
                var line = line
                let fps = ["container-fps", "estimated-vf-fps"]
                    .compactMap { line.player[$0].flatMap(Double.init) }
                    .first { $0 > 0 }
                line.pacing = PacingStats(times: times, fps: fps, speed: speed, screenHz: line.screenHz)
                line.bitDepth = PlaybackRecordRules.bitDepth(
                    pixelFormat: line.player["video-params/hw-pixelformat"]
                        ?? line.player["video-params/pixelformat"])
                try? PlaybackRecordRules.append(line, to: file)
            }
        }
    }

    private func screenHz(_ model: PlayerModel) -> Int {
        #if os(iOS)
        return model.layerHost.ownerView?.window?.screen.maximumFramesPerSecond ?? 0
        #else
        return model.layerHost.ownerView?.window?.screen?.maximumFramesPerSecond ?? 0
        #endif
    }

    private func screenEDR(_ model: PlayerModel) -> (potential: Double?, current: Double?) {
        #if os(iOS)
        let screen = model.layerHost.ownerView?.window?.screen
        return (screen.map { Double($0.potentialEDRHeadroom) }, screen.map { Double($0.currentEDRHeadroom) })
        #else
        let screen = model.layerHost.ownerView?.window?.screen
        return (
            screen.map { Double($0.maximumPotentialExtendedDynamicRangeColorComponentValue) },
            screen.map { Double($0.maximumExtendedDynamicRangeColorComponentValue) })
        #endif
    }

    private static var appVersion: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }

    private static var thermal: String {
        switch ProcessInfo.processInfo.thermalState {
        case .nominal: "nominal"
        case .fair: "fair"
        case .serious: "serious"
        case .critical: "critical"
        @unknown default: "unknown"
        }
    }

    /// User and system time of this process so far.
    private static func cpuSeconds() -> Double {
        var usage = rusage()
        guard getrusage(RUSAGE_SELF, &usage) == 0 else { return 0 }
        func seconds(_ value: timeval) -> Double {
            Double(value.tv_sec) + Double(value.tv_usec) / 1_000_000
        }
        return seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }

    private static func footprintMB() -> Double? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(
            MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        return Double(info.phys_footprint) / 1_048_576
    }
}
