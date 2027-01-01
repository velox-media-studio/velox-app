import Foundation
import CoreGraphics
import Testing
@testable import Velox

@Suite("Ambient tone")
struct AmbientToneTests {
    private func image(red: UInt8, green: UInt8, blue: UInt8) -> CGImage {
        let width = 8
        let height = 8
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        for index in stride(from: 0, to: bytes.count, by: 4) {
            bytes[index] = red
            bytes[index + 1] = green
            bytes[index + 2] = blue
            bytes[index + 3] = 255
        }
        let context = CGContext(
            data: &bytes,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )!
        return context.makeImage()!
    }

    @Test func brightImageReducesDarkOpacity() throws {
        let tone = try #require(AmbientToneCalculator.analyze(cgImage: image(red: 245, green: 245, blue: 240)))
        #expect(tone.darkOpacity <= AmbientToneCalculator.maxDarkOpacity)
        #expect(tone.darkOpacity < 0.25)
        #expect(tone.lightOpacity == AmbientToneCalculator.maxLightOpacity)
        #expect(tone.darkQuantile <= AmbientToneCalculator.darkLimit)
    }

    @Test func darkImageReducesLightOpacity() throws {
        let tone = try #require(AmbientToneCalculator.analyze(cgImage: image(red: 20, green: 20, blue: 24)))
        #expect(tone.lightOpacity <= AmbientToneCalculator.maxLightOpacity)
        #expect(tone.lightOpacity < 0.25)
        #expect(tone.darkOpacity == AmbientToneCalculator.maxDarkOpacity)
        #expect(tone.lightQuantile >= AmbientToneCalculator.lightLimit)
    }
}
