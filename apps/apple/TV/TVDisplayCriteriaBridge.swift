#if os(tvOS)
import AVFoundation
import AVKit
import CoreMedia
import CoreVideo
import UIKit

/// Updates Apple TV's `AVDisplayManager.preferredDisplayCriteria` so connected
/// displays switch refresh rate (e.g. 23.976 Hz) and HDR dynamic range
/// (HDR10 / HLG / Dolby Vision) when playback starts or stops.
@MainActor
public enum TVDisplayCriteriaBridge {
    public enum DynamicRange: Sendable, Equatable {
        case sdr
        case hdr10
        case hlg
        case dolbyVision
    }

    public static func apply(
        to window: UIWindow?,
        refreshRateHz: Float,
        dynamicRange: DynamicRange
    ) {
        guard let window,
              let formatDescription = makeFormatDescription(for: dynamicRange)
        else {
            return
        }
        let criteria = AVDisplayCriteria(
            refreshRate: refreshRateHz,
            formatDescription: formatDescription
        )
        window.avDisplayManager.preferredDisplayCriteria = criteria
    }

    public static func reset(on window: UIWindow?) {
        window?.avDisplayManager.preferredDisplayCriteria = nil
    }

    private static func makeFormatDescription(
        for dynamicRange: DynamicRange
    ) -> CMFormatDescription? {
        let codecType: CMVideoCodecType
        let extensions: [CFString: Any]

        switch dynamicRange {
        case .sdr:
            codecType = kCMVideoCodecType_HEVC
            extensions = [
                kCMFormatDescriptionExtension_ColorPrimaries: kCMFormatDescriptionColorPrimaries_ITU_R_709_2,
                kCMFormatDescriptionExtension_TransferFunction: kCMFormatDescriptionTransferFunction_ITU_R_709_2,
                kCMFormatDescriptionExtension_YCbCrMatrix: kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2,
            ]
        case .hdr10:
            codecType = kCMVideoCodecType_HEVC
            extensions = [
                kCMFormatDescriptionExtension_ColorPrimaries: kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                kCMFormatDescriptionExtension_TransferFunction: kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
                kCMFormatDescriptionExtension_YCbCrMatrix: kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
            ]
        case .hlg:
            codecType = kCMVideoCodecType_HEVC
            extensions = [
                kCMFormatDescriptionExtension_ColorPrimaries: kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                kCMFormatDescriptionExtension_TransferFunction: kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG,
                kCMFormatDescriptionExtension_YCbCrMatrix: kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
            ]
        case .dolbyVision:
            codecType = kCMVideoCodecType_DolbyVisionHEVC
            extensions = [
                kCMFormatDescriptionExtension_ColorPrimaries: kCMFormatDescriptionColorPrimaries_ITU_R_2020,
                kCMFormatDescriptionExtension_TransferFunction: kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ,
                kCMFormatDescriptionExtension_YCbCrMatrix: kCMFormatDescriptionYCbCrMatrix_ITU_R_2020,
            ]
        }

        var description: CMVideoFormatDescription?
        let status = CMVideoFormatDescriptionCreate(
            allocator: kCFAllocatorDefault,
            codecType: codecType,
            width: 3840,
            height: 2160,
            extensions: extensions as CFDictionary,
            formatDescriptionOut: &description
        )
        return status == noErr ? description : nil
    }
}
#endif
