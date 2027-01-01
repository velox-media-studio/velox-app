import SwiftUI
import VeloxPlayer
#if os(iOS)
import UIKit
#endif

/// What the player page does about the system: keeps the screen on while a film
/// runs, says why it cannot play, and shows the controls on coming back.
struct PlayerSystemEvents: ViewModifier {
    let model: PlayerModel
    let page: PlayerPageState
    let cannotPlay: String
    @State private var awake = DisplayAwake()

    func body(content: Content) -> some View {
        content
            .onChange(of: model.keepsDisplayAwake, initial: true) { _, on in awake.set(on) }
            .onDisappear { awake.set(false) }
            .onChange(of: model.cannotPlayCount) { _, _ in page.say(cannotPlay, kind: .problem) }
            .onChange(of: model.returnCount) { _, _ in
                if page.locked { page.revealUnlock() } else { page.show() }
            }
    }
}

/// One page's wish to keep the screen on. The screen may sleep once no page
/// wishes it, so a page that leaves late takes nothing from the next one.
@MainActor
final class DisplayAwake {
    private static var wishing: Set<ObjectIdentifier> = []
    #if os(macOS)
    private static var activity: NSObjectProtocol?
    #endif

    static var isHeld: Bool { !wishing.isEmpty }

    func set(_ on: Bool) {
        if on {
            Self.wishing.insert(ObjectIdentifier(self))
        } else {
            Self.wishing.remove(ObjectIdentifier(self))
        }
        Self.apply()
    }

    private static func apply() {
        #if os(iOS)
        UIApplication.shared.isIdleTimerDisabled = isHeld
        #else
        if isHeld, activity == nil {
            activity = ProcessInfo.processInfo.beginActivity(
                options: .idleDisplaySleepDisabled, reason: "Playing a video")
        } else if !isHeld, let held = activity {
            ProcessInfo.processInfo.endActivity(held)
            activity = nil
        }
        #endif
    }
}
