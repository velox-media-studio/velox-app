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

    static let lampInk = Color(hex: 0x1E1506)

    static let dark = VeloxPalette(
        isLight: false,
        background: Color(hex: 0x0A0A0C),
        surface: Color(hex: 0x161619),
        raisedSurface: Color(hex: 0x232328),
        hairline: Color.white.opacity(0.10),
        text: Color(hex: 0xF3F1EC),
        secondaryText: Color(hex: 0xD8D5CE),
        dimText: Color(hex: 0xAAA69E),
        faintText: Color(hex: 0x8B8780),
        lamp: Color(hex: 0xFFD9A0),
        lampText: Color(hex: 0xFFD9A0),
        lampFill: Color(hex: 0xFFD9A0),
        knob: Color(hex: 0x1E1506),
        ok: Color(hex: 0x8FD6A5),
        glassTint: Color(red: 28 / 255, green: 28 / 255, blue: 33 / 255).opacity(0.70),
        glassHighlight: Color.white.opacity(0.17),
        onFill: Color.white.opacity(0.16),
        segmentBackground: Color.white.opacity(0.10),
        segmentSelected: Color.white.opacity(0.20),
        sheet: Color(hex: 0x1B1B1F),
        sheet2: Color(hex: 0x28282D),
        hover: Color.white.opacity(0.08),
        favoriteStar: Color(hex: 0x4B4842),
        favoriteAccent: Color(hex: 0x9A5F10),
        favoriteDim: Color(hex: 0x1F7A3D)
    )

    static let light = VeloxPalette(
        isLight: true,
        background: Color(hex: 0xF5F3EF),
        surface: Color(hex: 0xFFFFFF),
        raisedSurface: Color(hex: 0xE5E2DC),
        hairline: Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.13),
        text: Color(hex: 0x1A191C),
        secondaryText: Color(hex: 0x403E3A),
        dimText: Color(hex: 0x625F58),
        faintText: Color(hex: 0x6F6B64),
        lamp: Color(hex: 0xFFCB80),
        lampText: Color(hex: 0x8A5200),
        lampFill: Color(hex: 0xDD9226),
        knob: Color(hex: 0xFFFFFF),
        ok: Color(hex: 0x2C9350),
        glassTint: Color(red: 250 / 255, green: 248 / 255, blue: 245 / 255).opacity(0.84),
        glassHighlight: Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.14),
        onFill: Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.10),
        segmentBackground: Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.08),
        segmentSelected: Color(hex: 0xFFFFFF),
        sheet: Color(hex: 0xF5F3EF),
        sheet2: Color(hex: 0xFFFFFF),
        hover: Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.06),
        favoriteStar: Color(hex: 0xCBC7BF),
        favoriteAccent: Color(hex: 0xDD9226),
        favoriteDim: Color(hex: 0x8FD6A5)
    )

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
    static let phoneHorizontal: CGFloat = 20
    static let regularHorizontal: CGFloat = 40
    static let phoneHeroHeight: CGFloat = 440
    static let phoneHeroLightHeight: CGFloat = 336
    static let phoneBodyOverlap: CGFloat = 116
    static let phoneBackTop: CGFloat = 4
    static let phoneBackLeading: CGFloat = 16
    static let regularBackTop: CGFloat = 12
    static let regularBackLeading: CGFloat = 28
    static let posterWidth: CGFloat = 118
    static let posterPadWidth: CGFloat = 138
    static let posterAspect: CGFloat = 2.0 / 3.0
    static let detailPanelWidth: CGFloat = 392
    static let detailLeftWidth: CGFloat = 540
    static let seriesPanelPad: CGFloat = 520
    static let seriesPanelMac: CGFloat = 480
    static let seriesPortraitHero: CGFloat = 560
    static let episodeThumbPhone: CGFloat = 132
    static let episodeThumbPad: CGFloat = 190
    static let playButtonHeight: CGFloat = 52
    static let iconButton: CGFloat = 44
    static let qualityMenuWidth: CGFloat = 310
    static let maxContentWidth: CGFloat = 1400
    static let wideThreshold: CGFloat = 900
    static let titleMaxLines: Int = 3
    static let titleLineHeight: CGFloat = 1.16
    static let ambientOverscan: CGFloat = 90
    static let fileInfoPanelTint = Color(red: 28 / 255, green: 28 / 255, blue: 33 / 255)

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

enum VeloxRadius {
    static let card: CGFloat = 12
    static let thumb: CGFloat = 10
    static let episodeThumb: CGFloat = 10
    static let panel: CGFloat = 26
    static let glass: CGFloat = 22
    static let pill: CGFloat = 26
    static let segment: CGFloat = 14
    static let control: CGFloat = 22
    static let row: CGFloat = 14
    static let smallButton: CGFloat = 8
}

extension Shape where Self == Capsule {
    /// A pill with round ends. A plain `Capsule()` uses the continuous curve,
    /// which reads as squarish at button sizes.
    static var veloxCapsule: Capsule { Capsule(style: .circular) }
}

enum VeloxMotion {
    static let spring = Animation.spring(response: 0.45, dampingFraction: 0.82)
    static let quick = Animation.easeOut(duration: 0.2)
    static let sheet = Animation.spring(response: 0.5, dampingFraction: 0.86)
}

struct VeloxFontSpec: Sendable {
    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design
    let relativeTo: Font.TextStyle

    static let displayPhone = VeloxFontSpec(size: 30, weight: .bold, design: .default, relativeTo: .largeTitle)
    static let displayPad = VeloxFontSpec(size: 34, weight: .bold, design: .default, relativeTo: .largeTitle)
    static let sectionTitle = VeloxFontSpec(size: 17, weight: .semibold, design: .default, relativeTo: .headline)
    static let rowTitle = VeloxFontSpec(size: 15, weight: .medium, design: .default, relativeTo: .body)
    static let rowTitlePad = VeloxFontSpec(size: 17, weight: .semibold, design: .default, relativeTo: .body)
    static let body = VeloxFontSpec(size: 15, weight: .regular, design: .default, relativeTo: .body)
    static let synopsis = VeloxFontSpec(size: 15, weight: .regular, design: .default, relativeTo: .body)
    static let meta = VeloxFontSpec(size: 15, weight: .regular, design: .default, relativeTo: .subheadline)
    static let spec = VeloxFontSpec(size: 14, weight: .regular, design: .default, relativeTo: .subheadline)
    static let caption = VeloxFontSpec(size: 13, weight: .regular, design: .default, relativeTo: .footnote)
    static let captionStrong = VeloxFontSpec(size: 13, weight: .semibold, design: .default, relativeTo: .footnote)
    static let tiny = VeloxFontSpec(size: 12, weight: .regular, design: .default, relativeTo: .caption)
    static let tinyMedium = VeloxFontSpec(size: 12, weight: .medium, design: .default, relativeTo: .caption)
    static let button = VeloxFontSpec(size: 16, weight: .semibold, design: .default, relativeTo: .headline)
    static let tab = VeloxFontSpec(size: 11, weight: .medium, design: .default, relativeTo: .caption2)
    static let panelHeader = VeloxFontSpec(size: 14, weight: .semibold, design: .default, relativeTo: .subheadline)
    static let qualityTitle = VeloxFontSpec(size: 15, weight: .medium, design: .default, relativeTo: .body)
    static let qualityDetail = VeloxFontSpec(size: 13, weight: .regular, design: .default, relativeTo: .footnote)
    static let titleLarge = VeloxFontSpec(size: 32, weight: .bold, design: .default, relativeTo: .largeTitle)
    static let placeholderTitle = VeloxFontSpec(size: 32, weight: .bold, design: .default, relativeTo: .largeTitle)
    static let posterTitle = VeloxFontSpec(size: 15, weight: .bold, design: .serif, relativeTo: .subheadline)
    static let episodeTitle = VeloxFontSpec(size: 15, weight: .semibold, design: .default, relativeTo: .body)
    static let episodeStatus = VeloxFontSpec(size: 13, weight: .regular, design: .default, relativeTo: .footnote)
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
