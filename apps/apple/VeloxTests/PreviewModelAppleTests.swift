// What the model does with a picture from the core: decoded on arrival and
// dropped with the film. Needs no player.
import CoreGraphics
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers
@preconcurrency import VeloxCoreBindings
@testable import VeloxPlayer

@MainActor
@Suite("The picture the model shows")
struct PreviewModelAppleTests {
    private func jpeg(width: Int, height: Int) throws -> Data {
        let context = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let image = try #require(context.makeImage())
        let data = NSMutableData()
        let target = try #require(CGImageDestinationCreateWithData(
            data, UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(target, image, nil)
        #expect(CGImageDestinationFinalize(target))
        return data as Data
    }

    private func deliver(_ data: Data, openId: UInt64, to preview: PlayerPreview) async {
        await withCheckedContinuation { done in
            let proxy = PreviewListenerProxy(
                mailbox: preview.mailbox, arrived: { done.resume() }, none: { _ in })
            DispatchQueue.global().async {
                proxy.onPicture(picture: FfiPreviewPicture(
                    openId: openId, forMs: 0, timeMs: 1_234, jpeg: data, width: 32, height: 18))
            }
        }
    }

    @Test func aPictureIsDecodedShownAndDroppedWithItsFilm() async throws {
        let preview = PlayerPreview()
        preview.follow(.init(openId: 3, itemKey: "a"))
        try await deliver(jpeg(width: 32, height: 18), openId: 3, to: preview)
        preview.arrived()
        #expect(preview.picture?.width == 32)
        #expect(preview.frame?.timeMs == 1_234)
        preview.follow(.init(openId: 3, itemKey: "b"))
        #expect(preview.picture == nil)
    }

    @Test func nothingIsMadeOfBrokenBytes() {
        #expect(PreviewListenerProxy.decode(Data([1, 2, 3])) == nil)
    }
}
