// What the pages work out from a picture's pixels. All of it is meant to run
// off the main thread.
#if canImport(CoreGraphics) && canImport(CoreImage)
import CoreGraphics
import CoreImage
import Foundation

nonisolated struct AmbientTone: Sendable, Equatable {
    let darkQuantile: Double
    let lightQuantile: Double
    let darkOpacity: Double
    let lightOpacity: Double
}

nonisolated enum AmbientToneCalculator {
    static let darkBackgroundRGB = (r: 0x0A / 255.0, g: 0x0A / 255.0, b: 0x0C / 255.0)
    static let lightBackgroundRGB = (r: 0xF5 / 255.0, g: 0xF3 / 255.0, b: 0xEF / 255.0)
    static let darkBackgroundLuminance = relativeLuminance(r: darkBackgroundRGB.r, g: darkBackgroundRGB.g, b: darkBackgroundRGB.b)
    static let lightBackgroundLuminance = relativeLuminance(r: lightBackgroundRGB.r, g: lightBackgroundRGB.g, b: lightBackgroundRGB.b)
    static let darkLimit = 0.045
    static let lightLimit = 0.70
    static let maxDarkOpacity = 0.5
    static let maxLightOpacity = 0.3
    static let saturationBoost = 1.7

    static func linear(_ channel: Double) -> Double {
        channel <= 0.04045 ? channel / 12.92 : pow((channel + 0.055) / 1.055, 2.4)
    }

    static func relativeLuminance(r: Int, g: Int, b: Int) -> Double {
        relativeLuminance(r: Double(r) / 255, g: Double(g) / 255, b: Double(b) / 255)
    }

    static func relativeLuminance(r: Double, g: Double, b: Double) -> Double {
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    private static func saturated(_ pixel: (r: Double, g: Double, b: Double)) -> (r: Double, g: Double, b: Double) {
        let l = 0.2126 * pixel.r + 0.7152 * pixel.g + 0.0722 * pixel.b
        func adjust(_ c: Double) -> Double {
            min(1, max(0, l + saturationBoost * (c - l)))
        }
        return (adjust(pixel.r), adjust(pixel.g), adjust(pixel.b))
    }

    private static func quantileLuminance(pixels: [(r: Double, g: Double, b: Double)], background: (r: Double, g: Double, b: Double), opacity: Double, dark: Bool) -> Double {
        var luminances: [Double] = []
        luminances.reserveCapacity(pixels.count)
        for pixel in pixels {
            let p = saturated(pixel)
            let r = background.r * (1 - opacity) + p.r * opacity
            let g = background.g * (1 - opacity) + p.g * opacity
            let b = background.b * (1 - opacity) + p.b * opacity
            luminances.append(relativeLuminance(r: r, g: g, b: b))
        }
        luminances.sort()
        let index = dark ? Int(Double(luminances.count - 1) * 0.95) : Int(Double(luminances.count - 1) * 0.05)
        return luminances[min(luminances.count - 1, max(0, index))]
    }

    private static func maxOpacity(pixels: [(r: Double, g: Double, b: Double)], dark: Bool) -> Double {
        let cap = dark ? maxDarkOpacity : maxLightOpacity
        let background = dark ? darkBackgroundRGB : lightBackgroundRGB
        func acceptable(_ opacity: Double) -> Bool {
            let q = quantileLuminance(pixels: pixels, background: background, opacity: opacity, dark: dark)
            return dark ? q <= darkLimit : q >= lightLimit
        }
        if acceptable(cap) { return cap }
        var low = 0.0
        var high = cap
        for _ in 0..<18 {
            let mid = (low + high) / 2
            if acceptable(mid) { low = mid } else { high = mid }
        }
        return low
    }

    static func analyze(cgImage: CGImage) -> AmbientTone? {
        let sampleW = 48
        let sampleH = 32
        var buffer = [UInt8](repeating: 0, count: sampleW * sampleH * 4)
        guard let context = CGContext(
            data: &buffer,
            width: sampleW,
            height: sampleH,
            bitsPerComponent: 8,
            bytesPerRow: sampleW * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.interpolationQuality = .low
        context.draw(cgImage, in: CGRect(x: 0, y: 0, width: sampleW, height: sampleH))
        var pixels: [(r: Double, g: Double, b: Double)] = []
        pixels.reserveCapacity(sampleW * sampleH)
        var index = 0
        while index + 3 < buffer.count {
            let a = Double(buffer[index + 3]) / 255
            if a > 0.01 {
                let r = min(1, Double(buffer[index]) / 255 / a)
                let g = min(1, Double(buffer[index + 1]) / 255 / a)
                let b = min(1, Double(buffer[index + 2]) / 255 / a)
                pixels.append((r, g, b))
            }
            index += 4
        }
        guard !pixels.isEmpty else { return nil }
        let darkOpacity = maxOpacity(pixels: pixels, dark: true)
        let lightOpacity = maxOpacity(pixels: pixels, dark: false)
        let darkQuantile = quantileLuminance(pixels: pixels, background: darkBackgroundRGB, opacity: darkOpacity, dark: true)
        let lightQuantile = quantileLuminance(pixels: pixels, background: lightBackgroundRGB, opacity: lightOpacity, dark: false)
        return AmbientTone(darkQuantile: darkQuantile, lightQuantile: lightQuantile, darkOpacity: darkOpacity, lightOpacity: lightOpacity)
    }
}

/// The blurred picture behind a page and how strongly it may show.
nonisolated struct AmbientArt: Sendable {
    let image: CGImage
    let tone: AmbientTone

    private static let context = CIContext(options: [.useSoftwareRenderer: false])

    static func make(from source: CGImage) -> AmbientArt? {
        var ciImage = CIImage(cgImage: source)
        let targetWidth: CGFloat = 48
        let scale = targetWidth / max(ciImage.extent.width, 1)
        ciImage = ciImage.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let blurred = ciImage.applyingGaussianBlur(sigma: 6)
        guard let output = context.createCGImage(blurred, from: ciImage.extent),
              let tone = AmbientToneCalculator.analyze(cgImage: output) else { return nil }
        return AmbientArt(image: output, tone: tone)
    }
}

nonisolated struct TitleLogoAnalysis: Sendable {
    let averageRed: Double
    let averageGreen: Double
    let averageBlue: Double
    let averageSaturation: Double
    let luminance: Double

    var isMonochrome: Bool { averageSaturation < 0.20 }

    func contrastAgainstBackground(isLight: Bool) -> Double {
        let bg = isLight ? AmbientToneCalculator.lightBackgroundLuminance : AmbientToneCalculator.darkBackgroundLuminance
        return (max(bg, luminance) + 0.05) / (min(bg, luminance) + 0.05)
    }

    static func make(from image: CGImage) -> TitleLogoAnalysis? {
        let width = 96
        let height = max(1, Int(Double(width) * Double(image.height) / Double(max(image.width, 1))))
        var buffer = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(
            data: &buffer,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        var totalWeight = 0.0
        var rSum = 0.0, gSum = 0.0, bSum = 0.0, satSum = 0.0
        var index = 0
        while index + 3 < buffer.count {
            let a = Double(buffer[index + 3]) / 255
            if a > 0.08 {
                let r = min(1, Double(buffer[index]) / 255 / a)
                let g = min(1, Double(buffer[index + 1]) / 255 / a)
                let b = min(1, Double(buffer[index + 2]) / 255 / a)
                let maxC = max(r, g, b)
                let minC = min(r, g, b)
                let saturation = maxC <= 0 ? 0 : (maxC - minC) / maxC
                rSum += r * a
                gSum += g * a
                bSum += b * a
                satSum += saturation * a
                totalWeight += a
            }
            index += 4
        }
        guard totalWeight > 0 else { return nil }
        let r = rSum / totalWeight
        let g = gSum / totalWeight
        let b = bSum / totalWeight
        return TitleLogoAnalysis(
            averageRed: r,
            averageGreen: g,
            averageBlue: b,
            averageSaturation: satSum / totalWeight,
            luminance: AmbientToneCalculator.relativeLuminance(r: r, g: g, b: b)
        )
    }
}

nonisolated struct RGBColor: Sendable {
    let r: Double
    let g: Double
    let b: Double

    /// The average colour of the top rows, where the status bar and the back
    /// button sit.
    static func topStrip(of image: CGImage, fraction: Double = 0.15) -> RGBColor? {
        let width = 64
        let height = max(1, Int(Double(width) * Double(image.height) / Double(max(image.width, 1))))
        var buffer = [UInt8](repeating: 0, count: width * height * 4)
        guard let context = CGContext(
            data: &buffer,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        let sampleRows = max(1, Int(Double(height) * fraction))
        var sumR = 0.0, sumG = 0.0, sumB = 0.0, weight = 0.0
        for y in 0..<sampleRows {
            for x in 0..<width {
                let index = (y * width + x) * 4
                let a = Double(buffer[index + 3]) / 255
                guard a > 0.01 else { continue }
                sumR += Double(buffer[index]) / 255
                sumG += Double(buffer[index + 1]) / 255
                sumB += Double(buffer[index + 2]) / 255
                weight += 1
            }
        }
        guard weight > 0 else { return nil }
        return RGBColor(r: sumR / weight, g: sumG / weight, b: sumB / weight)
    }
}

/// Contrast rules for what is drawn over the top of a picture.
nonisolated enum TopStripRules {
    static let whiteText = RGBColor(r: 0xF3 / 255.0, g: 0xF1 / 255.0, b: 0xEC / 255.0)
    static let darkText = RGBColor(r: 0x1A / 255.0, g: 0x19 / 255.0, b: 0x1C / 255.0)
    static let scrimBlack = RGBColor(r: 10 / 255.0, g: 10 / 255.0, b: 12 / 255.0)

    static func luminance(_ rgb: RGBColor) -> Double {
        AmbientToneCalculator.relativeLuminance(r: rgb.r, g: rgb.g, b: rgb.b)
    }

    static func contrast(_ a: Double, _ b: Double) -> Double {
        (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    static func averageScrimAlpha(maxAlpha: Double, gradientHeight: CGFloat, stripHeight: CGFloat) -> Double {
        guard gradientHeight > 0, stripHeight > 0 else { return 0 }
        let steps = 16
        var sum = 0.0
        for index in 0..<steps {
            let y = stripHeight * (Double(index) + 0.5) / Double(steps)
            let t = min(1, max(0, y / Double(gradientHeight)))
            sum += maxAlpha * (1 - t)
        }
        return sum / Double(steps)
    }

    /// Whether white text reads better than dark text over the strip once
    /// the scrim is on it.
    static func prefersWhiteText(over rgb: RGBColor, scrimAlpha alpha: Double) -> Bool {
        let blended = RGBColor(
            r: rgb.r * (1 - alpha) + scrimBlack.r * alpha,
            g: rgb.g * (1 - alpha) + scrimBlack.g * alpha,
            b: rgb.b * (1 - alpha) + scrimBlack.b * alpha
        )
        let l = luminance(blended)
        return contrast(luminance(whiteText), l) >= contrast(l, luminance(darkText))
    }

    /// The least black scrim that gives white text 3:1 over the strip.
    static func whiteScrimOpacity(over rgb: RGBColor, maxOpacity: Double = 0.6) -> Double {
        let whiteL = luminance(whiteText)
        let target = 3.0
        func ok(_ alpha: Double) -> Bool {
            let factor = 1 - alpha
            let l = luminance(RGBColor(r: rgb.r * factor, g: rgb.g * factor, b: rgb.b * factor))
            return contrast(whiteL, l) >= target
        }
        if ok(0) { return 0 }
        var low = 0.0
        var high = maxOpacity
        if !ok(high) { return high }
        for _ in 0..<18 {
            let mid = (low + high) / 2
            if ok(mid) { high = mid } else { low = mid }
        }
        return high
    }
}
#endif
