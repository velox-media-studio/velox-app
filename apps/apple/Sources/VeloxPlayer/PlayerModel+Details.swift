import Foundation
#if os(iOS)
import UIKit
#else
import AppKit
#endif
@preconcurrency import VeloxCoreBindings

/// One reading of what is playing.
public struct PlayerReading: Sendable {
    public let details: FfiPlaybackDetails
    public let hdrPassthrough: Bool
    /// The channels handed to the sound output.
    public let outputChannels: UInt32?
}

extension PlayerModel {
    /// Asks the screen the player's window is on whether it can show HDR.
    public var screenShowsHdr: Bool {
        #if os(iOS)
        (layerHost.ownerView?.window?.screen.potentialEDRHeadroom ?? 1) > 1
        #else
        (layerHost.ownerView?.window?.screen?.maximumPotentialExtendedDynamicRangeColorComponentValue ?? 1) > 1
        #endif
    }

    /// Reads what is playing right now, off the main thread, and hands it back
    /// there. Nothing comes back without a session.
    public func readDetails(_ deliver: @escaping @MainActor (PlayerReading) -> Void) {
        engine?.perform { session in
            let reading = PlayerReading(
                details: session.playbackDetails(),
                hdrPassthrough: session.state().picture.hdrPassthrough,
                outputChannels: (try? session.getPropertyString(name: "audio-out-params/channel-count"))
                    .flatMap(UInt32.init))
            DispatchQueue.main.async {
                MainActor.assumeIsolated { deliver(reading) }
            }
        }
    }

    /// The bytes read from the source so far.
    /// `deliver` is always called, with nothing when there is no session to ask.
    public func readSourceBytes(_ deliver: @escaping @MainActor (UInt64?) -> Void) {
        guard let engine else { return deliver(nil) }
        engine.askSourceBytes { bytes in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { deliver(bytes) }
            }
        }
    }
}
