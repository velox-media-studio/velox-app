import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
import CoreImage

private struct VeloxAppearanceKey: EnvironmentKey {
    static let defaultValue: ColorScheme? = nil
}

extension EnvironmentValues {
    var veloxAppearance: ColorScheme? {
        get { self[VeloxAppearanceKey.self] }
        set { self[VeloxAppearanceKey.self] = newValue }
    }
}

struct ArtworkView: View {
    let assetName: String?
    let palette: VeloxPalette

    var body: some View {
        Color.clear
            .overlay {
                if let assetName {
                    Image(assetName)
                        .resizable()
                        .scaledToFill()
                } else {
                    Rectangle()
                        .fill(VeloxDesign.artworkFallbackGradient(for: palette))
                }
            }
            .clipped()
            .accessibilityHidden(true)
    }
}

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

struct AmbientArt: Sendable {
    let image: CGImage
    let tone: AmbientTone
}

@MainActor
enum AmbientArtCache {
    private static var cache: [String: AmbientArt] = [:]
    private static var order: [String] = []
    private static let maxEntries = 24
    private static let context = CIContext(options: [.useSoftwareRenderer: false])

    static func cached(named name: String) -> AmbientArt? {
        guard let art = cache[name] else { return nil }
        if let index = order.firstIndex(of: name) {
            order.remove(at: index)
            order.append(name)
        }
        return art
    }

    static func storageCount() -> Int { cache.count }

    private static func store(_ art: AmbientArt, for name: String) {
        cache[name] = art
        if let index = order.firstIndex(of: name) {
            order.remove(at: index)
        }
        order.append(name)
        while order.count > maxEntries {
            let evicted = order.removeFirst()
            cache.removeValue(forKey: evicted)
        }
    }

    private static func sourceImage(named name: String) -> CGImage? {
        #if os(iOS)
        return UIImage(named: name)?.cgImage
        #elseif os(macOS)
        guard let nsImage = NSImage(named: name),
              let source = nsImage.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        return source
        #endif
    }

    static func loadAsync(named name: String) async -> AmbientArt? {
        if let cached = cached(named: name) { return cached }
        guard let source = sourceImage(named: name) else { return nil }
        let context = self.context
        let art = await Task.detached(priority: .userInitiated) { () -> AmbientArt? in
            var ciImage = CIImage(cgImage: source)
            let targetWidth: CGFloat = 48
            let scale = targetWidth / max(ciImage.extent.width, 1)
            ciImage = ciImage.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
            let blurred = ciImage.applyingGaussianBlur(sigma: 6)
            guard let output = context.createCGImage(blurred, from: ciImage.extent),
                  let tone = AmbientToneCalculator.analyze(cgImage: output) else { return nil }
            return AmbientArt(image: output, tone: tone)
        }.value
        if let art {
            store(art, for: name)
        }
        return art
    }
}

struct AmbientBackdrop: View {
    let assetName: String?
    /// How much of the usual colour comes through.
    var strength: Double = 1
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride
    @State private var art: AmbientArt?
    @State private var visible = false

    var body: some View {
        GeometryReader { proxy in
            if let art {
                Image(decorative: art.image, scale: 1)
                    .resizable()
                    .scaledToFill()
                    .frame(width: proxy.size.width + VeloxMetrics.ambientOverscan * 2,
                           height: proxy.size.height + VeloxMetrics.ambientOverscan * 2)
                    .position(x: proxy.size.width / 2, y: proxy.size.height / 2)
                    .saturation(1.7)
                    .opacity(((appearanceOverride ?? systemColorScheme) == .dark ? art.tone.darkOpacity : art.tone.lightOpacity) * strength * (visible ? 1 : 0))
                    .clipped()
            }
        }
        .ignoresSafeArea()
        .allowsHitTesting(false)
        .task(id: assetName) {
            visible = false
            art = nil
            guard let assetName else { return }
            if let cached = AmbientArtCache.cached(named: assetName) {
                art = cached
                withAnimation(.easeOut(duration: 0.25)) { visible = true }
                return
            }
            let loaded = await AmbientArtCache.loadAsync(named: assetName)
            guard !Task.isCancelled else { return }
            art = loaded
            withAnimation(.easeOut(duration: 0.35)) { visible = loaded != nil }
        }
    }
}

struct OfflineNote: View {
    let text: String
    let palette: VeloxPalette

    var body: some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: "icloud")
                .font(.system(size: 17, weight: .regular))
                .foregroundStyle(palette.secondaryText)
                .accessibilityHidden(true)
            Text(verbatim: text)
                .veloxFont(.meta)
                .foregroundStyle(palette.secondaryText)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("offlineNote")
    }
}

struct ToastBannerModifier: ViewModifier {
    @Binding var message: String?
    let palette: VeloxPalette

    func body(content: Content) -> some View {
        content
            .overlay(alignment: .bottom) {
                if let message {
                    Text(verbatim: message)
                        .veloxFont(.captionStrong)
                        .foregroundStyle(Color(hex: 0xF3F1EC))
                        .padding(.horizontal, 18)
                        .padding(.vertical, 10)
                        .background(Color(hex: 0x18181C).opacity(0.92), in: .veloxCapsule)
                        .padding(.bottom, 96)
                        .transition(.opacity)
                        .accessibilityIdentifier("toast")
                }
            }
            .onChange(of: message) { _, newValue in
                guard let newValue else { return }
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(1900))
                    if message == newValue {
                        withAnimation(VeloxMotion.quick) { message = nil }
                    }
                }
            }
    }
}

extension View {
    func veloxToast(message: Binding<String?>, palette: VeloxPalette) -> some View {
        modifier(ToastBannerModifier(message: message, palette: palette))
    }
}

struct FlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        var maxX: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > maxWidth + 1 {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            x += size.width + spacing
            maxX = max(maxX, x - spacing)
            rowHeight = max(rowHeight, size.height)
        }
        return CGSize(width: maxX, height: y + rowHeight)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let maxWidth = bounds.width
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > maxWidth + 1 {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            subview.place(at: CGPoint(x: bounds.minX + x, y: bounds.minY + y), proposal: ProposedViewSize(size))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
    }
}

struct MetaLine: View {
    let parts: [String]
    let palette: VeloxPalette
    var accessibilityIdentifier: String = "metaLine"

    var body: some View {
        FlowLayout(spacing: 4) {
            ForEach(Array(parts.enumerated()), id: \.offset) { index, part in
                Text(verbatim: index == parts.count - 1 ? part : "\(part) ·")
                    .veloxFont(.meta)
                    .foregroundStyle(palette.secondaryText)
                    .fixedSize(horizontal: true, vertical: false)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: parts.joined(separator: " · ")))
        .accessibilityIdentifier(accessibilityIdentifier)
    }
}

enum TitleStyle {
    case phoneHero
    case padHero
    case poster

    var font: VeloxFontSpec {
        switch self {
        case .phoneHero: .displayPhone
        case .padHero: .displayPad
        case .poster: .posterTitle
        }
    }

    var logoMaxHeight: CGFloat {
        switch self {
        case .phoneHero: 88
        case .padHero: 100
        case .poster: 44
        }
    }

    var logoMaxWidth: CGFloat {
        switch self {
        case .phoneHero: 282
        case .padHero: 432
        case .poster: 100
        }
    }
}

nonisolated struct TitleLogoAnalysis: Sendable {
    let averageRed: Double
    let averageGreen: Double
    let averageBlue: Double
    let averageSaturation: Double
    let luminance: Double

    var isMonochrome: Bool { averageSaturation < 0.20 }
}

@MainActor
enum TitleLogoAnalyzer {
    private static var cache: [String: TitleLogoAnalysis] = [:]

    static func analysis(named name: String) -> TitleLogoAnalysis? {
        if let cached = cache[name] { return cached }
        #if os(iOS)
        guard let image = UIImage(named: name)?.cgImage else { return nil }
        #elseif os(macOS)
        guard let nsImage = NSImage(named: name),
              let image = nsImage.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        #endif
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
        let result = TitleLogoAnalysis(
            averageRed: r,
            averageGreen: g,
            averageBlue: b,
            averageSaturation: satSum / totalWeight,
            luminance: AmbientToneCalculator.relativeLuminance(r: r, g: g, b: b)
        )
        cache[name] = result
        return result
    }

    static func contrastAgainstBackground(_ logo: TitleLogoAnalysis, isLight: Bool) -> Double {
        let bg = isLight ? AmbientToneCalculator.lightBackgroundLuminance : AmbientToneCalculator.darkBackgroundLuminance
        return (max(bg, logo.luminance) + 0.05) / (min(bg, logo.luminance) + 0.05)
    }
}

struct TitleLockup: View {
    let title: String
    let originalTitle: String?
    let titleLogoImage: String?
    let palette: VeloxPalette
    let style: TitleStyle
    let shadow: Bool
    var accessibilityIdentifier: String = "detailTitle"
    var availableWidth: CGFloat? = nil
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .largeTitle) private var typeScale: CGFloat = 1
    @ScaledMetric(relativeTo: .body) private var bodyReference: CGFloat = 15

    private var displayTitle: String {
        if locale.identifier.lowercased().hasPrefix("en"), let originalTitle, !originalTitle.isEmpty {
            return originalTitle
        }
        return title
    }

    private var clampedScale: CGFloat {
        min(1.2, max(1, typeScale))
    }

    private var logoMaxWidth: CGFloat {
        if let availableWidth, availableWidth > 0 {
            return availableWidth * 0.8
        }
        return style.logoMaxWidth
    }

    @ViewBuilder
    private var logoContent: some View {
        let analysis = titleLogoImage.flatMap { TitleLogoAnalyzer.analysis(named: $0) }
        let lowContrast = analysis.map { TitleLogoAnalyzer.contrastAgainstBackground($0, isLight: palette.isLight) < 3.0 } ?? false
        if let titleLogoImage, !(lowContrast && analysis?.isMonochrome == false) {
            let tint = lowContrast && analysis?.isMonochrome == true ? palette.text : nil
            logoImage(named: titleLogoImage, tint: tint)
        } else {
            textTitle
        }
    }

    @ViewBuilder
    private func logoImage(named name: String, tint: Color?) -> some View {
        if let tint {
            Image(name)
                .resizable()
                .renderingMode(.template)
                .scaledToFit()
                .foregroundStyle(tint)
                .frame(maxWidth: logoMaxWidth, maxHeight: style.logoMaxHeight, alignment: .leading)
                .accessibilityLabel(Text(verbatim: displayTitle))
                .accessibilityIdentifier(accessibilityIdentifier)
        } else {
            Image(name)
                .resizable()
                .scaledToFit()
                .frame(maxWidth: logoMaxWidth, maxHeight: style.logoMaxHeight, alignment: .leading)
                .accessibilityLabel(Text(verbatim: displayTitle))
                .accessibilityIdentifier(accessibilityIdentifier)
        }
    }

    private var textTitle: some View {
        let size: CGFloat = {
            switch style {
            case .poster: return 15
            case .phoneHero: return VeloxSpec.heroTitleSize(for: displayTitle, compact: true, bodySize: bodyReference, scale: typeScale)
            case .padHero: return VeloxSpec.heroTitleSize(for: displayTitle, compact: false, bodySize: bodyReference, scale: typeScale)
            }
        }()
        return Text(verbatim: displayTitle)
            .font(.system(size: size, weight: .bold, design: style == .poster ? .serif : .default))
            .foregroundStyle(palette.text)
            .lineLimit(style == .poster ? 3 : VeloxMetrics.titleMaxLines)
            .multilineTextAlignment(.leading)
            .lineSpacing(size * 0.02)
            .shadow(color: shadow ? .black.opacity(0.45) : .clear, radius: 15, x: 0, y: 2)
            .accessibilityIdentifier(accessibilityIdentifier)
    }

    var body: some View {
        logoContent
    }
}

struct GlassIconButton: View {
    let systemName: String
    let accessibilityKey: String
    let palette: VeloxPalette
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(palette.text)
                .frame(width: VeloxMetrics.iconButton, height: VeloxMetrics.iconButton)
        }
        .buttonStyle(.plain)
        .veloxGlass(cornerRadius: VeloxMetrics.iconButton / 2)
        .accessibilityLabel(Text(LocalizedStringKey(accessibilityKey)))
    }
}

struct GlassBackButton: View {
    let palette: VeloxPalette
    let action: () -> Void

    var body: some View {
        GlassIconButton(systemName: "chevron.left", accessibilityKey: "a11y.back", palette: palette, action: action)
    }
}

struct LoadingStateView: View {
    let palette: VeloxPalette

    var body: some View {
        VStack(spacing: 14) {
            ProgressView()
                .tint(palette.lamp)
                .controlSize(.large)
            Text("common.loading")
                .veloxFont(.body)
                .foregroundStyle(palette.dimText)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct FailureStateView: View {
    let palette: VeloxPalette
    let retry: () -> Void

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 30, weight: .regular))
                .foregroundStyle(palette.dimText)
            Text("common.error.title")
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
            Text("common.error.message")
                .veloxFont(.caption)
                .foregroundStyle(palette.dimText)
                .multilineTextAlignment(.center)
            Button(action: retry) {
                Text("common.retry")
                    .veloxFont(.button)
                    .foregroundStyle(VeloxPalette.lampInk)
                    .padding(.horizontal, 26)
                    .padding(.vertical, 12)
                    .background(palette.lamp, in: Capsule())
            }
            .buttonStyle(.plain)
            .padding(.top, 8)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct LampPlayButtonModifier: ViewModifier {
    let palette: VeloxPalette
    let compact: Bool
    let isEnabled: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if compact && isEnabled {
            content
                .background {
                    Capsule()
                        .fill(LinearGradient(colors: [Color(hex: 0xFFE6BF), Color(hex: 0xFFCB80)], startPoint: .top, endPoint: .bottom))
                        .overlay {
                            Capsule()
                                .strokeBorder(
                                    LinearGradient(colors: [.white.opacity(0.95), .white.opacity(0.12)], startPoint: .top, endPoint: .bottom),
                                    lineWidth: 1
                                )
                        }
                        .shadow(color: Color(red: 1, green: 196 / 255, blue: 110 / 255).opacity(0.30), radius: 17, x: 0, y: 10)
                }
        } else if isEnabled {
            content.background(palette.lamp, in: Capsule())
        } else {
            content.background(palette.raisedSurface, in: Capsule())
        }
    }
}

struct DetailActionLabel: View {
    let systemName: String
    let titleKey: String
    let palette: VeloxPalette
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    var body: some View {
        Group {
            if dynamicTypeSize.isAccessibilitySize {
                HStack(spacing: 10) {
                    icon
                    label
                    if fillWidth { Spacer(minLength: 0) }
                }
                .padding(.vertical, 8)
                .frame(minWidth: minWidth, maxWidth: fillWidth ? .infinity : nil, alignment: .leading)
            } else if fillWidth {
                VStack(spacing: 5) {
                    icon
                    label
                }
                .padding(.vertical, 6)
                .frame(maxWidth: .infinity)
            } else {
                VStack(spacing: 5) {
                    icon
                    label
                }
                .padding(.vertical, 6)
                .frame(minWidth: minWidth, alignment: .leading)
            }
        }
    }

    private var icon: some View {
        Image(systemName: systemName)
            .font(.system(size: 21, weight: .regular))
            .foregroundStyle(palette.text)
            .frame(width: 26, height: 26)
            .accessibilityHidden(true)
    }

    private var label: some View {
        Text(LocalizedStringKey(titleKey))
            .veloxFont(.tiny)
            .foregroundStyle(palette.text)
            .lineLimit(1)
            .multilineTextAlignment(.center)
    }
}

struct DetailActionButton: View {
    let systemName: String
    let titleKey: String
    let palette: VeloxPalette
    var accessibilityIdentifier: String? = nil
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            DetailActionLabel(systemName: systemName, titleKey: titleKey, palette: palette, fillWidth: fillWidth, minWidth: minWidth)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityIdentifier ?? "")
    }
}

struct LibraryMoreMenu: View {
    let supported: LibraryMoreActions
    let hasFileInfo: Bool
    let palette: VeloxPalette
    var fillWidth: Bool = false
    var minWidth: CGFloat? = nil
    let onRematch: () -> Void
    let onFileInfo: () -> Void
    let onShowInSource: () -> Void

    var body: some View {
        Menu {
            if supported.contains(.rematch) {
                Button(action: onRematch) {
                    Label(LocalizedStringKey("detail.more.rematch"), systemImage: "arrow.triangle.2.circlepath")
                }
            }
            if hasFileInfo {
                Button(action: onFileInfo) {
                    Label(LocalizedStringKey("detail.more.fileInfo"), systemImage: "info.circle")
                }
            }
            if supported.contains(.showInSource) {
                Button(action: onShowInSource) {
                    Label(LocalizedStringKey("detail.more.showInSource"), systemImage: "folder")
                }
            }
        } label: {
            DetailActionLabel(systemName: "ellipsis", titleKey: "detail.more", palette: palette, fillWidth: fillWidth, minWidth: minWidth)
        }
        .accessibilityIdentifier("moreButton")
        #if os(macOS)
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        #endif
    }
}

struct FileInfoSheet: View {
    let fileName: String
    let folder: String
    let sourceName: String
    let metadata: FileMetadata
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride

    private var colorScheme: ColorScheme { appearanceOverride ?? systemColorScheme }
    private var palette: VeloxPalette { .palette(for: colorScheme) }

    private var rows: [(key: String, value: String)] {
        var result: [(String, String)] = []
        if !fileName.isEmpty { result.append(("fileInfo.fileName", fileName)) }
        if !folder.isEmpty { result.append(("fileInfo.folder", folder)) }
        if !sourceName.isEmpty { result.append(("fileInfo.source", sourceName)) }
        if metadata.sizeBytes > 0 {
            result.append(("fileInfo.size", VeloxFormat.fileSize(bytes: metadata.sizeBytes, locale: locale)))
        }
        if let duration = metadata.durationMs, duration > 0 {
            result.append(("fileInfo.duration", VeloxFormat.durationText(milliseconds: duration, locale: locale)))
        }
        if let width = metadata.width, let height = metadata.height, width > 0, height > 0 {
            result.append(("fileInfo.resolution", "\(width) × \(height)"))
        }
        if let codec = VeloxSpec.videoCodecLabel(metadata.videoCodec) {
            result.append(("fileInfo.videoCodec", codec))
        }
        if let range = dynamicRange {
            result.append(("fileInfo.dynamicRange", range))
        }
        if let codec = VeloxSpec.audioCodecLabel(metadata.audioCodec, locale: locale) {
            result.append(("fileInfo.audioCodec", codec))
        }
        if let channels = VeloxSpec.channelLabel(metadata.audioChannels, locale: locale) {
            result.append(("fileInfo.channels", channels))
        }
        return result
    }

    private var dynamicRange: String? {
        if metadata.hdrFormat == .sdr { return "SDR" }
        return VeloxSpec.hdrLabel(metadata.hdrFormat, locale: locale)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        HStack(alignment: .firstTextBaseline, spacing: 16) {
                            Text(LocalizedStringKey(row.key))
                                .veloxFont(.caption)
                                .foregroundStyle(palette.dimText)
                                .frame(width: 88, alignment: .leading)
                            Text(verbatim: row.value)
                                .veloxFont(.body)
                                .foregroundStyle(palette.text)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(.vertical, 11)
                        if index < rows.count - 1 {
                            Rectangle().fill(palette.hairline).frame(height: 0.5)
                        }
                    }
                }
                .padding(.horizontal, 24)
                .padding(.top, 8)
            }
            .background(palette.background)
            .navigationTitle(Text("fileInfo.title"))
            .inlineNavigationTitle()
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button { dismiss() } label: { Text("common.close").foregroundStyle(palette.lampText) }
                }
            }
        }
        .preferredColorScheme(colorScheme)
        .tint(palette.lampText)
        #if os(iOS)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #endif
        .accessibilityIdentifier("fileInfoSheet")
    }
}

private struct SynopsisMetrics: Equatable {
    var width: CGFloat = 0
    var fullHeight: CGFloat = 0
    var limitedHeight: CGFloat = 0
}

private struct SynopsisMetricsKey: PreferenceKey {
    static var defaultValue = SynopsisMetrics()
    static func reduce(value: inout SynopsisMetrics, nextValue: () -> SynopsisMetrics) {
        let next = nextValue()
        guard next.width > 0 else { return }
        if abs(value.width - next.width) > 0.5 {
            value = next
        } else {
            if next.fullHeight > 0 { value.fullHeight = next.fullHeight }
            if next.limitedHeight > 0 { value.limitedHeight = next.limitedHeight }
        }
    }
}

struct CollapsibleSynopsis: View {
    let text: String
    let palette: VeloxPalette
    var accessibilityIdentifier: String = "synopsisText"
    @State private var expanded = false
    @State private var metrics = SynopsisMetrics()

    private var canExpand: Bool {
        metrics.width > 0 && metrics.fullHeight > 0 && metrics.limitedHeight > 0 &&
            metrics.fullHeight > metrics.limitedHeight + 0.5
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: text)
                .veloxFont(.synopsis)
                .foregroundStyle(palette.secondaryText)
                .lineSpacing(7)
                .lineLimit(expanded ? nil : 5)
                .fixedSize(horizontal: false, vertical: true)
                .background {
                    GeometryReader { proxy in
                        ZStack(alignment: .topLeading) {
                            Text(verbatim: text)
                                .veloxFont(.synopsis)
                                .lineSpacing(7.5)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(width: proxy.size.width, alignment: .topLeading)
                                .background {
                                    GeometryReader { inner in
                                        Color.clear.preference(
                                            key: SynopsisMetricsKey.self,
                                            value: SynopsisMetrics(width: proxy.size.width, fullHeight: inner.size.height, limitedHeight: 0)
                                        )
                                    }
                                }
                            Text(verbatim: text)
                                .veloxFont(.synopsis)
                                .lineSpacing(7.5)
                                .lineLimit(5)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(width: proxy.size.width, alignment: .topLeading)
                                .background {
                                    GeometryReader { inner in
                                        Color.clear.preference(
                                            key: SynopsisMetricsKey.self,
                                            value: SynopsisMetrics(width: proxy.size.width, fullHeight: 0, limitedHeight: inner.size.height)
                                        )
                                    }
                                }
                        }
                        .hidden()
                    }
                }
                .onPreferenceChange(SynopsisMetricsKey.self) { value in
                    metrics = value
                }
                .accessibilityIdentifier(accessibilityIdentifier)
            if canExpand {
                Button {
                    withAnimation(VeloxMotion.quick) { expanded.toggle() }
                } label: {
                    Text(expanded ? LocalizedStringKey("common.less") : LocalizedStringKey("comment.more"))
                        .veloxFont(.captionStrong)
                        .foregroundStyle(palette.lampText)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("synopsisToggle")
            }
        }
    }
}

struct TopScrollMask: View {
    let palette: VeloxPalette
    var topInset: CGFloat? = nil

    var body: some View {
        GeometryReader { proxy in
            let inset = max(topInset ?? proxy.safeAreaInsets.top, 0)
            let total = inset + 68
            let solid = max(0, total - 24)
            VStack(spacing: 0) {
                palette.background
                    .frame(height: solid)
                LinearGradient(
                    colors: [palette.background, palette.background.opacity(0)],
                    startPoint: .top,
                    endPoint: .bottom
                )
                .frame(height: 24)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        }
        .ignoresSafeArea(edges: .top)
        .allowsHitTesting(false)
    }
}

struct ScrollEdgeEffectModifier: ViewModifier {
    let active: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            if active {
                content.scrollEdgeEffectStyle(.soft, for: .top)
            } else {
                content.scrollEdgeEffectHidden(true, for: .top)
            }
        } else {
            content
        }
        #else
        content
        #endif
    }
}

#if os(iOS)
/// The system's swipe back, for pages that hide the navigation bar or its back
/// button, which turns it off.
struct SystemSwipeBack: UIViewControllerRepresentable {
    /// Also take swipes that start anywhere on the page, where the system can.
    var wholePage = false
    /// How many pages are on the stack, and how to leave the top one: for the
    /// swipes the system loses.
    var depth: (() -> Int)?
    var goBack: (() -> Void)?

    func makeUIViewController(context: Context) -> Helper {
        let helper = Helper()
        helper.wholePage = wholePage
        helper.depth = depth
        helper.goBack = goBack
        return helper
    }

    func updateUIViewController(_ uiViewController: Helper, context: Context) {
        uiViewController.attach()
    }

    final class Helper: UIViewController {
        var wholePage = false
        var depth: (() -> Int)?
        var goBack: (() -> Void)?

        override func loadView() {
            let view = UIView()
            view.isUserInteractionEnabled = false
            self.view = view
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            attach()
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            attach()
        }

        func attach() {
            guard let navigationController else { return }
            let rule = SwipeBackRule.attach(to: navigationController, wholePage: wholePage)
            if let depth { rule.depth = depth }
            if let goBack { rule.goBack = goBack }
        }
    }
}

/// When a swipe may go back. Lives as long as its navigation controller.
private final class SwipeBackRule: NSObject, UIGestureRecognizerDelegate {
    private static var key: UInt8 = 0
    /// Swipes starting this close to the right edge belong to the scroll rail.
    private static let railWidth: CGFloat = 64
    /// How far a finger travels before its direction means something.
    private static let slop: CGFloat = 3
    private var touchStart = CGPoint.zero
    private var overScrolledRow = false
    private weak var navigationController: UINavigationController?

    var depth: (() -> Int)?
    var goBack: (() -> Void)?
    private var depthAtStart: Int?

    static func attach(to navigationController: UINavigationController, wholePage: Bool) -> SwipeBackRule {
        let rule = objc_getAssociatedObject(navigationController, &key) as? SwipeBackRule ?? {
            let rule = SwipeBackRule()
            rule.navigationController = navigationController
            objc_setAssociatedObject(navigationController, &key, rule, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
            return rule
        }()
        var gestures = [navigationController.interactivePopGestureRecognizer]
        if #available(iOS 26.0, *), wholePage {
            gestures.append(navigationController.interactiveContentPopGestureRecognizer)
        }
        for case let gesture? in gestures {
            gesture.delegate = rule
            gesture.isEnabled = true
            gesture.removeTarget(rule, action: #selector(follow(_:)))
            gesture.addTarget(rule, action: #selector(follow(_:)))
        }
        return rule
    }

    /// Now and then a swipe that went far enough ends and the page stays. Such a
    /// swipe goes back once the transition is over.
    @objc private func follow(_ gesture: UIGestureRecognizer) {
        guard let pan = gesture as? UIPanGestureRecognizer, let view = pan.view else { return }
        if gesture.state == .began { depthAtStart = depth?() }
        guard gesture.state == .ended, let before = depthAtStart else { return }
        depthAtStart = nil
        let speed = pan.velocity(in: view).x
        let moved = pan.location(in: view).x - touchStart.x
        // Past halfway, or thrown past it, and not on the way back.
        guard speed >= 0, moved + speed * 0.2 > view.bounds.width / 2 else { return }
        let check = { [weak self] in
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(400))
                guard let self, self.navigationController?.transitionCoordinator == nil else { return }
                if self.depth?() == before { self.goBack?() }
            }
        }
        if let coordinator = navigationController?.transitionCoordinator {
            coordinator.animate(alongsideTransition: nil) { _ in _ = check() }
        } else {
            _ = check()
        }
    }

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
        touchStart = touch.location(in: gestureRecognizer.view)
        overScrolledRow = Self.isOverScrolledRow(touch.view)
        return true
    }

    /// Whether the touch is on something that can still scroll back sideways.
    private static func isOverScrolledRow(_ view: UIView?) -> Bool {
        var next = view
        while let view = next {
            if let scroll = view as? UIScrollView, scroll.contentSize.width > scroll.bounds.width + 1,
               scroll.contentOffset.x > -scroll.adjustedContentInset.left + 1 {
                return true
            }
            next = view.superview
        }
        return false
    }

    func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
        guard let navigationController, navigationController.viewControllers.count > 1,
              navigationController.transitionCoordinator == nil
        else {
            return false
        }
        guard gesture !== navigationController.interactivePopGestureRecognizer,
              let pan = gesture as? UIPanGestureRecognizer, let view = pan.view
        else { return true }
        // Anywhere else on the page: only a mostly level swipe to the right.
        // The direction is where the finger has gone since it touched; speed
        // only decides while it has hardly moved.
        let place = pan.location(in: view)
        let moved = CGPoint(x: place.x - touchStart.x, y: place.y - touchStart.y)
        let velocity = pan.velocity(in: view)
        let direction = hypot(moved.x, moved.y) >= Self.slop ? moved : velocity
        return direction.x > 0 && direction.x > abs(direction.y) * 1.5
            && !overScrolledRow && touchStart.x < view.bounds.width - Self.railWidth
    }

    /// The list's own scrolling waits until this swipe has said no.
    func gestureRecognizer(
        _ gestureRecognizer: UIGestureRecognizer, shouldBeRequiredToFailBy other: UIGestureRecognizer
    ) -> Bool {
        other is UIPanGestureRecognizer && other.view is UIScrollView
    }
}

struct SidebarHider: UIViewControllerRepresentable {
    let hidden: Bool

    func makeUIViewController(context: Context) -> Helper {
        let controller = Helper()
        controller.hidden = hidden
        return controller
    }

    func updateUIViewController(_ uiViewController: Helper, context: Context) {
        uiViewController.hidden = hidden
        uiViewController.apply()
    }

    static func dismantleUIViewController(_ uiViewController: Helper, coordinator: ()) {
        uiViewController.restore()
    }

    final class Helper: UIViewController {
        var hidden = false
        private weak var targetTabBarController: UITabBarController?
        private var originalHidden: Bool?
        private var originalMode: UITabBarController.Mode?

        override func loadView() {
            let view = UIView()
            view.isUserInteractionEnabled = false
            self.view = view
        }

        override func viewDidAppear(_ animated: Bool) {
            super.viewDidAppear(animated)
            apply()
        }

        override func didMove(toParent parent: UIViewController?) {
            super.didMove(toParent: parent)
            apply()
        }

        override func viewDidLayoutSubviews() {
            super.viewDidLayoutSubviews()
            apply()
        }

        func apply() {
            guard let controller = findTabBarController() else { return }
            targetTabBarController = controller
            if #available(iOS 18.0, *) {
                if originalHidden == nil {
                    originalHidden = controller.sidebar.isHidden
                }
                if originalMode == nil {
                    originalMode = controller.mode
                }
                if controller.sidebar.isHidden != hidden {
                    controller.sidebar.isHidden = hidden
                }
                let desiredMode: UITabBarController.Mode = hidden ? .tabBar : (originalMode ?? controller.mode)
                if controller.mode != desiredMode {
                    controller.mode = desiredMode
                }
            }
        }

        func restore() {
            guard let controller = targetTabBarController else { return }
            if #available(iOS 18.0, *) {
                if let originalHidden {
                    controller.sidebar.isHidden = originalHidden
                }
                if let originalMode {
                    controller.mode = originalMode
                }
            }
        }

        private func findTabBarController() -> UITabBarController? {
            var root: UIViewController? = view.window?.rootViewController
            if root == nil {
                root = UIApplication.shared.connectedScenes
                    .compactMap { $0 as? UIWindowScene }
                    .flatMap(\.windows)
                    .first(where: \.isKeyWindow)?.rootViewController
            }
            if let root, let found = Self.search(root) { return found }
            var parent = self.parent
            while let current = parent {
                if let tab = current as? UITabBarController { return tab }
                if let found = Self.search(current) { return found }
                parent = current.parent
            }
            return nil
        }

        private static func search(_ controller: UIViewController) -> UITabBarController? {
            if let tab = controller as? UITabBarController { return tab }
            for child in controller.children {
                if let found = search(child) { return found }
            }
            if let presented = controller.presentedViewController, let found = search(presented) {
                return found
            }
            return nil
        }
    }
}
#endif

extension ToolbarItemPlacement {
    static var veloxLeading: ToolbarItemPlacement {
        #if os(iOS)
        return .topBarLeading
        #else
        return .automatic
        #endif
    }
}

nonisolated struct RGBColor: Sendable {
    let r: Double
    let g: Double
    let b: Double
}

@MainActor
enum TopStripAnalyzer {
    private static var cache: [String: RGBColor] = [:]

    static func averageColor(named name: String, topFraction: Double = 0.15) -> RGBColor? {
        let key = "\(name)-\(topFraction)"
        if let cached = cache[key] { return cached }
        #if os(iOS)
        guard let image = UIImage(named: name)?.cgImage else { return nil }
        #elseif os(macOS)
        guard let nsImage = NSImage(named: name),
              let image = nsImage.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return nil }
        #endif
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
        let sampleRows = max(1, Int(Double(height) * topFraction))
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
        let result = RGBColor(r: sumR / weight, g: sumG / weight, b: sumB / weight)
        cache[key] = result
        return result
    }

    static func luminance(_ rgb: RGBColor) -> Double {
        AmbientToneCalculator.relativeLuminance(r: rgb.r, g: rgb.g, b: rgb.b)
    }

    static let whiteText = RGBColor(r: 0xF3 / 255.0, g: 0xF1 / 255.0, b: 0xEC / 255.0)
    static let darkText = RGBColor(r: 0x1A / 255.0, g: 0x19 / 255.0, b: 0x1C / 255.0)
    static let scrimBlack = RGBColor(r: 10 / 255.0, g: 10 / 255.0, b: 12 / 255.0)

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

    static func phoneStatusScheme(
        assetName: String?,
        scrimAlpha: Double,
        gradientHeight: CGFloat,
        stripHeight: CGFloat,
        fallback: ColorScheme
    ) -> ColorScheme {
        guard let assetName, let rgb = averageColor(named: assetName) else { return fallback }
        let alpha = averageScrimAlpha(maxAlpha: scrimAlpha, gradientHeight: gradientHeight, stripHeight: stripHeight)
        let blended = RGBColor(
            r: rgb.r * (1 - alpha) + scrimBlack.r * alpha,
            g: rgb.g * (1 - alpha) + scrimBlack.g * alpha,
            b: rgb.b * (1 - alpha) + scrimBlack.b * alpha
        )
        let l = luminance(blended)
        let whiteContrast = contrast(luminance(whiteText), l)
        let darkContrast = contrast(l, luminance(darkText))
        return whiteContrast >= darkContrast ? .dark : .light
    }

    static func whiteScrimOpacity(named name: String, maxOpacity: Double = 0.6) -> Double {
        guard let rgb = averageColor(named: name) else { return 0 }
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

struct TopStatusScrim: View {
    let assetName: String?
    var height: CGFloat = 110
    var maxOpacity: Double = 0.6

    var body: some View {
        let alpha = assetName.map { TopStripAnalyzer.whiteScrimOpacity(named: $0, maxOpacity: maxOpacity) } ?? 0
        LinearGradient(
            colors: [Color.black.opacity(alpha), Color.black.opacity(0)],
            startPoint: .top,
            endPoint: .bottom
        )
        .frame(height: height)
        .frame(maxWidth: .infinity)
        .allowsHitTesting(false)
    }
}

#if os(iOS)
func veloxBackButtonLeadingOffset(isCompact: Bool) -> CGFloat {
    if isCompact { return 0 }
    if #available(iOS 26.0, *) { return 18 }
    return 8
}
#endif

enum VeloxWindow {
    static var safeAreaTop: CGFloat {
        #if os(iOS)
        return UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)?.safeAreaInsets.top ?? 0
        #else
        return 0
        #endif
    }
}

extension View {
    @ViewBuilder
    func hiddenNavigationBar() -> some View {
        #if os(iOS)
        self.toolbar(.hidden, for: .navigationBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func hiddenNavigationChrome() -> some View {
        #if os(iOS)
        self
            .toolbar(.hidden, for: .navigationBar)
            .toolbar(.hidden, for: .tabBar)
        #else
            self
        #endif
    }

    @ViewBuilder
    func inlineNavigationTitle() -> some View {
        #if os(iOS)
        self.navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }

    @ViewBuilder
    func hiddenTabBar() -> some View {
        #if os(iOS)
        self.toolbar(.hidden, for: .tabBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func transparentSystemNavigationBar(colorScheme: ColorScheme?) -> some View {
        #if os(iOS)
        self
            .toolbar(.visible, for: .navigationBar)
            .toolbarBackground(.hidden, for: .navigationBar)
        #else
        self
        #endif
    }

    @ViewBuilder
    func sidebarHidden(_ hidden: Bool) -> some View {
        #if os(iOS)
        background {
            SidebarHider(hidden: hidden)
                .frame(width: 0, height: 0)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
        #else
        self
        #endif
    }
}
