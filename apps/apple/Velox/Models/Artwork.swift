import Foundation

// What the picture pipeline asks of the core, free of the generated bindings so
// that its scheduling can be tested on any platform.

/// Why a picture could not be had. The cases follow `FfiImageError`.
nonisolated enum ArtworkError: Error, Hashable, Sendable {
    case notAvailable, unreachable, broken, cancelled, closed, storage
}

/// Where pictures with a `.core` reference come from.
nonisolated protocol ArtworkSource: Sendable {
    /// Returns at once; nothing happens until `load` is called.
    func request(imageId: UInt64, minWidthPx: UInt32) -> any ArtworkFetch
}

nonisolated protocol ArtworkFetch: Sendable {
    /// The path of a file to read straight away: a cache cleanup may delete it.
    /// Throws `ArtworkError`.
    func load() async throws -> String
    /// Cancelling the Swift task does not stop the work, so this has to be called.
    func cancel()
}

/// One picture at one of a few widths, so that one image is not kept many times.
nonisolated struct ArtworkRequest: Hashable, Sendable {
    static let widths = [160, 240, 320, 480, 640, 960, 1280, 1920, 2560, 3840]

    let imageId: UInt64
    let width: Int

    init(imageId: UInt64, pixels: Double) {
        self.imageId = imageId
        width = Self.width(for: pixels)
    }

    static func width(for pixels: Double) -> Int {
        // Layout can be off a pixel boundary by a rounding error.
        widths.first { Double($0) >= pixels - 0.5 } ?? widths[widths.count - 1]
    }

    /// The pixels needed so that a picture of `aspect` (width over height)
    /// still fills a frame after it is scaled to cover it.
    static func pixels(frameWidth: Double, frameHeight: Double, aspect: Double, scale: Double) -> Double {
        max(frameWidth, frameHeight * aspect) * scale
    }
}
