import SwiftUI

struct VeloxPalette: Sendable {
    let isLight: Bool
    let background: Color
    let surface: Color
    let raisedSurface: Color
    let hairline: Color
    let text: Color
    let secondaryText: Color
    let dimText: Color
    let faintText: Color
    let lamp: Color
    let lampText: Color
    let lampFill: Color
    let knob: Color
    let ok: Color
    let glassTint: Color
    let glassHighlight: Color
    let onFill: Color
    let segmentBackground: Color
    let segmentSelected: Color
    let sheet: Color
    let sheet2: Color
    let hover: Color
    let favoriteStar: Color
    let favoriteAccent: Color
    let favoriteDim: Color

    static func palette(for scheme: ColorScheme) -> VeloxPalette {
        scheme == .dark ? .dark : .light
    }
}

extension Color {
    init(hex: UInt32) {
        let red = Double((hex >> 16) & 0xFF) / 255
        let green = Double((hex >> 8) & 0xFF) / 255
        let blue = Double(hex & 0xFF) / 255
        self.init(.sRGB, red: red, green: green, blue: blue, opacity: 1)
    }
}

enum VeloxMetrics {
    static func pageHorizontal(isCompact: Bool) -> CGFloat {
        isCompact ? phoneHorizontal : regularHorizontal
    }

    static func isWide(width: CGFloat, height: CGFloat) -> Bool {
        width >= wideThreshold && width > height
    }

    static func usesMacDetailSingleScroll(width: CGFloat, height: CGFloat) -> Bool {
        let wide = isWide(width: width, height: height)
        return height < 780 || !wide
    }
}

enum VeloxRadius {}

extension Shape where Self == Capsule {
    /// A pill with round ends. A plain `Capsule()` uses the continuous curve,
    /// which reads as squarish at button sizes.
    static var veloxCapsule: Capsule { Capsule(style: .circular) }
}

enum VeloxMotion {}

struct VeloxFontSpec: Sendable {
    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design
    let relativeTo: Font.TextStyle
}

struct ScaledSystemFontModifier: ViewModifier {
    @ScaledMetric private var size: CGFloat
    private let weight: Font.Weight
    private let design: Font.Design

    init(spec: VeloxFontSpec) {
        _size = ScaledMetric(wrappedValue: spec.size, relativeTo: spec.relativeTo)
        self.weight = spec.weight
        self.design = spec.design
    }

    func body(content: Content) -> some View {
        content.font(.system(size: size, weight: weight, design: design))
    }
}

extension View {
    func veloxFont(_ spec: VeloxFontSpec) -> some View {
        modifier(ScaledSystemFontModifier(spec: spec))
    }
}

enum VeloxDesign {
    static func titleTextColor(for palette: VeloxPalette) -> Color { palette.text }
    static func artworkFallbackGradient(for palette: VeloxPalette) -> LinearGradient {
        LinearGradient(colors: [palette.raisedSurface, palette.surface, palette.background], startPoint: .topLeading, endPoint: .bottomTrailing)
    }
}
