import SwiftUI

/// A picture that fills its frame, from the asset catalog, a file or a URL.
struct LibraryImage: View {
    let ref: ImageRef?
    let palette: VeloxPalette
    /// Where the crop is centred, from 0 at the leading edge to 1.
    var focus: CGFloat = 0.5

    var body: some View {
        Color.clear
            .overlay {
                GeometryReader { proxy in
                    picture(proxy.size)
                }
            }
            .clipped()
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private func picture(_ size: CGSize) -> some View {
        switch ref {
        case .asset(let name):
            filled(Image(name), size: size)
        case .file(let path):
            if let image = Self.load(path) {
                filled(image, size: size)
            } else {
                fallback
            }
        case .core:
            // Loading pictures of the core is not connected yet.
            fallback
        case .remote(let url):
            AsyncImage(url: url, transaction: Transaction(animation: .easeOut(duration: 0.2))) { phase in
                if let image = phase.image {
                    filled(image, size: size)
                } else {
                    fallback
                }
            }
        case nil:
            fallback
        }
    }

    private func filled(_ image: Image, size: CGSize) -> some View {
        image
            .resizable()
            .scaledToFill()
            .alignmentGuide(HorizontalAlignment.center) { $0.width * focus + size.width * (0.5 - focus) }
            .frame(width: size.width, height: size.height, alignment: .center)
    }

    private var fallback: some View {
        Rectangle().fill(palette.raisedSurface)
    }

    private static func load(_ path: String) -> Image? {
        #if os(macOS)
        NSImage(contentsOfFile: path).map(Image.init(nsImage:))
        #else
        UIImage(contentsOfFile: path).map(Image.init(uiImage:))
        #endif
    }
}

/// How far playback got, along the bottom of a picture.
struct ProgressBeam: View {
    let fraction: Double
    let palette: VeloxPalette
    var height: CGFloat = 3
    /// A glowing dot at the end of the watched part.
    var dot = false

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Rectangle().fill(.white.opacity(0.24))
                Rectangle()
                    .fill(LinearGradient(
                        colors: [Color(hex: 0xFFD9A0).opacity(0.35), palette.lamp],
                        startPoint: .leading, endPoint: .trailing
                    ))
                    .frame(width: proxy.size.width * min(1, max(0, fraction)))
            }
            .overlay {
                if dot {
                    ZStack {
                        Circle().fill(palette.lamp.opacity(0.2)).frame(width: 20, height: 20)
                        Circle().fill(Color(hex: 0xFFF4DF)).frame(width: 10, height: 10)
                            .shadow(color: palette.lamp.opacity(0.55), radius: 12)
                    }
                    .position(x: proxy.size.width * min(1, max(0, fraction)), y: proxy.size.height / 2)
                }
            }
        }
        .frame(height: height)
        .accessibilityHidden(true)
    }
}

/// The poster itself, without the title underneath.
struct LibraryPosterFace: View {
    let item: WallItem
    let text: LibraryText
    let palette: VeloxPalette
    let width: CGFloat

    var body: some View {
        ZStack(alignment: .bottom) {
            if item.poster == nil {
                TextPoster(item: item, text: text, palette: palette, width: width)
            } else {
                picture
            }
            if let percent = item.progressPercent, percent > 0 {
                ProgressBeam(fraction: Double(percent) / 100, palette: palette)
            }
        }
        .frame(width: width, height: width * WallLayout.posterRatio)
        .overlay(alignment: .topTrailing) {
            if let left = item.unwatchedEpisodes, left > 0 {
                Text(verbatim: "\(left)")
                    .font(.system(size: 12, weight: .semibold).monospacedDigit())
                    .foregroundStyle(Color(hex: 0xF3F1EC))
                    .padding(.horizontal, 6)
                    .frame(minWidth: 22, minHeight: 22)
                    .background(Color(hex: 0x0A0A0C).opacity(0.72), in: .veloxCapsule)
                    .padding(6)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous)
                .strokeBorder(palette.glassHighlight, lineWidth: 0.5)
        }
        // Only the picture fades; the title and year under it stay readable.
        .opacity(item.available ? 1 : 0.34)
    }

    @ViewBuilder
    private var picture: some View {
        #if DEBUG
        SamplePoster(item: item, palette: palette, width: width)
        #else
        LibraryImage(ref: item.poster, palette: palette)
        #endif
    }
}

/// Stands in for a poster that was never found or has not arrived.
struct TextPoster: View {
    let item: WallItem
    let text: LibraryText
    let palette: VeloxPalette
    let width: CGFloat

    var body: some View {
        ZStack(alignment: .topLeading) {
            LinearGradient(colors: [palette.raisedSurface, palette.surface], startPoint: .top, endPoint: .bottom)
            Text(verbatim: text.title(item.title, original: item.originalTitle))
                .font(.system(size: max(14, width * 0.145), weight: .semibold))
                .foregroundStyle(palette.text)
                .lineLimit(4)
                .padding(.leading, width * 0.09)
                .padding(.trailing, (item.unwatchedEpisodes ?? 0) > 0 ? 32 : width * 0.07)
                .padding(.top, width * WallLayout.posterRatio * 0.08)
            Text(verbatim: [item.year.map(String.init), item.genres.first].compactMap { $0 }.joined(separator: " · "))
                .font(.system(size: max(11, width * 0.076)))
                .foregroundStyle(palette.dimText)
                .lineLimit(1)
                .padding(.horizontal, width * 0.09)
                .padding(.bottom, width * WallLayout.posterRatio * 0.07)
                .frame(maxHeight: .infinity, alignment: .bottom)
        }
    }
}

/// A place whose page has not been read yet.
struct PosterPlaceholder: View {
    let palette: VeloxPalette
    let width: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous)
            .fill(palette.raisedSurface)
            .frame(width: width, height: width * WallLayout.posterRatio)
            .accessibilityHidden(true)
    }
}
