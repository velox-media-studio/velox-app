import Foundation
import QuartzCore
import SwiftUI
@preconcurrency import VeloxCoreBindings
#if os(iOS)
import UIKit
#else
import AppKit
#endif

/// Owns the one `CAMetalLayer` shared by every playback page for the lifetime
/// of the process.
///
/// The layer is a plain sublayer, not a view's backing layer, and has no
/// delegate. MoltenVK 1.4.2 (`MVKSurface`) checks whether the layer delegate is
/// an NSView/UIView; if so it KVO-observes the view and can dispatch to the
/// main thread and wait. Keeping `delegate == nil` avoids that coupling. mpv's
/// MoltenVK context polls `bounds × contentsScale` every 100 ms and recreates
/// its surface when the size changes, so we only update `bounds`, `position`
/// and `contentsScale` here. `drawableSize`, `pixelFormat` and `colorspace` are
/// owned by MoltenVK and are never touched by the app.
///
/// Ownership rules: only a view that is currently in a window can become the
/// owner. The most recent in-window view to request ownership (new page
/// appearing) takes the layer; an old page that is leaving can never take it
/// back because layout and scale changes only update geometry for the current
/// owner, and a view whose window is nil is never attached. When the owner
/// leaves its window, the most recent remaining in-window candidate receives
/// the layer so overlapping transitions hand off instead of going black.
@MainActor
public final class PlayerLayerHost {
    let layer: CAMetalLayer
    /// Only in builds that keep a playback record.
    let recorder: PlaybackRecorder?
    private weak var owner: PlayerSurfaceView?
    private var candidates: [WeakSurfaceView] = []
    private var orderByView: [ObjectIdentifier: UInt64] = [:]
    private var nextOrder: UInt64 = 0
    /// While set the layer keeps its size; letting go takes the owner's.
    var isHeld = false {
        didSet {
            if oldValue, !isHeld, let owner, owner.isInWindow {
                update(bounds: owner.surfaceBounds, scale: owner.surfaceScale)
            }
        }
    }

    private struct WeakSurfaceView {
        weak var view: PlayerSurfaceView?
    }

    init() {
        recorder = PlaybackRecorder.isSwitchedOn ? PlaybackRecorder() : nil
        let metalLayer = PacedMetalLayer(frames: recorder?.frames)
        metalLayer.delegate = nil
        // Non-zero before the first open: mpv will not create a surface for a
        // zero-sized layer.
        metalLayer.bounds = CGRect(x: 0, y: 0, width: 320, height: 180)
        metalLayer.position = CGPoint(x: 160, y: 90)
        metalLayer.contentsScale = 1
        layer = metalLayer
    }

    var layerPointer: Int64 {
        Int64(UInt(bitPattern: Unmanaged.passUnretained(layer).toOpaque()))
    }

    /// The view currently displaying the shared layer, if any.
    var ownerView: PlayerSurfaceView? { owner }

    /// Called when a view explicitly enters a window or is created. Only a
    /// view that is in a window can claim the layer; the newest claimant wins.
    func requestOwnership(from view: PlayerSurfaceView) {
        guard view.isInWindow else { return }
        nextOrder &+= 1
        orderByView[ObjectIdentifier(view)] = nextOrder
        candidates.removeAll { $0.view == nil || $0.view === view }
        candidates.append(WeakSurfaceView(view: view))
        owner = view
        attach(to: view)
    }

    /// Called from layout and display-scale changes. These never change the
    /// owner: they only refresh geometry when the caller is the owner and is
    /// still in a window, or hand an unowned layer to an in-window view.
    func viewNeedsLayer(_ view: PlayerSurfaceView) {
        guard view.isInWindow else {
            viewLeftWindow(view)
            return
        }
        if owner === view {
            if let viewLayer = view.surfaceLayer, layer.superlayer !== viewLayer {
                attach(to: view)
            } else {
                update(bounds: view.surfaceBounds, scale: view.surfaceScale)
            }
        } else if owner == nil || owner?.isInWindow != true {
            requestOwnership(from: view)
        }
    }

    /// Called when a view leaves its window. If it owned the layer, hand it to
    /// the newest remaining in-window candidate, or detach it when none exists.
    func viewLeftWindow(_ view: PlayerSurfaceView) {
        candidates.removeAll { $0.view == nil || $0.view === view }
        orderByView.removeValue(forKey: ObjectIdentifier(view))
        guard owner === view else { return }
        owner = nil
        promoteCandidate()
    }

    private func promoteCandidate() {
        candidates.removeAll { $0.view == nil }
        var best: PlayerSurfaceView?
        var bestOrder: UInt64 = 0
        for entry in candidates {
            guard let candidate = entry.view, candidate.isInWindow else { continue }
            let order = orderByView[ObjectIdentifier(candidate)] ?? 0
            if best == nil || order >= bestOrder {
                best = candidate
                bestOrder = order
            }
        }
        if let best {
            owner = best
            attach(to: best)
        } else if layer.superlayer != nil {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            layer.removeFromSuperlayer()
            CATransaction.commit()
        }
    }

    private func attach(to view: PlayerSurfaceView) {
        guard let viewLayer = view.surfaceLayer else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if layer.superlayer !== viewLayer {
            layer.removeFromSuperlayer()
            viewLayer.addSublayer(layer)
        }
        updateWithoutTransaction(bounds: view.surfaceBounds, scale: view.surfaceScale)
        CATransaction.commit()
    }

    func update(bounds: CGRect, scale: CGFloat) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        updateWithoutTransaction(bounds: bounds, scale: scale)
        CATransaction.commit()
    }

    private func updateWithoutTransaction(bounds: CGRect, scale: CGFloat) {
        guard !isHeld, bounds.width > 0, bounds.height > 0, scale > 0 else { return }
        layer.actions = [
            "bounds": NSNull(),
            "position": NSNull(),
            "contentsScale": NSNull(),
            "sublayers": NSNull(),
        ]
        layer.bounds = CGRect(origin: .zero, size: bounds.size)
        layer.position = CGPoint(x: bounds.midX, y: bounds.midY)
        layer.contentsScale = scale
    }

    /// Moves and shrinks the picture without changing the layer's size, so the
    /// player keeps its swapchain. `picture` is where the film shows inside the
    /// layer, `container` is the size of the page the layer fills, and `stage` is
    /// in points with y running down.
    public func setStage(_ stage: PlayerStage, picture: CGSize, container: CGSize, duration: Double) {
        CATransaction.begin()
        CATransaction.setDisableActions(duration <= 0)
        CATransaction.setAnimationDuration(duration)
        CATransaction.setAnimationTimingFunction(CAMediaTimingFunction(controlPoints: 0.3, 1.12, 0.4, 1))
        #if os(macOS)
        let down = layer.superlayer?.contentsAreFlipped() == true ? 1.0 : -1.0
        #else
        let down = 1.0
        #endif
        var transform = CATransform3DMakeTranslation(stage.offsetX, stage.offsetY * down, 0)
        transform = CATransform3DScale(transform, stage.scale, stage.scale, 1)
        layer.transform = transform
        if stage.cornerRadius > 0, stage.scale > 0 {
            let mask = (layer.mask as? CAShapeLayer) ?? CAShapeLayer()
            let shown = CGRect(
                x: (container.width - picture.width) / 2, y: (container.height - picture.height) / 2,
                width: picture.width, height: picture.height)
            let radius = min(stage.cornerRadius / stage.scale, min(shown.width, shown.height) / 2)
            mask.path = CGPath(roundedRect: shown, cornerWidth: radius, cornerHeight: radius, transform: nil)
            layer.mask = mask
        } else {
            layer.mask = nil
        }
        CATransaction.commit()
    }
}

#if os(iOS)
final class PlayerSurfaceView: UIView {
    private var host: PlayerLayerHost?

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        isOpaque = true
        isUserInteractionEnabled = false
        registerForTraitChanges([UITraitDisplayScale.self]) { (view: PlayerSurfaceView, _) in
            view.refreshLayer()
        }
    }

    required init?(coder: NSCoder) { nil }

    var isInWindow: Bool { window != nil }
    var surfaceLayer: CALayer? { layer }
    var surfaceBounds: CGRect { bounds }
    var surfaceScale: CGFloat {
        window?.screen.scale ?? (traitCollection.displayScale > 0 ? traitCollection.displayScale : 1)
    }

    /// The first attach of a view already in a window is a new page asking for
    /// the layer; later calls only refresh geometry.
    func attach(host: PlayerLayerHost) {
        let isNewPage = self.host !== host
        self.host = host
        if isNewPage {
            host.requestOwnership(from: self)
        }
        refreshLayer()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        refreshLayer()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let host else { return }
        if window != nil {
            host.requestOwnership(from: self)
        } else {
            host.viewLeftWindow(self)
        }
    }

    private func refreshLayer() {
        host?.viewNeedsLayer(self)
    }
}

@MainActor
struct PlayerSurfaceRepresentable: UIViewRepresentable {
    let host: PlayerLayerHost

    func makeUIView(context: Context) -> PlayerSurfaceView {
        let view = PlayerSurfaceView(frame: .zero)
        view.attach(host: host)
        return view
    }

    func updateUIView(_ uiView: PlayerSurfaceView, context: Context) {
        uiView.attach(host: host)
    }
}
#else
final class PlayerSurfaceView: NSView {
    private var host: PlayerLayerHost?

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
        layerContentsRedrawPolicy = .onSetNeedsDisplay
    }

    required init?(coder: NSCoder) { nil }

    override var isOpaque: Bool { true }

    var isInWindow: Bool { window != nil }
    var surfaceLayer: CALayer? { layer }
    var surfaceBounds: CGRect { bounds }
    var surfaceScale: CGFloat { window?.backingScaleFactor ?? 2 }

    /// The first attach of a view already in a window is a new page asking for
    /// the layer; later calls only refresh geometry.
    func attach(host: PlayerLayerHost) {
        let isNewPage = self.host !== host
        self.host = host
        if isNewPage {
            host.requestOwnership(from: self)
        }
        refreshLayer()
    }

    override func layout() {
        super.layout()
        refreshLayer()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard let host else { return }
        if window != nil {
            host.requestOwnership(from: self)
        } else {
            host.viewLeftWindow(self)
        }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        refreshLayer()
    }

    private func refreshLayer() {
        host?.viewNeedsLayer(self)
    }
}

@MainActor
struct PlayerSurfaceRepresentable: NSViewRepresentable {
    let host: PlayerLayerHost

    func makeNSView(context: Context) -> PlayerSurfaceView {
        let view = PlayerSurfaceView(frame: .zero)
        view.attach(host: host)
        return view
    }

    func updateNSView(_ nsView: PlayerSurfaceView, context: Context) {
        nsView.attach(host: host)
    }
}
#endif

@MainActor
public struct PlayerSurface: View {
    let host: PlayerLayerHost

    public init(host: PlayerLayerHost) {
        self.host = host
    }

    public var body: some View {
        PlayerSurfaceRepresentable(host: host)
    }
}
