#if canImport(ImageIO)
import CoreGraphics
import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers
@testable import Velox

/// Pictures made for the tests.
private nonisolated enum Fixture {
    static func context(
        _ width: Int, _ height: Int, space: CGColorSpace = CGColorSpaceCreateDeviceRGB(),
        info: UInt32 = CGImageAlphaInfo.premultipliedLast.rawValue
    ) -> CGContext {
        CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                  space: space, bitmapInfo: info)!
    }

    static func encode(_ image: CGImage, _ type: UTType, orientation: Int? = nil) -> Data {
        let data = NSMutableData()
        let destination = CGImageDestinationCreateWithData(data, type.identifier as CFString, 1, nil)!
        let properties = orientation.map { [kCGImagePropertyOrientation: $0] as CFDictionary }
        CGImageDestinationAddImage(destination, image, properties)
        CGImageDestinationFinalize(destination)
        return data as Data
    }

    static func solid(_ width: Int, _ height: Int, red: CGFloat = 0.4) -> Data {
        let context = context(width, height)
        context.setFillColor(red: red, green: 0.3, blue: 0.6, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return encode(context.makeImage()!, .jpeg)
    }

    /// Red, green, blue and alpha of one pixel, counted from the top left.
    static func pixel(_ image: CGImage, _ x: Int, _ y: Int) -> [Int] {
        let context = context(image.width, image.height)
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        let bytes = context.data!.assumingMemoryBound(to: UInt8.self)
        let offset = y * context.bytesPerRow + x * 4
        return (0..<4).map { Int(bytes[offset + $0]) }
    }
}

private nonisolated final class Tally: @unchecked Sendable {
    private let lock = NSLock()
    private var running = 0
    private(set) var peak = 0
    private(set) var onMain = false

    func enter() {
        lock.withLock {
            running += 1
            peak = max(peak, running)
            if Thread.isMainThread { onMain = true }
        }
    }

    func leave() { lock.withLock { running -= 1 } }
}

private nonisolated struct FileFetch: ArtworkFetch {
    let path: String
    func load() async throws -> String { path }
    func cancel() {}
}

private nonisolated struct FileSource: ArtworkSource {
    let path: String
    func request(imageId: UInt64, minWidthPx: UInt32) -> any ArtworkFetch { FileFetch(path: path) }
}

@Suite("Artwork decoding")
struct ArtworkDecodingTests {
    @Test(arguments: [160, 320, 640])
    func decodesAboutAsLargeAsAsked(width: Int) throws {
        for (w, h) in [(1000, 1500), (1920, 1080), (1001, 1499)] {
            let image = try #require(ArtworkDecoding.image(Fixture.solid(w, h), width: width))
            #expect(image.width >= width && image.width <= width * 2)
            #expect(abs(Double(image.width) / Double(image.height) - Double(w) / Double(h)) < 0.02)
        }
    }

    @Test func neverLargerThanTheOriginal() throws {
        let image = try #require(ArtworkDecoding.image(Fixture.solid(200, 300), width: 640))
        #expect(image.width == 200 && image.height == 300)
    }

    @Test func turnsThePictureTheRightWayUp() throws {
        // Stored lying down: red on the left of the file is the top on screen.
        let context = Fixture.context(600, 400)
        context.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 300, height: 400))
        context.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
        context.fill(CGRect(x: 300, y: 0, width: 300, height: 400))
        let data = Fixture.encode(context.makeImage()!, .jpeg, orientation: 6)
        let image = try #require(ArtworkDecoding.image(data, width: 200))
        #expect(image.width == 200 && image.height == 300)
        let top = Fixture.pixel(image, 100, 30)
        let bottom = Fixture.pixel(image, 100, 270)
        #expect(top[0] > 200 && top[2] < 60)
        #expect(bottom[2] > 200 && bottom[0] < 60)
    }

    @Test func keepsTransparency() throws {
        let context = Fixture.context(400, 200)
        context.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 200, height: 200))
        let data = Fixture.encode(context.makeImage()!, .png)
        let image = try #require(ArtworkDecoding.image(data, width: 160))
        #expect(Fixture.pixel(image, 30, 40)[3] == 255)
        #expect(Fixture.pixel(image, 130, 40)[3] == 0)
    }

    @Test func keepsAWideGamut() throws {
        let p3 = try #require(CGColorSpace(name: CGColorSpace.displayP3))
        let context = Fixture.context(400, 400, space: p3)
        context.setFillColor(CGColor(colorSpace: p3, components: [1, 0, 0, 1])!)
        context.fill(CGRect(x: 0, y: 0, width: 400, height: 400))
        let data = Fixture.encode(context.makeImage()!, .jpeg)
        let image = try #require(ArtworkDecoding.image(data, width: 160))
        #expect(image.colorSpace?.isWideGamutRGB == true)
    }

    @Test func turnsCMYKIntoRGB() throws {
        let context = Fixture.context(
            400, 600, space: CGColorSpaceCreateDeviceCMYK(), info: CGImageAlphaInfo.none.rawValue)
        context.setFillColor(CGColor(colorSpace: CGColorSpaceCreateDeviceCMYK(), components: [0, 1, 1, 0, 1])!)
        context.fill(CGRect(x: 0, y: 0, width: 400, height: 600))
        let data = Fixture.encode(context.makeImage()!, .jpeg)
        let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
        let stored = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
        #expect(stored.colorSpace?.model == .cmyk, "the fixture has to be CMYK")
        let image = try #require(ArtworkDecoding.image(data, width: 160))
        #expect(image.colorSpace?.model == .rgb)
        let pixel = Fixture.pixel(image, 80, 80)
        #expect(pixel[0] > 180 && pixel[1] < 100 && pixel[2] < 100)
    }

    // The system's thumbnails are already RGB for the files above, so the
    // redraw is checked with a picture handed to it directly.
    @Test func redrawsACMYKPictureInWideGamut() throws {
        let context = Fixture.context(
            40, 60, space: CGColorSpaceCreateDeviceCMYK(), info: CGImageAlphaInfo.none.rawValue)
        context.setFillColor(CGColor(colorSpace: CGColorSpaceCreateDeviceCMYK(), components: [0, 1, 1, 0, 1])!)
        context.fill(CGRect(x: 0, y: 0, width: 40, height: 60))
        let image = try #require(ArtworkDecoding.drawable(context.makeImage()!))
        #expect(image.colorSpace?.name == CGColorSpace.displayP3)
        #expect(image.width == 40 && image.height == 60)
    }

    @Test func damagedDataGivesNothing() {
        #expect(ArtworkDecoding.image(Data(), width: 160) == nil)
        #expect(ArtworkDecoding.image(Data("not a picture".utf8), width: 160) == nil)
        #expect(ArtworkDecoding.image(Fixture.solid(100, 100).prefix(20), width: 160) == nil)
    }

    @Test @MainActor func decodesOffTheMainThread() async throws {
        let tally = Tally()
        let decoded = await ArtworkDecoding.decode(Fixture.solid(1000, 1500), width: 320) {
            tally.enter()
            tally.leave()
        }
        let picture = try #require(decoded)
        #expect(!tally.onMain)
        #expect(picture.cost >= picture.output.width * picture.output.height * 4)
    }

    @Test @MainActor func twoHundredRequestsStayWithinTheLimits() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("artwork-\(UUID().uuidString).jpg")
        try Fixture.solid(1000, 1500).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let tally = Tally()
        let limit = 8 * 1024 * 1024
        let pipeline = ArtworkPipeline<CGImage>(source: FileSource(path: url.path), memoryLimit: limit) {
            await ArtworkDecoding.decode($0, width: $1) {
                tally.enter()
                Thread.sleep(forTimeInterval: 0.002)
                tally.leave()
            }
        }
        var ready = 0
        var highest = 0
        let tokens = (1...200).map { id in
            pipeline.watch(ArtworkRequest(imageId: UInt64(id), pixels: 320)) { state in
                if case .ready = state { ready += 1 }
                highest = max(highest, pipeline.memoryUsed)
            }
        }
        let deadline = Date().addingTimeInterval(120)
        while ready < 200, Date() < deadline {
            #expect(pipeline.runningDecodes <= 3)
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(ready == 200)
        #expect(tally.peak <= 3)
        #expect(!tally.onMain)
        #expect(highest > 0 && highest <= limit)
        #expect(pipeline.memoryUsed <= limit)
        tokens.forEach { $0.cancel() }
    }
}
#endif
