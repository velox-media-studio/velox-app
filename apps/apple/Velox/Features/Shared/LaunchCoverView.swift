import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// The system's launch screen drawn again by the app: the same mark, 128 points
/// square, in the middle of the whole window, on the same colour.
private struct LaunchCoverView: View {
    let showsSpinner: Bool
    /// The system's appearance, which the launch screen followed, whatever the
    /// app is set to.
    @State private var scheme = Self.systemScheme

    var body: some View {
        ZStack {
            Color("LaunchBackground")
            Image("LaunchMark")
            if showsSpinner {
                ProgressView()
                    .offset(y: 96)
            }
        }
        .ignoresSafeArea()
        .environment(\.colorScheme, scheme)
        .accessibilityHidden(true)
    }

    private static var systemScheme: ColorScheme {
        #if os(macOS)
        let dark = NSApplication.shared.effectiveAppearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
        #else
        let scene = UIApplication.shared.connectedScenes.first as? UIWindowScene
        let dark = scene?.screen.traitCollection.userInterfaceStyle == .dark
        #endif
        return dark ? .dark : .light
    }
}

/// Keeps the cover over a page until the model says there is something to show.
struct LaunchCoverModifier: ViewModifier {
    let model: AppModel
    let facts: LaunchCover.Facts

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .overlay {
                ZStack {
                    if model.launchCover.isUp {
                        LaunchCoverView(showsSpinner: model.launchCover.showsSpinner)
                            .transition(reduceMotion ? .opacity : .opacity.combined(with: .scale(scale: 1.08)))
                    }
                }
                .ignoresSafeArea()
                .animation(.easeOut(duration: 0.2), value: model.launchCover.isUp)
            }
            .onChange(of: facts, initial: true) { model.launchCover.update(facts) }
            .task {
                guard model.launchCover.isUp,
                      (try? await Task.sleep(for: LaunchCover.spinnerDelay)) != nil else { return }
                model.launchCover.elapsed(LaunchCover.spinnerDelay)
                guard (try? await Task.sleep(for: LaunchCover.limit - LaunchCover.spinnerDelay)) != nil else { return }
                model.launchCover.elapsed(LaunchCover.limit)
            }
    }
}
