import Foundation
@preconcurrency import VeloxCoreBindings

extension PlayerModel {
    /// Reads what is playing right now, off the main thread, and hands it back
    /// there with whether HDR passthrough is on. Nothing comes back without a
    /// session.
    public func readDetails(_ deliver: @escaping @MainActor (FfiPlaybackDetails, Bool) -> Void) {
        engine?.perform { session in
            let details = session.playbackDetails()
            let passthrough = session.state().picture.hdrPassthrough
            DispatchQueue.main.async {
                MainActor.assumeIsolated { deliver(details, passthrough) }
            }
        }
    }
}
