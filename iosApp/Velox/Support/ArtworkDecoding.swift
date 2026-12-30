#if canImport(ImageIO)
import CoreGraphics
import Foundation
import ImageIO

nonisolated enum ArtworkDecoding {
    private static let queue = DispatchQueue(label: "velox.artwork.decode", qos: .userInitiated, attributes: .concurrent)

    /// The pipeline's decoder. It runs on its own queue, so that a slow decode
    /// does not hold a thread of the Swift concurrency pool.
    /// `probe` is for tests: it is called on the thread that decodes.
    static func decode(
        _ data: Data, width: Int, probe: (@Sendable () -> Void)? = nil
    ) async -> ArtworkDecoded<CGImage>? {
        await withCheckedContinuation { continuation in
            queue.async {
                probe?()
                let image = image(data, width: width)
                continuation.resume(returning: image.map { ArtworkDecoded(output: $0, cost: $0.bytesPerRow * $0.height) })
            }
        }
    }

    /// Decodes straight to `width` pixels, turned the right way up, without
    /// ever holding the full picture. Never larger than the original.
    static func image(_ data: Data, width: Int) -> CGImage? {
        let sourceOptions = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithData(data as CFData, sourceOptions),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let storedWidth = properties[kCGImagePropertyPixelWidth] as? Int,
              let storedHeight = properties[kCGImagePropertyPixelHeight] as? Int,
              storedWidth > 0, storedHeight > 0
        else { return nil }
        // Orientations 5 to 8 lie on their side.
        let sideways = (properties[kCGImagePropertyOrientation] as? Int ?? 1) >= 5
        let shownWidth = sideways ? storedHeight : storedWidth
        let longest = max(storedWidth, storedHeight)
        let scale = min(1, Double(width) / Double(shownWidth))
        let options = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: max(1, Int((Double(longest) * scale).rounded(.up))),
        ] as CFDictionary
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options) else { return nil }
        return drawable(image)
    }

    /// CMYK and other uncommon models would be converted while the screen is
    /// drawn, on the main thread. Convert them here, into a wide gamut.
    static func drawable(_ image: CGImage) -> CGImage? {
        let model = image.colorSpace?.model
        if model == .rgb || model == .monochrome { return image }
        let alpha: CGImageAlphaInfo = [.none, .noneSkipFirst, .noneSkipLast].contains(image.alphaInfo)
            ? .noneSkipFirst : .premultipliedFirst
        guard let space = CGColorSpace(name: CGColorSpace.displayP3),
              let context = CGContext(
                  data: nil, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: 0,
                  space: space, bitmapInfo: alpha.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        else { return nil }
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return context.makeImage()
    }
}
#endif
