// Seek bar pictures: what is shown and when the core fetches ahead.
import CoreGraphics
import Foundation
import ImageIO
import Observation
@preconcurrency import VeloxCoreBindings

/// Apart from the model, so that a new picture redraws only what shows it.
@MainActor
@Observable
public final class PlayerPreview {
    /// Nil while there is only the time to show.
    public private(set) var frame: PreviewFrame<CGImage>?
    public var picture: CGImage? { frame?.image }
    /// The core said this film gives no pictures.
    public private(set) var unavailable = false
    @ObservationIgnored private var shelf = PreviewShelf<PreviewFrame<CGImage>>()
    /// The user's setting.
    @ObservationIgnored fileprivate(set) var enabled = true
    @ObservationIgnored fileprivate var networkMetered = false
    @ObservationIgnored fileprivate var sentPolicy: FfiPreviewPolicy?

    var mailbox: PreviewMailbox<PreviewFrame<CGImage>> { shelf.mailbox }

    func follow(_ film: PreviewShelf<PreviewFrame<CGImage>>.Film?) {
        shelf.follow(film)
        show()
    }

    fileprivate func clear() {
        unavailable = false
        shelf.clear()
        show()
    }

    func arrived() {
        if shelf.receive() { show() }
    }

    fileprivate func unavailable(openId: UInt64) {
        guard shelf.film?.openId == openId else { return }
        clear()
        unavailable = true
    }

    private func show() {
        if frame?.image !== shelf.picture?.image || frame?.timeMs != shelf.picture?.timeMs {
            frame = shelf.picture
        }
    }
}

/// Receives pictures on a thread of the core and decodes them there.
nonisolated final class PreviewListenerProxy: FfiPreviewListener, Sendable {
    private let mailbox: PreviewMailbox<PreviewFrame<CGImage>>
    private let arrived: @Sendable () -> Void
    private let none: @Sendable (UInt64) -> Void

    init(
        mailbox: PreviewMailbox<PreviewFrame<CGImage>>,
        arrived: @escaping @Sendable () -> Void,
        none: @escaping @Sendable (UInt64) -> Void
    ) {
        self.mailbox = mailbox
        self.arrived = arrived
        self.none = none
    }

    func onPicture(picture: FfiPreviewPicture) {
        // Before decoding: a film or drag that starts meanwhile refuses it.
        let generation = mailbox.generation
        guard let image = Self.decode(picture.jpeg) else { return }
        let frame = PreviewFrame(image: image, timeMs: picture.timeMs)
        if mailbox.put(frame, openId: picture.openId, generation: generation) { arrived() }
    }

    func onUnavailable(openId: UInt64, reason: FfiPreviewUnavailable) {
        none(openId)
    }

    /// Decoded now, not when it is first drawn.
    static func decode(_ jpeg: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(jpeg as CFData, nil) else { return nil }
        let options = [kCGImageSourceShouldCacheImmediately: true] as CFDictionary
        return CGImageSourceCreateImageAtIndex(source, 0, options)
    }
}

extension PlayerModel {
    /// The setting "show pictures while dragging".
    public func setPreviewsEnabled(_ enabled: Bool) {
        preview.enabled = enabled
        if !enabled { preview.clear() }
        updatePreviewPolicy()
    }

    public func setNetworkMetered(_ metered: Bool) {
        preview.networkMetered = metered
        updatePreviewPolicy()
    }

    /// A drag starts: the time alone until its first picture.
    public func previewBegan() {
        preview.clear()
    }

    public func previewMoved(to positionMs: UInt64) {
        guard preview.enabled else { return }
        engine?.previewAt(positionMs)
    }

    public func previewEnded() {
        engine?.perform { $0.previewEnd() }
    }

    /// Takes both subtitle lines off the picture for a while.
    public func setSubtitlesHidden(_ hidden: Bool) {
        engine?.perform { try? $0.setSubtitlesHidden(hidden: hidden) }
    }

    func previewListener() -> PreviewListenerProxy {
        PreviewListenerProxy(
            mailbox: preview.mailbox,
            arrived: { [weak self] in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { self?.preview.arrived() }
                }
            },
            none: { [weak self] openId in
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { self?.preview.unavailable(openId: openId) }
                }
            })
    }

    var previewPolicy: FfiPreviewPolicy {
        let device = ProcessInfo.processInfo
        let hot = device.thermalState == .serious || device.thermalState == .critical
        return FfiPreviewPolicy(
            enabled: preview.enabled,
            fetchAhead: PreviewRules.fetchesAhead(
                local: !playsOverNetwork, metered: preview.networkMetered,
                lowPower: device.isLowPowerModeEnabled, hot: hot))
    }

    /// What a new engine starts with.
    func startingPreviewPolicy() -> FfiPreviewPolicy {
        let policy = previewPolicy
        preview.sentPolicy = policy
        return policy
    }

    func updatePreviewPolicy() {
        let policy = previewPolicy
        guard policy != preview.sentPolicy, let engine else { return }
        preview.sentPolicy = policy
        engine.setPreviewPolicy(policy)
    }

    /// Run with each state of the session.
    func followPreview(openId: UInt64) {
        let over = status == .idle || status == .error
        preview.follow(over ? nil : .init(openId: openId, itemKey: queue?.currentKey))
        updatePreviewPolicy()
    }

    /// Low power and heat end the fetching ahead. Kept for the life of the app.
    func observePreviewConditions() {
        let names = [
            ProcessInfo.thermalStateDidChangeNotification,
            Notification.Name.NSProcessInfoPowerStateDidChange,
        ]
        for name in names {
            _ = NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) {
                [weak self] _ in
                MainActor.assumeIsolated { self?.updatePreviewPolicy() }
            }
        }
    }
}
