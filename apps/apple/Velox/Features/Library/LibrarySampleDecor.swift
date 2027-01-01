#if DEBUG
import SwiftUI

/// The sample posters are wide paintings with the title lettered on top, as
/// the prototype draws them. Real posters come with their lettering.
struct SamplePoster: View {
    let item: WallItem
    let palette: VeloxPalette
    let width: CGFloat

    private enum Spot { case topLeading, bottomLeading, bottomCentre, topCentre, vertical }

    private struct Lettering {
        var spot: Spot
        var size: CGFloat
        var color: UInt32
        var weight: Font.Weight
        var design: Font.Design = .default
        var focus: CGFloat = 0.5
    }

    private static let styles: [String: Lettering] = [
        "art_fog": Lettering(spot: .vertical, size: 25, color: 0xF6F2E8, weight: .bold, design: .serif, focus: 0.38),
        "art_route": Lettering(spot: .bottomLeading, size: 17, color: 0xFFE7C8, weight: .heavy),
        "art_ferry": Lettering(spot: .topCentre, size: 18, color: 0xFFE6BF, weight: .bold, design: .serif),
        "art_crater": Lettering(spot: .topLeading, size: 14, color: 0xF1EFE9, weight: .semibold),
        "art_salt": Lettering(spot: .bottomCentre, size: 17, color: 0x47324B, weight: .bold, design: .serif),
        "art_gear": Lettering(spot: .bottomCentre, size: 15, color: 0xFFE3A1, weight: .black),
        "art_kite": Lettering(spot: .vertical, size: 14, color: 0x54432B, weight: .bold, design: .serif),
        "art_garden": Lettering(spot: .topLeading, size: 17, color: 0x6B2747, weight: .medium),
        "art_signal": Lettering(spot: .bottomCentre, size: 15, color: 0xFFD9A0, weight: .heavy),
        "art_lantern": Lettering(spot: .vertical, size: 15, color: 0xF4F1FF, weight: .bold, design: .serif),
        "art_booth": Lettering(spot: .bottomCentre, size: 15, color: 0xFFE2AD, weight: .bold, design: .serif),
        "art_snow": Lettering(spot: .topCentre, size: 11.5, color: 0xFFFFFF, weight: .bold, design: .serif),
        "art_well": Lettering(spot: .topCentre, size: 22, color: 0xDFF5EE, weight: .bold, design: .serif),
        "art_tunnel": Lettering(spot: .topLeading, size: 21, color: 0xFFE9DC, weight: .black),
        "art_sea": Lettering(spot: .topLeading, size: 12.5, color: 0x4A3A26, weight: .bold, design: .serif),
        "art_whale": Lettering(spot: .bottomLeading, size: 17, color: 0x244A74, weight: .bold, design: .serif),
        "art_camp": Lettering(spot: .topCentre, size: 12, color: 0xFFF0D2, weight: .heavy),
        "art_clock": Lettering(spot: .bottomLeading, size: 15, color: 0x14110B, weight: .black),
    ]

    var body: some View {
        if case .asset(let name) = item.poster, let style = Self.styles[name] {
            LibraryImage(ref: item.poster, palette: palette, focus: style.focus)
                .overlay { lettering(style) }
        } else {
            LibraryImage(ref: item.poster, palette: palette)
        }
    }

    private var height: CGFloat { width * WallLayout.posterRatio }

    /// Generated titles are longer than the painted ones and shrink to fit.
    private func size(_ style: Lettering) -> CGFloat {
        var percent = style.size
        if item.originalTitle == nil {
            percent = min(percent, (style.spot == .vertical ? 96 : 78) / CGFloat(max(1, item.title.count)))
        }
        return width * percent / 100
    }

    private var english: String? {
        guard let name = item.originalTitle else { return nil }
        return name.count > 16 ? name.split(separator: " ").last.map(String.init) : name
    }

    @ViewBuilder
    private func lettering(_ style: Lettering) -> some View {
        let fontSize = size(style)
        let main = Font.system(size: fontSize, weight: style.weight, design: style.design)
        let small = Font.system(size: width * 0.043, weight: .semibold)
        let color = Color(hex: style.color)
        if style.spot == .vertical {
            HStack(alignment: .top, spacing: width * 0.02) {
                if let english {
                    Text(verbatim: english)
                        .font(small)
                        .tracking(width * 0.007)
                        .opacity(0.82)
                        .fixedSize()
                        .rotationEffect(.degrees(90))
                        .frame(width: width * 0.075, height: height * 0.5, alignment: .center)
                        .offset(y: -height * 0.08)
                }
                VStack(spacing: fontSize * 0.02) {
                    ForEach(Array(item.title.enumerated()), id: \.offset) { _, character in
                        Text(verbatim: String(character)).font(main).frame(height: fontSize * 1.08)
                    }
                }
            }
            .foregroundStyle(color)
            .padding(.leading, width * 0.07)
            .padding(.top, height * 0.04)
            .frame(width: width, height: height, alignment: .topLeading)
        } else {
            let centred = style.spot == .bottomCentre || style.spot == .topCentre
            let top = style.spot == .topLeading || style.spot == .topCentre
            VStack(alignment: centred ? .center : .leading, spacing: 0) {
                Text(verbatim: item.title).font(main).tracking(fontSize * 0.03)
                if let english {
                    Text(verbatim: english).font(small).tracking(width * 0.007).opacity(0.82)
                }
            }
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .foregroundStyle(color)
            .padding(.horizontal, centred ? 0 : width * 0.08)
            .padding(.vertical, height * (top ? 0.045 : 0.05))
            .frame(width: width, height: height, alignment: Alignment(
                horizontal: centred ? .center : .leading, vertical: top ? .top : .bottom
            ))
        }
    }
}
#endif
