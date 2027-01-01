#if os(iOS)
import SwiftUI
import UIKit

/// Slides the tab bar down while the settings pushed over a tab are on screen,
/// and back up when they leave. The system's own ways either cannot animate it
/// downwards or do nothing under SwiftUI's tabs.
///
/// The bar is moved by the origin of its bounds, which setting its frame leaves
/// alone. It stays in the layout, so the settings pages reach past it
/// themselves.
///
/// A pop offers no transition coordinator here, so the bar does not follow a
/// swipe back: it comes up once the swipe has gone through.
@Observable
final class TabBarSlider {
    @ObservationIgnored private var away = false
    @ObservationIgnored private weak var tabs: UITabBarController?

    /// Slides asked for and not finished yet.
    @ObservationIgnored private var sliding = 0

    func move(away: Bool, tabs: UITabBarController?) {
        if let tabs { self.tabs = tabs }
        guard away != self.away, let bar = self.tabs?.tabBar else { return }
        self.away = away
        guard bar.window != nil else { return place(bar) }
        sliding += 1
        // A pushed page appears while animations are off; start after that.
        DispatchQueue.main.async {
            UIView.animate(withDuration: 0.35, delay: 0, options: [.curveEaseInOut, .beginFromCurrentState]) {
                self.place(bar)
            } completion: { _ in
                self.sliding -= 1
            }
        }
    }

    /// Puts the bar where it belongs, after the system has laid it out anew.
    func settle() {
        if away, sliding == 0, let bar = tabs?.tabBar { place(bar) }
    }

    private func place(_ bar: UITabBar) {
        let fades = UIAccessibility.isReduceMotionEnabled
        // Past the bottom edge, with room for what reaches above the bar.
        bar.bounds.origin.y = away && !fades ? -(bar.bounds.height + 40) : 0
        bar.alpha = away && fades ? 0 : 1
    }
}

/// Behind the first page of pushed settings: tells the slider when that page
/// comes and goes.
struct SettingsTabBar: UIViewControllerRepresentable {
    @Environment(TabBarSlider.self) private var slider: TabBarSlider?

    func makeUIViewController(context: Context) -> Probe { Probe() }

    func updateUIViewController(_ controller: Probe, context: Context) {
        controller.slider = slider
    }

    /// The settings can go without disappearing first, as when a window widens.
    static func dismantleUIViewController(_ controller: Probe, coordinator: ()) {
        controller.slider?.move(away: false, tabs: nil)
    }

    final class Probe: UIViewController {
        var slider: TabBarSlider?

        override func viewWillAppear(_ animated: Bool) {
            super.viewWillAppear(animated)
            slider?.move(away: true, tabs: tabBarController)
        }

        override func viewWillDisappear(_ animated: Bool) {
            super.viewWillDisappear(animated)
            // A page further into settings leaves this one below it, and the
            // bar stays away.
            var page: UIViewController = self
            while let parent = page.parent, !(parent is UINavigationController) { page = parent }
            let stack = page.parent as? UINavigationController
            guard page.isMovingFromParent || stack?.topViewController === page else { return }
            slider?.move(away: false, tabs: tabBarController)
        }

        override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            slider?.settle()
        }
    }
}
#endif
