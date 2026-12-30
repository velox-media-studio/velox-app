import SwiftUI

struct LibraryPlaceholderView: View {
    @State private var model: LibraryModel
    let namespace: Namespace.ID
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.locale) private var locale

    init(client: any LibraryClient, namespace: Namespace.ID) {
        _model = State(initialValue: LibraryModel(client: client))
        self.namespace = namespace
    }

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var isCompact: Bool { sizeClass == .compact }
    private var posterWidth: CGFloat { isCompact ? VeloxMetrics.posterWidth : VeloxMetrics.posterPadWidth }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("tab.library")
                    .veloxFont(.placeholderTitle)
                    .foregroundStyle(palette.text)
                    .padding(.top, 8)
                    .accessibilityIdentifier("libraryTitle")
                content
            }
            .padding(.horizontal, VeloxMetrics.pageHorizontal(isCompact: isCompact))
            .padding(.bottom, 120)
        }
        .background(palette.background)
        .hiddenNavigationBar()
        .task {
            await model.loadIfNeeded()
        }
    }

    @ViewBuilder
    private var content: some View {
        switch model.state {
        case .idle, .loading:
            LoadingStateView(palette: palette)
                .frame(height: 260)
        case .failed:
            FailureStateView(palette: palette) {
                Task { await model.retry() }
            }
            .frame(height: 260)
        // Only a single title can leave the library.
        case .removed:
            Spacer(minLength: 80)
        case .loaded(let items):
            if items.isEmpty {
                Spacer(minLength: 80)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(items) { item in
                            NavigationLink(value: route(for: item)) {
                                posterTile(item)
                            }
                            .buttonStyle(.plain)
                                            .accessibilityLabel(Text(verbatim: displayTitle(item)))
                        }
                    }
                    .padding(.vertical, 4)
                }
                .scrollClipDisabled()
            }
        }
    }

    private func route(for item: LibraryItem) -> LibraryRoute {
        item.mediaType == .movie ? .movie(item.id) : .show(item.id)
    }

    private func displayTitle(_ item: LibraryItem) -> String {
        if locale.identifier.lowercased().hasPrefix("en"), let original = item.originalTitle {
            return original
        }
        return item.title
    }

    private func posterTile(_ item: LibraryItem) -> some View {
        let height = posterWidth / VeloxMetrics.posterAspect
        return ZStack(alignment: .bottomLeading) {
            ArtworkView(ref: item.posterImage, palette: palette, aspect: 2 / 3)
                .frame(width: posterWidth, height: height)
                .clipped()
            LinearGradient(colors: [.clear, .black.opacity(0.55)], startPoint: .center, endPoint: .bottom)
            TitleLockup(
                title: item.title,
                originalTitle: item.originalTitle,
                titleLogoImage: logoName(for: item),
                palette: .dark,
                style: .poster,
                shadow: true
            )
            .padding(10)
            if !item.available {
                Color.black.opacity(0.45)
                Image(systemName: "wifi.slash")
                    .foregroundStyle(.white.opacity(0.85))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(width: posterWidth, height: height)
        .clipShape(RoundedRectangle(cornerRadius: VeloxMetrics_posterRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: VeloxMetrics_posterRadius, style: .continuous)
                .strokeBorder(Color.white.opacity(0.14), lineWidth: 0.5)
        )
        .opacity(item.available ? 1 : 0.72)
    }

    private var VeloxMetrics_posterRadius: CGFloat { VeloxRadius.thumb }

    private func logoName(for item: LibraryItem) -> ImageRef? {
        if item.mediaType == .movie {
            return item.id == 1 ? .asset("title_fog") : nil
        }
        return item.id == 102 ? .asset("title_lantern") : nil
    }
}

struct SourcesPlaceholderView: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.locale) private var locale
    @Environment(AppModel.self) private var app
    @State private var showFilePicker = false

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        VStack(alignment: .leading, spacing: 16) {
            Text("tab.sources")
                .veloxFont(.placeholderTitle)
                .foregroundStyle(palette.text)
                .padding(.top, 16)
            Button {
                showFilePicker = true
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                    Text(L10n.string("player.openFile", locale: locale))
                }
                .font(.system(size: 16, weight: .semibold))
                .padding(.horizontal, 18)
                .frame(minHeight: 48)
                .contentShape(Rectangle())
            }
            .buttonStyle(.borderedProminent)
            .accessibilityIdentifier("sourcesOpenFile")
            Spacer()
        }
        .padding(.horizontal, VeloxMetrics.pageHorizontal(isCompact: sizeClass == .compact))
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.background)
        .fileImporter(
            isPresented: $showFilePicker,
            allowedContentTypes: PlayerFileTypes.allowedContentTypes,
            allowsMultipleSelection: false
        ) { result in
            if case .success(let urls) = result, let url = urls.first {
                app.openLocalFile(url)
            }
        }
    }
}

struct SearchPlaceholderView: View {
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        VStack(alignment: .leading, spacing: 0) {
            Text("tab.search")
                .veloxFont(.placeholderTitle)
                .foregroundStyle(palette.text)
                .padding(.horizontal, 20)
                .padding(.top, 16)
            Spacer()
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.background)
    }
}
