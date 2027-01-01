#if os(tvOS)
import QuartzCore
import SwiftUI
import UIKit

/// Owns the single plain `CAMetalLayer` handed to `libmpv` (`vo=gpu-next`,
/// `gpu-api=vulkan`, `gpu-context=moltenvk`) on Apple TV.
///
/// Matches `PlayerLayerHost` on iOS/macOS: `delegate = nil` prevents
/// MoltenVK 1.4.2 from KVO-observing a UIView and deadlocking on the main
/// thread, while MoltenVK owns `drawableSize`, `pixelFormat`, and HDR
/// `colorspace` (`VK_COLOR_SPACE_HDR10_ST2084_EXT` / BT.2020) when
/// `target-colorspace-hint=yes` is enabled in `libmpv`.
@MainActor
public final class TVMetalLayerHost {
    public let layer: CAMetalLayer
    public private(set) weak var window: UIWindow?
    var onWindowChanged: ((UIWindow?) -> Void)?

    public init() {
        let metalLayer = CAMetalLayer()
        metalLayer.delegate = nil
        // Non-zero initial geometry so libmpv/MoltenVK can build its initial
        // swapchain even before the first layout pass completes.
        metalLayer.bounds = CGRect(x: 0, y: 0, width: 1920, height: 1080)
        metalLayer.position = CGPoint(x: 960, y: 540)
        metalLayer.contentsScale = UIScreen.main.scale
        self.layer = metalLayer
    }

    public var layerPointer: Int64 {
        Int64(UInt(bitPattern: Unmanaged.passUnretained(layer).toOpaque()))
    }

    func attach(to view: TVMetalHostView) {
        let newWindow = view.window
        let windowChanged = window !== newWindow
        window = newWindow

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if layer.superlayer !== view.layer {
            layer.removeFromSuperlayer()
            view.layer.addSublayer(layer)
        }
        updateGeometryWithoutTransaction(bounds: view.bounds, scale: view.surfaceScale)
        CATransaction.commit()

        if windowChanged {
            onWindowChanged?(newWindow)
        }
    }

    func detach(from view: TVMetalHostView) {
        guard window === view.window || view.window == nil else { return }
        window = nil
        onWindowChanged?(nil)
    }

    func update(bounds: CGRect, scale: CGFloat) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        updateGeometryWithoutTransaction(bounds: bounds, scale: scale)
        CATransaction.commit()
    }

    private func updateGeometryWithoutTransaction(bounds: CGRect, scale: CGFloat) {
        guard bounds.width > 0, bounds.height > 0, scale > 0 else { return }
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
}

public final class TVMetalHostView: UIView {
    private var host: TVMetalLayerHost?

    public override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        isOpaque = true
        isUserInteractionEnabled = false
    }

    public required init?(coder: NSCoder) { nil }

    var surfaceScale: CGFloat {
        window?.screen.scale ?? (traitCollection.displayScale > 0 ? traitCollection.displayScale : 1)
    }

    func bind(host: TVMetalLayerHost) {
        self.host = host
        if window != nil {
            host.attach(to: self)
        }
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        guard let host, window != nil else { return }
        host.update(bounds: bounds, scale: surfaceScale)
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let host else { return }
        if window != nil {
            host.attach(to: self)
        } else {
            host.detach(from: self)
        }
    }
}

@MainActor
public struct TVMetalSurfaceRepresentable: UIViewRepresentable {
    public let host: TVMetalLayerHost

    public init(host: TVMetalLayerHost) {
        self.host = host
    }

    public func makeUIView(context: Context) -> TVMetalHostView {
        let view = TVMetalHostView(frame: .zero)
        view.bind(host: host)
        return view
    }

    public func updateUIView(_ uiView: TVMetalHostView, context: Context) {
        uiView.bind(host: host)
    }
}
#endif
