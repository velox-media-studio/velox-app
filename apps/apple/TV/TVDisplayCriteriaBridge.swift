#if os(tvOS)
import AVFoundation
import CoreVideo
import UIKit

/// Updates Apple TV's `AVDisplayManager.preferredDisplayCriteria` so connected
/// displays switch refresh rate (e.g. 23.976 Hz) and HDR dynamic range
/// (HDR10 / HLG / Dolby Vision) when playback starts or stops.
@MainActor
public enum TVDisplayCriteriaBridge {
    public enum DynamicRange: Sendable {
        case sdr
        case hdr10
        case hlg
        case dolbyVision

        var videoDynamicRange: Int32 {
            switch self {
            case .sdr: return 0           // kCMVideoDynamicRange_SDR
            case .hdr10: return 2         // kCMVideoDynamicRange_HDR10
            case .hlg: return 3           // kCMVideoDynamicRange_HLG
            case .dolbyVision: return 4   // kCMVideoDynamicRange_DolbyVision
            }
        }
    }

    public static func apply(
        to window: UIWindow?,
        refreshRateHz: Float,
        dynamicRange: DynamicRange
    ) {
        guard let window else { return }
        let criteria = AVDisplayCriteria(
            refreshRate: refreshRateHz,
            videoDynamicRange: dynamicRange.videoDynamicRange
        )
        window.avDisplayManager.preferredDisplayCriteria = criteria
    }

    public static func reset(on window: UIWindow?) {
        window?.avDisplayManager.preferredDisplayCriteria = nil
    }
}
#endif
