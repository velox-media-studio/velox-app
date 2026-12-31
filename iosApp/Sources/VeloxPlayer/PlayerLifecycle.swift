import Foundation

/// What happens around the app that a player session has to hear about.
nonisolated public enum PlayerLifecycleEvent: Sendable, Equatable {
    case background
    case foreground
    case networkChanged

    func send(to session: some PlayerLifecycleTarget) {
        switch self {
        // Both fail only once the session is closed, when nothing is left to do.
        case .background: try? session.onBackground()
        case .foreground: try? session.onForeground()
        case .networkChanged: session.onNetworkChanged()
        }
    }
}

nonisolated protocol PlayerLifecycleTarget {
    func onBackground() throws
    func onForeground() throws
    func onNetworkChanged()
}
