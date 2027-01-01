#if os(iOS)
import SwiftUI
import UIKit
import VeloxPlayer

/// Two fingers anywhere on the page, buttons included. The recognizer sits on
/// the window, above every control: once it begins, the touches under it are
/// cancelled, so nothing is pressed and a swipe or a hold ends.
struct PlayerPinchSurface: UIViewRepresentable {
    /// Whether a finger here, in the window, may pinch.
    let accepts: @MainActor (CGPoint) -> Bool
    let began: @MainActor () -> Void
    let pinched: @MainActor (PictureFit) -> Void

    func makeUIView(context _: Context) -> PlayerPinchView {
        let view = PlayerPinchView()
        update(view)
        return view
    }

    func updateUIView(_ view: PlayerPinchView, context _: Context) {
        update(view)
    }

    private func update(_ view: PlayerPinchView) {
        view.accepts = accepts
        view.began = began
        view.pinched = pinched
    }

    static func dismantleUIView(_ view: PlayerPinchView, coordinator _: ()) {
        view.detach()
    }
}

final class PlayerPinchView: UIView, UIGestureRecognizerDelegate {
    var accepts: (@MainActor (CGPoint) -> Bool)?
    var began: (@MainActor () -> Void)?
    var pinched: (@MainActor (PictureFit) -> Void)?
    private var once = PinchOnce()
    private lazy var recognizer: UIPinchGestureRecognizer = {
        let recognizer = UIPinchGestureRecognizer(target: self, action: #selector(changed))
        recognizer.delegate = self
        recognizer.delaysTouchesEnded = false
        return recognizer
    }()

    override init(frame: CGRect) {
        super.init(frame: frame)
        isUserInteractionEnabled = false
    }

    required init?(coder: NSCoder) { nil }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        detach()
        window?.addGestureRecognizer(recognizer)
    }

    func detach() {
        recognizer.view?.removeGestureRecognizer(recognizer)
    }

    @objc private func changed() {
        switch recognizer.state {
        case .began:
            once.began()
            began?()
            answer()
        case .changed:
            answer()
        default:
            break
        }
    }

    private func answer() {
        if let fit = once.changed(scale: recognizer.scale) { pinched?(fit) }
    }

    func gestureRecognizer(_: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        accepts?(touch.location(in: nil)) ?? false
    }
}
#endif
