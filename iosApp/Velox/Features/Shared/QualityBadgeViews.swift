// The quality badges as drawn: one family in three sizes. Words only, no marks
// that belong to anyone else.
import SwiftUI

enum QualityBadgeSize: CaseIterable {
    case large, medium, small

    var height: CGFloat { pick(22, 18, 15) }
    var radius: CGFloat { pick(5, 4, 3.5) }
    var padding: CGFloat { pick(7, 6, 5) }
    var fontSize: CGFloat { pick(12, 11, 9.5) }
    var spacing: CGFloat { pick(6, 5, 4) }

    private func pick(_ large: CGFloat, _ medium: CGFloat, _ small: CGFloat) -> CGFloat {
        switch self {
        case .large: large
        case .medium: medium
        case .small: small
        }
    }
}

/// What the badges lie on.
enum QualityBadgeSurface {
    case page
    /// On a picture: each badge brings its own dark backing.
    case artwork
    /// On a selected row with a light fill: dark words.
    case lightSelection
}

/// A group of badges, read by a screen reader as one thing. Draws nothing and
/// takes no room for an empty list.
struct QualityBadges: View {
    let badges: [QualityBadge]
    var size: QualityBadgeSize = .large
    var surface: QualityBadgeSurface = .page
    var output: QualityOutput? = nil
    /// False once a lit badge has had its sweep of light.
    var sweeps = true
    let palette: VeloxPalette
    @Environment(\.locale) private var locale
    /// Follows Dynamic Type, up to twice the size so a row never breaks.
    @ScaledMetric(relativeTo: .footnote) private var typeScale: CGFloat = 1

    private var drawn: [QualityBadge] {
        let shown = QualityBadgeRules.shown(badges, output: output)
        return size == .small ? shown.filter { $0.shortText != nil } : shown
    }

    var body: some View {
        let drawn = drawn
        if !drawn.isEmpty {
            let scale = min(2, max(0.9, typeScale))
            FlowLayout(spacing: size.spacing * scale) {
                ForEach(drawn, id: \.self) { badge in
                    QualityBadgeLabel(
                        badge: badge, size: size, scale: scale, surface: surface,
                        output: badge.group == .dynamicRange ? output : nil, sweeps: sweeps, palette: palette
                    )
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: QualityBadgeRules.spoken(drawn, output: output, locale: locale)))
            .accessibilityIdentifier("qualityBadges")
        }
    }
}

private struct QualityBadgeLabel: View {
    let badge: QualityBadge
    let size: QualityBadgeSize
    let scale: CGFloat
    let surface: QualityBadgeSurface
    let output: QualityOutput?
    let sweeps: Bool
    let palette: VeloxPalette

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: size.radius * scale, style: .continuous)
        words
            .lineLimit(1)
            .fixedSize()
            .foregroundStyle(ink)
            .padding(.horizontal, size.padding * scale)
            .frame(height: size.height * scale)
            .background { shape.fill(fill) }
            .overlay { if let border { shape.strokeBorder(border, lineWidth: 1) } }
            .modifier(LitGlow(lit: output == .hdr, sweeps: sweeps, shape: shape, glow: palette.lamp))
    }

    private var words: Text {
        let points = size.fontSize * scale
        let heavy: Font.Weight = badge.isUltraHD ? .heavy : .bold
        let weight: Font.Weight = badge.group == .sound || badge.group == .channels || badge.group == .frameRate
            ? .semibold : heavy
        if size == .small {
            return Text(verbatim: badge.shortText ?? "").font(.system(size: points, weight: weight))
        }
        let parts = badge.parts
        var text = Text(verbatim: parts.name).font(.system(size: points, weight: weight).monospacedDigit())
        if let detail = parts.detail {
            let rest = Text(verbatim: " " + detail)
                .font(.system(size: points * 0.91, weight: badge.isUltraHD ? .semibold : .medium))
            text = Text("\(text)\(rest)")
        }
        if output == .sdr {
            let to = Text(verbatim: " → SDR").font(.system(size: points * 0.88, weight: .medium))
            text = Text("\(text)\(to)")
        }
        return text
    }

    private var isRange: Bool { badge.group == .dynamicRange }
    private var isNeutral: Bool { !isRange && badge.group != .resolution }

    private var ink: Color {
        if output == .hdr { return VeloxPalette.lampInk }
        if output == .sdr { return surface == .artwork ? Color(hex: 0xE4E1DA) : palette.secondaryText }
        switch surface {
        case .page:
            if badge.isUltraHD { return palette.background }
            if isRange { return palette.lampText }
            // The large size lies over the backdrop of a title, where dim words are lost.
            return isNeutral && size != .large ? palette.dimText : palette.secondaryText
        case .artwork:
            if badge.isUltraHD { return VeloxPalette.dark.background }
            return isRange ? VeloxPalette.dark.lampText : Color(hex: 0xE4E1DA)
        case .lightSelection:
            if badge.isUltraHD { return VeloxPalette.dark.text }
            return isRange ? Color(hex: 0x855009) : Color(hex: 0x4B4842)
        }
    }

    private var fill: Color {
        if output == .hdr { return VeloxPalette.dark.lamp }
        switch surface {
        case .page:
            if badge.isUltraHD { return palette.text }
            guard isRange, output == nil else { return .clear }
            return palette.lamp.opacity(palette.isLight ? 0.26 : 0.11)
        case .artwork:
            if badge.isUltraHD { return VeloxPalette.dark.text }
            return Color(hex: 0x0A0A0C).opacity(isRange && output == nil ? 0.8 : 0.7)
        case .lightSelection:
            return badge.isUltraHD ? VeloxPalette.dark.background : .clear
        }
    }

    private var border: Color? {
        if output == .hdr || badge.isUltraHD { return nil }
        if output == .sdr { return surface == .artwork ? VeloxPalette.dark.faintText : palette.faintText }
        switch surface {
        case .page:
            if isRange { return palette.lampText.opacity(0.62) }
            return isNeutral ? palette.faintText.opacity(0.55) : palette.faintText
        case .artwork:
            if isRange { return VeloxPalette.dark.lampText.opacity(0.62) }
            return isNeutral ? VeloxPalette.dark.faintText.opacity(0.55) : VeloxPalette.dark.faintText
        case .lightSelection:
            return isRange ? Color(hex: 0x855009) : Color(hex: 0x4B4842).opacity(0.45)
        }
    }
}

/// The glow of a lit badge, with one sweep of light when it first appears.
private struct LitGlow<Outline: Shape>: ViewModifier {
    let lit: Bool
    let sweeps: Bool
    let shape: Outline
    let glow: Color

    func body(content: Content) -> some View {
        if lit {
            content
                .overlay { if sweeps { LightSweep().clipShape(shape).allowsHitTesting(false) } }
                .shadow(color: glow.opacity(0.42), radius: 6)
        } else {
            content
        }
    }
}

private struct LightSweep: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var swept = false

    var body: some View {
        if !reduceMotion {
            GeometryReader { proxy in
                LinearGradient(
                    colors: [.clear, .white.opacity(0.9), .clear], startPoint: .leading, endPoint: .trailing
                )
                .frame(width: proxy.size.width * 0.5)
                .offset(x: swept ? proxy.size.width : -proxy.size.width * 0.5)
                .onAppear {
                    withAnimation(.timingCurve(0.3, 0.6, 0.4, 1, duration: 0.6).delay(0.45)) { swept = true }
                }
            }
        }
    }
}

/// The joined mark at the top leading corner of a poster: 4K or 8K solid,
/// HDR beside it.
struct PosterBadge: View {
    let badges: [QualityBadge]
    @ScaledMetric(relativeTo: .caption2) private var typeScale: CGFloat = 1

    var body: some View {
        let drawn = QualityBadgeRules.poster(badges)
        if !drawn.isEmpty {
            let scale = min(1.4, max(0.9, typeScale))
            HStack(spacing: 0) {
                ForEach(drawn, id: \.self) { badge in
                    Text(verbatim: badge.shortText ?? "")
                        .font(.system(size: 9.5 * scale, weight: .bold))
                        .foregroundStyle(badge.isUltraHD ? VeloxPalette.dark.background : VeloxPalette.dark.lampText)
                        .padding(.horizontal, 5 * scale)
                        .frame(height: 15 * scale)
                        .background(badge.isUltraHD ? VeloxPalette.dark.text : .clear)
                }
            }
            .background(Color(hex: 0x0A0A0C).opacity(0.8))
            .clipShape(RoundedRectangle(cornerRadius: 3.5 * scale, style: .continuous))
            .fixedSize()
            .accessibilityHidden(true)
        }
    }
}

#Preview {
    let all: [QualityBadge] = [.uhd4k, .dolbyVision, .dolbyAtmos, .surround71, .frameRate(60)]
    return VStack(alignment: .leading, spacing: 12) {
        ForEach(QualityBadgeSize.allCases, id: \.self) { size in
            QualityBadges(badges: all, size: size, palette: .dark)
        }
        QualityBadges(badges: all, size: .medium, surface: .artwork, output: .hdr, palette: .dark)
        QualityBadges(badges: all, size: .medium, surface: .artwork, output: .sdr, palette: .dark)
    }
    .padding()
    .background(VeloxPalette.dark.background)
}
