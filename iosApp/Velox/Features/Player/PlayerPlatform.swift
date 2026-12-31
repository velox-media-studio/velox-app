import SwiftUI
import VeloxPlayer
#if os(iOS)
import MediaPlayer
import UIKit
#else
import AppKit
#endif

#if os(iOS)
/// Feeds touches and hardware keys to the page. The meaning of a touch is
/// worked out by `PlayerGestureMachine`.
struct PlayerTouchSurface: UIViewRepresentable {
    /// The item of the list playing; a touch does not carry over to another.
    let item: String?
    let context: @MainActor (Double, Double) -> PlayerGestureMachine.Context
    let perform: @MainActor ([PlayerGestureMachine.Action]) -> Void
    let key: @MainActor (PlayerKey) -> Void

    func makeUIView(context _: Context) -> PlayerTouchView {
        let view = PlayerTouchView()
        update(view)
        return view
    }

    func updateUIView(_ view: PlayerTouchView, context _: Context) {
        update(view)
    }

    private func update(_ view: PlayerTouchView) {
        view.makeContext = context
        view.perform = perform
        view.key = key
        view.item = item
    }

    static func dismantleUIView(_ view: PlayerTouchView, coordinator _: ()) {
        view.stop()
    }
}

final class PlayerTouchView: UIView {
    var makeContext: (@MainActor (Double, Double) -> PlayerGestureMachine.Context)?
    var perform: (@MainActor ([PlayerGestureMachine.Action]) -> Void)?
    var key: (@MainActor (PlayerKey) -> Void)?

    var item: String? {
        didSet {
            if let oldValue, let item, oldValue != item { forgetTouch() }
        }
    }

    private var machine = PlayerGestureMachine()
    private var finger: UITouch?
    /// The other finger of a pinch.
    private var second: UITouch?
    private var timer: Timer?

    override init(frame: CGRect) {
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        backgroundColor = .clear
        NotificationCenter.default.addObserver(
            self, selector: #selector(leftScreen), name: UIApplication.didEnterBackgroundNotification, object: nil)
    }

    required init?(coder: NSCoder) { nil }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil { becomeFirstResponder() }
    }

    func stop() {
        timer?.invalidate()
        deliver(machine.cancel())
    }

    /// A swipe, a hold or a run of double taps ends with the item it began on.
    private func forgetTouch() {
        finger = nil
        second = nil
        timer?.invalidate()
        let actions = machine.cancel()
        machine = PlayerGestureMachine()
        // Not while SwiftUI is updating its views.
        Task { [weak self] in
            if !actions.isEmpty { self?.perform?(actions) }
        }
    }

    @objc private func leftScreen() {
        finger = nil
        second = nil
        stop()
    }

    private func point(_ touch: UITouch) -> PlayerGestureMachine.Point {
        let location = touch.location(in: self)
        return .init(x: location.x, y: location.y)
    }

    private var now: TimeInterval { ProcessInfo.processInfo.systemUptime }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        becomeFirstResponder()
        for touch in touches {
            guard let context = makeContext?(bounds.width, bounds.height) else { return }
            if finger == nil {
                finger = touch
            } else if second == nil {
                second = touch
            } else {
                continue
            }
            deliver(machine.down(point(touch), at: now, context: context))
            if touch === second, let distance { machine.pinchBegan(distance: distance) }
        }
    }

    private var distance: Double? {
        guard let finger, let second else { return nil }
        let one = point(finger), other = point(second)
        return hypot(one.x - other.x, one.y - other.y)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        if let distance { deliver(machine.pinchMoved(distance: distance)) }
        guard let finger, touches.contains(finger) else { return }
        deliver(machine.move(point(finger), at: now))
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        if let second, touches.contains(second) {
            self.second = nil
            machine.pinchEnded()
        }
        guard let finger, touches.contains(finger) else { return }
        self.finger = nil
        machine.pinchEnded()
        deliver(machine.up(point(finger), at: now))
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        finger = nil
        second = nil
        deliver(machine.cancel())
    }

    private func deliver(_ actions: [PlayerGestureMachine.Action]) {
        if !actions.isEmpty { perform?(actions) }
        schedule()
    }

    private func schedule() {
        timer?.invalidate()
        guard let deadline = machine.nextDeadline else { return }
        let timer = Timer(timeInterval: max(deadline - now, 0) + 0.005, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.deliver(self.machine.tick(at: self.now))
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    // MARK: Hardware keyboard

    override var canBecomeFirstResponder: Bool { true }

    /// The page takes keys and never text. Without an input view of its own the
    /// system brings up its keyboard when a row's menu opens over the page.
    private let noKeyboard = UIView()
    override var inputView: UIView? { noKeyboard }

    override var keyCommands: [UIKeyCommand]? {
        let inputs = [" ", UIKeyCommand.inputLeftArrow, UIKeyCommand.inputRightArrow, UIKeyCommand.inputUpArrow,
                      UIKeyCommand.inputDownArrow, UIKeyCommand.inputEscape, "m", "f", "s", "[", "]", "o", ",", ".", "l", "n", "i"]
        return inputs.map { input in
            let command = UIKeyCommand(input: input, modifierFlags: [], action: #selector(pressed(_:)))
            command.wantsPriorityOverSystemBehavior = true
            // Holding L would go round the loop again and again.
            // iOS 18 has no such setter and would throw, whatever the header says.
            if input == "l", command.responds(to: #selector(setter: UIKeyCommand.repeatBehavior)) {
                command.repeatBehavior = .nonRepeatable
            }
            return command
        }
    }

    @objc private func pressed(_ command: UIKeyCommand) {
        let key: PlayerKey
        switch command.input {
        case " ": key = .space
        case UIKeyCommand.inputLeftArrow: key = .left
        case UIKeyCommand.inputRightArrow: key = .right
        case UIKeyCommand.inputUpArrow: key = .up
        case UIKeyCommand.inputDownArrow: key = .down
        case UIKeyCommand.inputEscape: key = .escape
        case let input?: key = .character(input)
        case nil: return
        }
        self.key?(key)
    }
}

extension UIScreen: DimmableScreen {}

/// Brightness and volume of the device. Brightness goes back to what it was
/// when the page is left or the app goes to the background.
@MainActor
final class PlayerDeviceLevels {
    /// Holds the system's volume slider, out of sight. While it is in a window
    /// the system shows no volume overlay of its own. Made when the page first
    /// puts it up.
    private(set) lazy var volumeView: MPVolumeView = {
        PlayerDrawCount.note("volumeView")
        let view = MPVolumeView(frame: CGRect(x: -2000, y: -2000, width: 100, height: 40))
        view.alpha = 0.01
        view.isUserInteractionEnabled = false
        view.accessibilityElementsHidden = true
        return view
    }()
    private var memory = BrightnessMemory()
    private let background = SingleObserver()

    /// The page is up.
    func attach() {
        background.start(UIApplication.didEnterBackgroundNotification) { [weak self] in
            self?.restore()
        }
    }

    /// The page is gone.
    func detach() {
        background.stop()
        restore()
    }

    private var screen: UIScreen? { volumeView.window?.windowScene?.screen }

    var brightness: Double? { screen.map { Double($0.brightness) } }

    func setBrightness(_ value: Double) {
        guard let screen else { return }
        memory.set(value, on: screen)
    }

    func restore() {
        memory.restore()
    }

    /// Nil where there is no system slider, as in the simulator.
    private var slider: UISlider? { volumeView.subviews.compactMap { $0 as? UISlider }.first }

    var systemVolume: Double? {
        #if targetEnvironment(simulator)
        nil
        #else
        slider.map { Double($0.value) }
        #endif
    }

    func setSystemVolume(_ value: Double) {
        guard let slider else { return }
        slider.value = Float(value)
        slider.sendActions(for: .valueChanged)
    }
}

struct PlayerVolumeHost: UIViewRepresentable {
    let levels: PlayerDeviceLevels

    func makeUIView(context: Context) -> UIView {
        let view = UIView(frame: .zero)
        view.isUserInteractionEnabled = false
        view.addSubview(levels.volumeView)
        return view
    }

    func updateUIView(_ uiView: UIView, context: Context) {}
}

/// Turns the phone for the player and puts it back afterwards. `PlayerTurning`
/// says which way.
@MainActor
final class PlayerOrientation {
    static let shared = PlayerOrientation()
    /// Where the direction last picked with the turn button is kept.
    private static let directionKey = "player.turn"

    /// What the root view controller allows; nil leaves the app's own rule.
    private(set) var mask: UIInterfaceOrientationMask?
    var defaults = UserDefaults.standard
    private var turning = PlayerTurning(videoIsUpright: nil, remembered: nil, device: nil)
    private var before: UIInterfaceOrientation?
    private let turns = SingleObserver()
    private var release: Task<Void, Never>?

    private var isPhone: Bool { UIDevice.current.userInterfaceIdiom == .phone }

    private var scene: UIWindowScene? {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
    }

    private var remembered: PlayerDirection? {
        defaults.string(forKey: Self.directionKey).flatMap(PlayerDirection.init)
    }

    /// Lying flat or upside down says nothing.
    private static func direction(_ orientation: UIDeviceOrientation) -> PlayerDirection? {
        switch orientation {
        case .portrait: .upright
        case .landscapeLeft, .landscapeRight: .sideways
        default: nil
        }
    }

    func playerOpened(videoIsUpright: Bool?) {
        if PlayerPageState.argument("-veloxNoRotate") { return }
        guard isPhone, let scene else { return }
        release?.cancel()
        // Asked twice for one page: what was there before the first stays.
        if turns.isWatching {
            if let videoIsUpright { videoShape(isUpright: videoIsUpright) }
            return
        }
        before = scene.effectiveGeometry.interfaceOrientation
        UIDevice.current.beginGeneratingDeviceOrientationNotifications()
        turning = PlayerTurning(
            videoIsUpright: videoIsUpright, remembered: remembered,
            device: Self.direction(UIDevice.current.orientation))
        turns.start(UIDevice.orientationDidChangeNotification) { [weak self] in
            guard let self, let direction = Self.direction(UIDevice.current.orientation) else { return }
            self.turning.deviceTurned(direction)
            self.apply(turning: nil)
        }
        apply(turning: PlayerTurning.opening(videoIsUpright: videoIsUpright ?? false, remembered: remembered))
    }

    /// The turn button.
    func turn() {
        guard isPhone, before != nil, let scene else { return }
        let landscape = scene.effectiveGeometry.interfaceOrientation.isLandscape
        let direction = turning.press(shown: landscape ? .sideways : .upright)
        defaults.set(direction.rawValue, forKey: Self.directionKey)
        apply(turning: direction)
    }

    func videoShape(isUpright: Bool) {
        guard isPhone, before != nil,
              let direction = turning.videoShape(isUpright: isUpright, remembered: remembered) else { return }
        apply(turning: direction)
    }

    func setLocked(_ locked: Bool) {
        guard isPhone, before != nil else { return }
        turning.locked = locked
        apply(turning: nil)
    }

    func playerClosed() {
        guard isPhone, before != nil else { return }
        turns.stop()
        UIDevice.current.endGeneratingDeviceOrientationNotifications()
        mask = beforeMask
        update(turning: beforeMask)
        before = nil
        release = Task { [weak self] in
            try? await Task.sleep(for: .seconds(0.8))
            guard !Task.isCancelled, let self else { return }
            self.mask = nil
            self.update(turning: nil)
        }
    }

    private var beforeMask: UIInterfaceOrientationMask {
        switch before {
        case .landscapeLeft: .landscapeLeft
        case .landscapeRight: .landscapeRight
        default: .portrait
        }
    }

    private func apply(turning direction: PlayerDirection?) {
        switch turning.allowed {
        case .free: mask = .allButUpsideDown
        case .only(let only): mask = Self.mask(only)
        case .held:
            switch scene?.effectiveGeometry.interfaceOrientation {
            case .landscapeLeft: mask = .landscapeLeft
            case .landscapeRight: mask = .landscapeRight
            default: mask = .portrait
            }
        }
        update(turning: direction.map(Self.mask))
    }

    private static func mask(_ direction: PlayerDirection) -> UIInterfaceOrientationMask {
        direction == .upright ? .portrait : .landscape
    }

    private func update(turning: UIInterfaceOrientationMask?) {
        guard let scene else { return }
        for window in scene.windows {
            window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
        }
        if let turning {
            scene.requestGeometryUpdate(.iOS(interfaceOrientations: turning))
        }
    }
}
#else
/// Clicks and the scroll wheel over the picture, and the keys of the window.
struct PlayerMouseSurface: NSViewRepresentable {
    let click: @MainActor () -> Void
    /// Points scrolled: right and up are positive.
    let scroll: @MainActor (Double, Double) -> Void
    let key: @MainActor (PlayerKey) -> Void

    func makeNSView(context: Context) -> PlayerMouseView {
        let view = PlayerMouseView()
        update(view)
        return view
    }

    func updateNSView(_ view: PlayerMouseView, context: Context) {
        update(view)
    }

    private func update(_ view: PlayerMouseView) {
        view.click = click
        view.scroll = scroll
        view.key = key
    }
}

final class PlayerMouseView: NSView {
    var click: (@MainActor () -> Void)?
    var scroll: (@MainActor (Double, Double) -> Void)?
    var key: (@MainActor (PlayerKey) -> Void)?

    private var pendingClick: Task<Void, Never>?
    private var monitor: Any?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        guard window != nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            let taken = MainActor.assumeIsolated { self?.take(event) ?? false }
            return taken ? nil : event
        }
    }

    private func take(_ event: NSEvent) -> Bool {
        guard let window, event.window === window, window.attachedSheet == nil,
              event.modifierFlags.intersection([.command, .control, .option]).isEmpty else { return false }
        let key: PlayerKey
        switch event.keyCode {
        case 49: key = .space
        case 123: key = .left
        case 124: key = .right
        case 125: key = .down
        case 126: key = .up
        case 53: key = .escape
        default:
            guard let character = event.charactersIgnoringModifiers?.lowercased(),
                  ["m", "f", "s", "[", "]", "o", ",", ".", "l", "n", "i"].contains(character) else { return false }
            // Holding L would go round the loop again and again.
            if character == "l", event.isARepeat { return true }
            key = .character(character)
        }
        self.key?(key)
        return true
    }

    override func mouseUp(with event: NSEvent) {
        pendingClick?.cancel()
        if event.clickCount >= 2 {
            if event.clickCount == 2 { window?.toggleFullScreen(nil) }
            return
        }
        pendingClick = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(230))
            guard !Task.isCancelled else { return }
            self?.click?()
        }
    }

    override func scrollWheel(with event: NSEvent) {
        let unit = event.hasPreciseScrollingDeltas ? 1.0 : 10
        // The direction the fingers or the wheel moved, whatever the system's
        // scrolling direction is.
        let inverted = event.isDirectionInvertedFromDevice ? -1.0 : 1
        scroll?(-event.scrollingDeltaX * unit * inverted, event.scrollingDeltaY * unit * inverted)
    }
}
#endif
