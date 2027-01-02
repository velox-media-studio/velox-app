import SwiftUI

/// A picture that fills its frame, from the asset catalog or the core.
struct LibraryImage<Missing: View>: View {
    let ref: ImageRef?
    let palette: VeloxPalette
    /// Where the crop is centred, from 0 at the leading edge to 1.
    var focus: CGFloat = 0.5
    /// Width over height of this kind of picture, to ask for enough pixels
    /// when the frame is cut from it.
    var aspect: Double = 16 / 9
    /// Exact frame size when already known by the caller, avoiding a per-cell `GeometryReader`.
    var size: CGSize? = nil
    /// Shown when there is no picture to be had.
    @ViewBuilder let missing: () -> Missing
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        if let size {
            picture(size)
                .frame(width: size.width, height: size.height)
                .clipped()
        } else {
            Color.clear
                .overlay {
                    GeometryReader { proxy in
                        picture(proxy.size)
                    }
                }
                .clipped()
        }
    }

    @ViewBuilder
    private func picture(_ size: CGSize) -> some View {
        switch ref {
        case .asset(let name):
            filled(Image(name), size: size)
        case .core(let id):
            CoreArtwork(request: ArtworkRequest(imageId: id, pixels: ArtworkRequest.pixels(
                frameWidth: size.width, frameHeight: size.height, aspect: aspect, scale: displayScale
            ))) { phase in
                switch phase {
                case .image(let image): filled(Image(decorative: image, scale: displayScale), size: size)
                case .loading: empty
                case .failed: missing().frame(width: size.width, height: size.height)
                }
            }
        case nil:
            missing().frame(width: size.width, height: size.height)
        }
    }

    private func filled(_ image: Image, size: CGSize) -> some View {
        image
            .resizable()
            .scaledToFill()
            .alignmentGuide(HorizontalAlignment.center) { $0.width * focus + size.width * (0.5 - focus) }
            .frame(width: size.width, height: size.height, alignment: .center)
            .accessibilityHidden(true)
    }

    private var empty: some View {
        Rectangle().fill(palette.raisedSurface).accessibilityHidden(true)
    }
}

extension LibraryImage where Missing == PlainArtworkFill {
    init(ref: ImageRef?, palette: VeloxPalette, focus: CGFloat = 0.5, aspect: Double = 16 / 9, size: CGSize? = nil) {
        self.init(ref: ref, palette: palette, focus: focus, aspect: aspect, size: size) {
            PlainArtworkFill(palette: palette)
        }
    }
}

struct PlainArtworkFill: View {
    let palette: VeloxPalette

    var body: some View {
        Rectangle().fill(palette.raisedSurface).accessibilityHidden(true)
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
        let clamped = min(1, max(0, fraction))
        Group {
            if dot {
                GeometryReader { proxy in
                    ZStack(alignment: .leading) {
                        Rectangle().fill(.white.opacity(0.24))
                        Rectangle()
                            .fill(LinearGradient(
                                colors: [Color(hex: 0xFFD9A0).opacity(0.35), palette.lamp],
                                startPoint: .leading, endPoint: .trailing
                            ))
                            .frame(width: proxy.size.width * clamped)
                    }
                    .overlay {
                        ZStack {
                            Circle().fill(palette.lamp.opacity(0.2)).frame(width: 20, height: 20)
                            Circle().fill(Color(hex: 0xFFF4DF)).frame(width: 10, height: 10)
                                .shadow(color: palette.lamp.opacity(0.55), radius: 12)
                        }
                        .position(x: proxy.size.width * clamped, y: proxy.size.height / 2)
                    }
                }
            } else {
                ZStack(alignment: .leading) {
                    Rectangle().fill(.white.opacity(0.24))
                    Rectangle()
                        .fill(LinearGradient(
                            colors: [Color(hex: 0xFFD9A0).opacity(0.35), palette.lamp],
                            startPoint: .leading, endPoint: .trailing
                        ))
                        .scaleEffect(x: clamped, y: 1, anchor: .leading)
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
        .overlay(alignment: .topLeading) {
            PosterBadge(badges: item.badges)
                .padding(5)
        }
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
        if case .asset = item.poster {
            SamplePoster(item: item, palette: palette, width: width)
        } else {
            corePicture
        }
        #else
        corePicture
        #endif
    }

    private var corePicture: some View {
        LibraryImage(
            ref: item.poster, palette: palette, aspect: 2 / 3,
            size: CGSize(width: width, height: width * WallLayout.posterRatio)
        ) {
            TextPoster(item: item, text: text, palette: palette, width: width)
        }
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
                // Below the quality mark, where there is one.
                .padding(.top, max(width * WallLayout.posterRatio * 0.08,
                                   QualityBadgeRules.poster(item.badges).isEmpty ? 0 : 28))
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
