import SwiftUI

/// Sizes that depend on the window the page is in.
struct LibraryMetrics: Equatable {
    var device: WallDevice
    var size: CGSize
    var safeTop: CGFloat
    var safeBottom: CGFloat

    var isPhone: Bool { device == .phone }
    var landscape: Bool { size.width >= 1000 || size.width > size.height }
    var portraitPad: Bool { device == .pad && !landscape }

    var leading: CGFloat {
        switch device {
        case .phone: 20
        case .pad: 40
        case .mac: 32
        }
    }

    var trailing: CGFloat { device == .phone ? 20 : 40 }
    var contentWidth: CGFloat { max(100, size.width - leading - trailing) }

    var heroHeight: CGFloat {
        switch device {
        case .phone: min(384, (size.height + safeTop + safeBottom) * 0.667)
        case .pad: landscape ? 356 : 470
        case .mac: 318
        }
    }

    /// Where the page starts when nothing is above the title.
    var headerTop: CGFloat {
        switch device {
        case .phone: safeTop + 7
        case .pad: safeTop + 28
        case .mac: 46
        }
    }
}

/// The frame playback stopped on, with the button that carries on.
struct LibraryHero: View {
    let item: ContinueItem
    let image: ImageRef?
    let metrics: LibraryMetrics
    let height: CGFloat
    let text: LibraryText
    let palette: VeloxPalette
    let detail: LibraryRoute
    /// The picture melts into what is behind the page instead of ending on the
    /// hero's own dark ground.
    let fades: Bool

    @ScaledMetric(relativeTo: .subheadline) private var eyebrow: CGFloat = 14
    @ScaledMetric(relativeTo: .subheadline) private var meta: CGFloat = 15
    @ScaledMetric(relativeTo: .headline) private var button: CGFloat = 16
    @ScaledMetric(relativeTo: .largeTitle) private var typeScale: CGFloat = 1
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.displayScale) private var displayScale

    var body: some View {
        // At the largest sizes the words need more room than the picture's
        // usual height, so the picture grows with them.
        ZStack(alignment: .bottomLeading) {
            words
                .padding(.leading, metrics.leading)
                .padding(.trailing, metrics.trailing)
                .padding(.bottom, metrics.isPhone ? 30 : metrics.device == .pad ? 34 : 30)
                .padding(.top, metrics.safeTop + 12)
        }
        .frame(maxWidth: .infinity, minHeight: height, alignment: .bottomLeading)
        .background { picture }
        .overlay(alignment: .bottom) {
            if !item.isNextEpisode {
                ProgressBeam(fraction: item.progressRatio, palette: palette, height: 2, dot: true)
                    .padding(.leading, metrics.leading)
                    .padding(.trailing, metrics.trailing)
                    .padding(.bottom, metrics.isPhone ? 10 : 14)
            }
        }
    }

    private var picture: some View {
        ZStack {
            ZStack {
                LibraryImage(ref: image, palette: palette)
                #if DEBUG
                if metrics.isPhone, image == .asset("art_fog") {
                    SampleLampGlow()
                }
                #endif
            }
            .mask {
                LinearGradient(stops: [
                    .init(color: .black, location: fades ? 0.6 : 1),
                    .init(color: .black.opacity(fades ? 0 : 1), location: fades ? 0.84 : 1),
                ], startPoint: .top, endPoint: .bottom)
            }
            shade
        }
        .background(fades ? Color.clear : palette.background)
        .clipped()
    }

    @ViewBuilder
    private var shade: some View {
        let base = palette.background
        if metrics.isPhone {
            // Clear again at the bottom edge, so no line shows where it ends.
            LinearGradient(stops: [
                .init(color: base.opacity(0.4), location: 0),
                .init(color: base.opacity(0), location: 0.24),
                .init(color: base.opacity(0.1), location: 0.38),
                .init(color: base.opacity(0.6), location: 0.56),
                .init(color: base.opacity(0.82), location: 0.72),
                .init(color: base.opacity(0), location: 1),
            ], startPoint: .top, endPoint: .bottom)
        } else {
            ZStack {
                LinearGradient(stops: [
                    .init(color: base.opacity(0.5), location: 0.2),
                    .init(color: base.opacity(0), location: 0.62),
                ], startPoint: .leading, endPoint: .trailing)
                LinearGradient(stops: [
                    .init(color: base.opacity(0.42), location: 0),
                    .init(color: base.opacity(0), location: 0.20),
                    .init(color: base.opacity(0), location: 0.44),
                    .init(color: base.opacity(0.8), location: 0.84),
                    .init(color: base, location: 0.98),
                ], startPoint: .top, endPoint: .bottom)
            }
        }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: text.eyebrow(item, now: Date()))
                .font(.system(size: eyebrow, weight: .medium).monospacedDigit())
                .foregroundStyle(palette.lampText)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("libraryStopped")
            title
            Text(verbatim: text.heroDetail(item))
                .font(.system(size: meta))
                .foregroundStyle(palette.secondaryText)
                .padding(.top, 6)
            buttons
                .padding(.top, metrics.isPhone ? 12 : 14)
        }
    }

    @ViewBuilder
    private var title: some View {
        let name = text.title(item.title, original: item.originalTitle)
        let maxWidth: CGFloat = metrics.isPhone ? 282 : 432
        let maxHeight: CGFloat = metrics.isPhone ? 88 : 100
        switch item.logo {
        case .asset(let logo):
            logoImage(Image(logo), name: name, maxWidth: maxWidth, maxHeight: maxHeight)
        case .core(let id):
            // One box for every state, so that nothing moves when the logo arrives.
            if Artwork.present(item.logo) == nil {
                textTitle(name)
            } else {
                CoreArtwork(request: ArtworkRequest(imageId: id, pixels: maxWidth * displayScale)) { phase in
                    switch phase {
                    case .image(let image):
                        logoImage(Image(decorative: image, scale: displayScale), name: name,
                                  maxWidth: maxWidth, maxHeight: maxHeight)
                            .frame(height: maxHeight, alignment: .bottomLeading)
                    case .loading:
                        Color.clear.frame(width: maxWidth, height: maxHeight)
                    case .failed:
                        textTitle(name).frame(minHeight: maxHeight, alignment: .bottomLeading)
                    }
                }
            }
        case nil:
            textTitle(name)
        }
    }

    private func logoImage(_ image: Image, name: String, maxWidth: CGFloat, maxHeight: CGFloat) -> some View {
        image
            .resizable()
            .scaledToFit()
            .frame(maxWidth: maxWidth, maxHeight: maxHeight, alignment: .leading)
            .accessibilityLabel(Text(verbatim: name))
    }

    private func textTitle(_ name: String) -> some View {
        Text(verbatim: name)
            .font(.system(size: titleSize(name), weight: .bold, design: .serif))
            .tracking(titleSize(name) * 0.02)
            .foregroundStyle(palette.text)
            .lineLimit(3)
            .minimumScaleFactor(0.5)
            .fixedSize(horizontal: false, vertical: true)
            .shadow(color: .black.opacity(palette.isLight ? 0 : 0.45), radius: 15, y: 2)
            .accessibilityAddTraits(.isHeader)
    }

    private func titleSize(_ name: String) -> CGFloat {
        // Latin letters are about half as wide as Chinese characters.
        let length = text.isEnglish && item.originalTitle != nil ? (name.count + 1) / 2 : name.count
        let base: CGFloat = length < 3 ? 72 : length < 5 ? 54 : length < 6 ? 47 : 40
        let factor: CGFloat = metrics.device == .phone ? 0.86 : metrics.device == .pad ? 1.32 : 1.32 * 0.86
        return (base * factor * min(1.2, typeScale)).rounded()
    }

    private var buttons: some View {
        let stacked = typeSize.isAccessibilitySize && metrics.isPhone
        let layout = stacked ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 10))
        return layout {
            NavigationLink(value: LibraryRoute.player(context)) {
                HStack(spacing: 8) {
                    Image(systemName: "play.fill")
                    Text(verbatim: text.playTitle(item))
                }
                .font(.system(size: button, weight: .semibold))
                .foregroundStyle(palette.isLight ? Color.white : VeloxPalette.lampInk)
                .padding(.horizontal, 26)
                .padding(.vertical, 8)
                .frame(maxWidth: metrics.isPhone ? .infinity : nil, minHeight: metrics.isPhone ? 48 : 52)
                .background(palette.lampFill, in: .veloxCapsule)
                .contentShape(.veloxCapsule)
            }
            .accessibilityLabel(Text(verbatim: text.playSentence(item)))
            .accessibilityIdentifier("libraryResume")

            NavigationLink(value: detail) {
                Text(verbatim: text("details"))
                    .font(.system(size: button, weight: .semibold))
                    .foregroundStyle(palette.text)
                    .padding(.horizontal, 26)
                    .padding(.vertical, 8)
                    .frame(maxWidth: stacked ? .infinity : nil, minHeight: metrics.isPhone ? 48 : 52)
                    .contentShape(.veloxCapsule)
                    .veloxGlassPill()
            }
            .accessibilityIdentifier("libraryHeroDetails")
        }
        .buttonStyle(.plain)
    }

    private var context: PlayerContext {
        PlayerContext(
            title: item.title,
            startMs: item.action.startMs,
            qualityLabelKey: "detail.original",
            fileId: item.action.fileId
        )
    }
}

/// The rest of what is half watched, one row that scrolls sideways.
struct LibraryAlsoRow: View {
    let items: [ContinueItem]
    let metrics: LibraryMetrics
    let text: LibraryText
    let palette: VeloxPalette
    let route: (ContinueItem) -> LibraryRoute

    @ScaledMetric(relativeTo: .headline) private var heading: CGFloat = 15
    @ScaledMetric(relativeTo: .subheadline) private var titleSize: CGFloat = 14
    @ScaledMetric(relativeTo: .caption) private var detailSize: CGFloat = 12

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(verbatim: text("also"))
                .font(.system(size: heading, weight: .semibold))
                .foregroundStyle(palette.text)
                .padding(.leading, metrics.leading)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("libraryAlsoTitle")
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: metrics.isPhone ? 12 : 16) {
                    ForEach(items, id: \.key) { item in
                        NavigationLink(value: route(item)) { card(item) }
                            .buttonStyle(.plain)
                    }
                }
                .padding(.leading, metrics.leading)
                .padding(.trailing, metrics.trailing)
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.top, metrics.device == .pad ? 16 : 13)
    }

    private func card(_ item: ContinueItem) -> some View {
        let wide = !metrics.isPhone
        let scale = min(1.8, titleSize / 14)
        let thumb: CGFloat = wide ? 104 : 92
        return HStack(spacing: 11) {
            LibraryImage(ref: item.still ?? item.backdrop ?? item.poster, palette: palette)
                .overlay(alignment: .bottom) {
                    if !item.isNextEpisode {
                        ProgressBeam(fraction: item.progressRatio, palette: palette)
                    }
                }
                .frame(width: thumb, height: thumb * 9 / 16)
                .clipShape(RoundedRectangle(cornerRadius: VeloxRadius.thumb, style: .continuous))
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: text.title(item.title, original: item.originalTitle))
                    .font(.system(size: titleSize, weight: .semibold))
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                Text(verbatim: text.continueDetail(item))
                    .font(.system(size: detailSize))
                    .foregroundStyle(palette.dimText)
                    .lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(width: (wide ? 262 : 226) * scale, alignment: .leading)
        .frame(minHeight: 52)
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim:
            "\(text.title(item.title, original: item.originalTitle))\(text("a11y.separator"))\(text.continueDetail(item))"))
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("libraryAlso-\(item.key.id)")
    }
}

#if DEBUG
/// The warm spot on the sample painting of the lighthouse.
struct SampleLampGlow: View {
    var body: some View {
        GeometryReader { proxy in
            Circle()
                .fill(RadialGradient(
                    stops: [
                        .init(color: Color(red: 1, green: 240 / 255, blue: 205 / 255).opacity(0.75), location: 0),
                        .init(color: Color(red: 1, green: 226 / 255, blue: 173 / 255).opacity(0.25), location: 0.26),
                        .init(color: .clear, location: 0.66),
                    ],
                    center: .center, startRadius: 0, endRadius: 177
                ))
                .frame(width: 250, height: 250)
                .position(x: proxy.size.width / 2 - 8, y: 123)
                .blendMode(.screen)
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
#endif
