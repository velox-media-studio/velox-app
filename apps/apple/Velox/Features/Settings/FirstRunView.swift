// What the library shows before there is any source: a picture, a question and
// the ways to answer it.
import SwiftUI
import UniformTypeIdentifiers

struct FirstRunView: View {
    @Environment(AppModel.self) private var app
    @State private var adding: SourceSetupModel?
    @State private var picksFolder = false
    @State private var picksFile = false

    /// Leaves the cards where the design has them, 120 points up, with the
    /// line under them in between. An iPad adds its own bottom inset.
    #if os(macOS)
    private let wideBottom: CGFloat = 68
    private let wideTextGap: CGFloat = 36
    #else
    private let wideTextGap: CGFloat = 34
    private let wideBottom: CGFloat = 48
    #endif

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }
    /// The page is dark in the light theme too: a projector needs a dark room.
    private var palette: VeloxPalette { .palette(for: .dark) }

    var body: some View {
        page
            .environment(\.colorScheme, .dark)
            // Outside the dark page: what it opens follows the app's appearance.
            .hostedAddSource($adding)
            .fileImporter(isPresented: $picksFolder, allowedContentTypes: [.folder]) { result in
                if case .success(let url) = result { app.sources.addLocalSource(url) }
            }
            .background {
                // Two importers on one view would replace each other.
                Color.clear.fileImporter(
                    isPresented: $picksFile, allowedContentTypes: PlayerFileTypes.allowedContentTypes
                ) { result in
                    if case .success(let url) = result { app.openLocalFile(url) }
                }
            }
    }

    private var page: some View {
        GeometryReader { proxy in
            #if os(macOS)
            let wide = true
            #else
            let wide = UIDevice.current.userInterfaceIdiom == .pad && proxy.size.width > 600
            #endif
            ScrollView {
                content(wide: wide, width: proxy.size.width)
                    .frame(maxWidth: .infinity, minHeight: proxy.size.height, alignment: .bottom)
            }
            .scrollBounceBehavior(.basedOnSize)
            // Measured by itself: it reaches under the bars, the page does not.
            .background {
                GeometryReader { window in picture(window.size, wide: wide) }.ignoresSafeArea()
            }
        }
    }

    /// The picture covers the window; a tall window keeps the lamp in sight.
    private func picture(_ size: CGSize, wide: Bool) -> some View {
        let focus: CGFloat = wide ? (size.height > size.width ? 0.62 : 0.5) : 0.66
        return BoothArt(focus: focus)
            .frame(width: size.width, height: size.height)
            .overlay {
                LinearGradient(
                    stops: wide
                        ? [
                            .init(color: palette.background.opacity(0), location: 0.2),
                            .init(color: palette.background.opacity(0.6), location: 0.46),
                            .init(color: palette.background, location: 0.62),
                        ]
                        : [
                            .init(color: palette.background.opacity(0), location: 0),
                            .init(color: palette.background.opacity(0.34), location: 0.44),
                            .init(color: palette.background, location: 0.78),
                        ],
                    startPoint: .top, endPoint: .bottom)
            }
    }

    private func content(wide: Bool, width: CGFloat) -> some View {
        let column = wide ? min(width > 1000 ? 960 : 740, width - 64) : width - 40
        return VStack(alignment: wide ? .center : .leading, spacing: 0) {
            Text(verbatim: strings("first.title"))
                .sourceFont(wide ? 46 : 34, .bold, style: .largeTitle)
                .foregroundStyle(palette.text)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("firstRunTitle")
            Text(verbatim: strings("first.text", DeviceName.inSentence(app.locale)))
                .sourceFont(wide ? 17 : 15)
                .lineSpacing(3)
                .foregroundStyle(palette.secondaryText)
                .padding(.top, wide ? 14 : 8)
                .padding(.bottom, wide ? wideTextGap : 24)
            let layout = wide ? AnyLayout(HStackLayout(spacing: 14)) : AnyLayout(VStackLayout(spacing: 10))
            layout {
                if app.sources.canChooseFolder {
                    choice("folder", "first.local", "first.local.text", wide: wide) { picksFolder = true }
                }
                if let client = app.sources.setupClient {
                    choice("externaldrive", "first.share", "first.share.text", wide: wide) {
                        let model = SourceSetupModel(client: client)
                        model.chooseNetworkShare()
                        adding = model
                    }
                    choice("tv", "first.server", "first.server.text", wide: wide) {
                        let model = SourceSetupModel(client: client)
                        model.chooseMediaServer()
                        adding = model
                    }
                }
            }
            Button {
                picksFile = true
            } label: {
                Text(verbatim: strings("first.file"))
                    .sourceFont(14, .medium)
                    .foregroundStyle(palette.lampText)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .frame(maxWidth: .infinity)
            .padding(.top, 8)
            .accessibilityIdentifier("firstRunFile")
        }
        .multilineTextAlignment(wide ? .center : .leading)
        .fixedSize(horizontal: false, vertical: true)
        .frame(width: max(0, column), alignment: wide ? .center : .leading)
        .padding(.top, 44)
        .padding(.bottom, wide ? wideBottom : 8)
    }

    private func choice(
        _ icon: String, _ title: String, _ text: String, wide: Bool, action: @escaping () -> Void
    ) -> some View {
        // The design's gaps between the lines, which are tighter here than in a browser.
        let lineGap: CGFloat = wide ? 8 : 4
        let layout = wide
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
            : AnyLayout(HStackLayout(spacing: 16))
        let shape = RoundedRectangle(cornerRadius: 20, style: .continuous)
        return Button(action: action) {
            layout {
                Image(systemName: icon)
                    .font(.system(size: 23))
                    .foregroundStyle(palette.lampText)
                    .frame(width: 28, height: 28)
                    .padding(.bottom, wide ? 14 : 0)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: lineGap) {
                    Text(verbatim: strings(title, DeviceName.inSentence(app.locale))).sourceFont(16, .semibold).foregroundStyle(palette.text)
                    Text(verbatim: strings(text, DeviceName.inSentence(app.locale))).sourceFont(13, style: .footnote).foregroundStyle(palette.dimText)
                }
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, wide ? 20 : 18)
            .padding(.vertical, wide ? 20 : 15)
            .frame(maxWidth: .infinity, minHeight: wide ? 132 : 72, alignment: wide ? .topLeading : .leading)
            // The design's glass, over a backdrop that is smooth here anyway.
            .background(Color(hex: 0x1C1C21).opacity(0.7), in: shape)
            .overlay { shape.strokeBorder(Color.white.opacity(0.17), lineWidth: 0.5) }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(title)
    }
}

/// Leaves the first-run page for the usual one, for good. It sits on the
/// picture, in the same glass as the settings button beside it.
struct FirstRunSkipButton: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        Button {
            app.sources.preferences.skipFirstRun()
        } label: {
            Text(verbatim: SettingsStrings(locale: app.locale)("first.skip"))
                .sourceFont(15, .semibold)
                .foregroundStyle(VeloxPalette.dark.text)
                .padding(.horizontal, 16)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Capsule())
                .veloxGlass(cornerRadius: 22)
        }
        .buttonStyle(.plain)
        .environment(\.colorScheme, .dark)
        .accessibilityIdentifier("firstRunSkip")
    }
}
