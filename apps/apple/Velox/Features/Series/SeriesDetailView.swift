import SwiftUI

struct SeriesDetailScreen: View {
    @Environment(AppModel.self) private var app: AppModel?
    let showId: UInt64
    let zoomNamespace: Namespace.ID
    let moreActions: LibraryMoreActions
    let onPlay: (PlayerContext) -> Void
    let client: any LibraryClient
    let browse: any LibraryBrowseClient
    /// The episode to open the page at, as picked in search.
    let focusEpisode: UInt64?
    @State private var model: ShowDetailModel
    @State private var showError = false
    @State private var showFileInfo = false
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.dismiss) private var dismiss
    private var colorScheme: ColorScheme { appearanceOverride ?? systemColorScheme }

    init(
        showId: UInt64,
        focusEpisode: UInt64? = nil,
        client: any LibraryClient,
        browse: any LibraryBrowseClient,
        zoomNamespace: Namespace.ID,
        moreActions: LibraryMoreActions = LibraryMoreActions(),
        onPlay: @escaping (PlayerContext) -> Void
    ) {
        self.showId = showId
        self.focusEpisode = focusEpisode
        self.client = client
        self.browse = browse
        self.zoomNamespace = zoomNamespace
        self.moreActions = moreActions
        self.onPlay = onPlay
        _model = State(initialValue: ShowDetailModel(client: client, showId: showId))
    }

    private var isCompact: Bool { sizeClass == .compact }
    private var schemePalette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        content
            .background(schemePalette.background)
            .sidebarHidden(isCompact ? false : true)
            .task {
                await model.loadIfNeeded()
            }
            .task {
                await model.follow(browse.updates())
            }
            .sheet(isPresented: $showFileInfo) {
                if case .loaded(let detail) = model.state, let episode = fileInfoEpisode(in: detail), let file = episode.file {
                    let sheetScheme: ColorScheme = isCompact ? colorScheme : (Artwork.present(detail.backdropImage) != nil ? .dark : colorScheme)
                    LibraryFileInfoSheet(
                        client: client,
                        fileId: file.id,
                        fileName: app?.sources.shownFile(file, title: episode.episode.title).name ?? "",
                        folder: app?.sources.shownFile(file, title: episode.episode.title).folder ?? "",
                        sourceName: episode.sourceName ?? "",
                        metadata: file.metadata
                    )
                    .environment(\.veloxAppearance, sheetScheme)
                    .preferredColorScheme(sheetScheme)
                }
            }
            .alert(Text("common.error.title"), isPresented: $showError) {
                Button(role: .cancel) {} label: { Text("common.close") }
            } message: {
                Text("common.error.message")
            }
            .onKeyPress(.escape) {
                .ignored
            }
    }

    @ViewBuilder
    private var content: some View {
        switch model.state {
        case .idle, .loading:
            LoadingStateView(palette: schemePalette)
                .navigationTitle("")
                .inlineNavigationTitle()
                #if os(iOS)
                .veloxStatusBarStyle(colorScheme == .dark ? .lightContent : .darkContent)
                .preferredColorScheme(colorScheme)
                #endif
                .transparentSystemNavigationBar(colorScheme: colorScheme == .dark ? .dark : .light)
        case .failed:
            FailureStateView(palette: schemePalette) {
                Task { await model.retry() }
            }
            .navigationTitle("")
            .inlineNavigationTitle()
            #if os(iOS)
            .veloxStatusBarStyle(colorScheme == .dark ? .lightContent : .darkContent)
            .preferredColorScheme(colorScheme)
            #endif
            .transparentSystemNavigationBar(colorScheme: colorScheme == .dark ? .dark : .light)
        case .removed:
            RemovedStateView(palette: schemePalette) { dismiss() }
                .navigationTitle("")
                .inlineNavigationTitle()
                #if os(iOS)
                .veloxStatusBarStyle(colorScheme == .dark ? .lightContent : .darkContent)
                .preferredColorScheme(colorScheme)
                #endif
                .transparentSystemNavigationBar(colorScheme: colorScheme == .dark ? .dark : .light)
        case .loaded(let detail):
            SeriesDetailLoadedView(
                focusEpisode: focusEpisode,
                detail: detail,
                isCompact: isCompact,
                colorScheme: colorScheme,
                moreActions: moreActions,
                onPlay: onPlay,
                onSetWatched: { watched in setShowWatched(watched) },
                onReconnect: { Task { await browse.retryOffline() } },
                onOpenFileInfo: { showFileInfo = true }
            )
        }
    }

    private func fileInfoEpisode(in detail: ShowDetail) -> EpisodeWithProgress? {
        if let nextId = detail.nextUp?.episodeId,
           let found = detail.seasons.flatMap(\.episodes).first(where: { $0.episode.id == nextId && $0.file != nil }) {
            return found
        }
        return detail.seasons.flatMap(\.episodes).first(where: { $0.file != nil })
    }

    private func setShowWatched(_ watched: Bool) {
        guard case .loaded(let old) = model.state else { return }
        var optimistic = old
        let stamp = Int64(Date().timeIntervalSince1970)
        for seasonIndex in optimistic.seasons.indices {
            for episodeIndex in optimistic.seasons[seasonIndex].episodes.indices {
                var item = optimistic.seasons[seasonIndex].episodes[episodeIndex]
                if watched {
                    let duration = item.episode.runtimeMs ?? item.progress?.durationMs ?? 0
                    item.progress = PlaybackProgress(
                        positionMs: duration, durationMs: duration, watched: true,
                        fileId: item.fileId, updatedAtEpochSec: stamp + Int64(seasonIndex * 100 + episodeIndex)
                    )
                } else {
                    item.progress = nil
                }
                optimistic.seasons[seasonIndex].episodes[episodeIndex] = item
            }
        }
        optimistic.nextUp = watched ? nil : firstUnwatched(in: optimistic)
        Task {
            do {
                try await model.write(optimistic) { [client, showId] in
                    try await client.setShowWatched(id: showId, watched: watched)
                }
            } catch {
                showError = true
            }
        }
    }

    private func firstUnwatched(in detail: ShowDetail) -> NextUp? {
        for season in detail.seasons {
            for item in season.episodes where !(item.progress?.isEffectivelyWatched ?? false) {
                return NextUp(
                    seasonId: season.season.id,
                    episodeId: item.episode.id,
                    seasonNumber: season.season.seasonNumber,
                    episodeNumber: item.episode.episodeNumber,
                    fileId: item.fileId,
                    startMs: 0,
                    inProgress: false,
                    available: item.available
                )
            }
        }
        return nil
    }
}

struct SeriesDetailLoadedView: View {
    let focusEpisode: UInt64?
    let detail: ShowDetail
    let isCompact: Bool
    let colorScheme: ColorScheme
    let moreActions: LibraryMoreActions
    let onPlay: (PlayerContext) -> Void
    let onSetWatched: (Bool) -> Void
    let onReconnect: () -> Void
    let onOpenFileInfo: () -> Void
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.dismiss) private var dismiss
    @State private var selectedSeasonId: UInt64
    @State private var scrolledPastHero = false
    @State private var showNavTitle = false
    @State private var regularWide = true
    @State private var regularRightScrolled = false
    @State private var seasonJumpToken = 0
    @State private var toast: ToastMessage?
    @Environment(AppModel.self) private var app: AppModel?
    /// Pictures of this page that turned out not to be had.
    @State private var gone: Set<ImageRef> = []
    @Environment(\.displayScale) private var displayScale

    /// The episode lit for a moment after the page opened at it.
    @State private var flashed: UInt64?

    init(
        focusEpisode: UInt64? = nil,
        detail: ShowDetail,
        isCompact: Bool,
        colorScheme: ColorScheme,
        moreActions: LibraryMoreActions,
        onPlay: @escaping (PlayerContext) -> Void,
        onSetWatched: @escaping (Bool) -> Void,
        onReconnect: @escaping () -> Void,
        onOpenFileInfo: @escaping () -> Void
    ) {
        self.focusEpisode = focusEpisode
        self.detail = detail
        self.isCompact = isCompact
        self.colorScheme = colorScheme
        self.moreActions = moreActions
        self.onPlay = onPlay
        self.onSetWatched = onSetWatched
        self.onReconnect = onReconnect
        self.onOpenFileInfo = onOpenFileInfo
        let focused = detail.seasons.first { $0.episodes.contains { $0.episode.id == focusEpisode } }
        _selectedSeasonId = State(initialValue: focused?.season.id ?? SeasonSelection.resolved(current: nil, in: detail))
    }

    private var isLightPhone: Bool { isCompact && colorScheme == .light }
    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var usesDarkBackdropPage: Bool { !isCompact && hasBackdrop }
    private var regularColorScheme: ColorScheme { usesDarkBackdropPage ? .dark : colorScheme }
    private var regularPalette: VeloxPalette { .palette(for: regularColorScheme) }

    private var selectedSeason: SeasonDetail? {
        detail.seasons.first(where: { $0.season.id == selectedSeasonId }) ?? detail.seasons.first
    }

    private var allEpisodes: [EpisodeWithProgress] {
        detail.seasons.flatMap(\.episodes)
    }

    private var allWatched: Bool {
        !allEpisodes.isEmpty && allEpisodes.allSatisfy { $0.progress?.isEffectivelyWatched ?? false }
    }

    private var navigationColorScheme: ColorScheme? {
        if isCompact {
            if scrolledPastHero {
                return colorScheme == .dark ? .dark : .light
            }
            if let backdrop {
                let light = colorScheme == .light
                let heroHeight = light ? VeloxMetrics.phoneHeroLightHeight : VeloxMetrics.phoneHeroHeight
                let endFraction: CGFloat = light ? 0.34 : 0.22
                return TopStripAnalyzer.phoneStatusScheme(
                    ref: backdrop,
                    scrimAlpha: light ? 0.5 : 0.42,
                    gradientHeight: heroHeight * endFraction,
                    stripHeight: VeloxWindow.safeAreaTop > 0 ? VeloxWindow.safeAreaTop : 54,
                    fallback: colorScheme
                )
            }
            return colorScheme == .dark ? .dark : .light
        }
        return regularColorScheme
    }

    private var backButtonColor: Color {
        if isCompact, colorScheme == .light, scrolledPastHero {
            return palette.text
        }
        if !isCompact, regularColorScheme == .light {
            return regularPalette.text
        }
        return Color(hex: 0xF3F1EC)
    }

    private var backButtonUsesDarkScrim: Bool {
        if isCompact {
            return colorScheme == .dark || !scrolledPastHero
        }
        return regularColorScheme == .dark
    }

    var body: some View {
        Group {
            if isCompact {
                compactLayout
            } else {
                GeometryReader { proxy in
                    let wide = VeloxMetrics.isWide(width: proxy.size.width, height: proxy.size.height)
                    regularLayout(wide: wide, size: proxy.size)
                        .onAppear { regularWide = wide }
                        .onChange(of: wide) { _, newValue in regularWide = newValue }
                }
                #if os(iOS)
                .ignoresSafeArea()
                #endif
            }
        }
        .veloxToast($toast, palette: palette)
        .environment(\.flashedEpisode, flashed)
        .task {
            guard let focusEpisode else { return }
            try? await Task.sleep(for: .milliseconds(450))
            withAnimation(reduceMotion ? nil : .easeIn(duration: 0.2)) { flashed = focusEpisode }
            try? await Task.sleep(for: .milliseconds(1800))
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.6)) { flashed = nil }
        }
        .onChange(of: detail.seasons.map(\.season.id)) { _, _ in
            selectedSeasonId = SeasonSelection.resolved(current: selectedSeasonId, in: detail)
        }
        #if os(iOS)
        .veloxStatusBarStyle(navigationColorScheme == .dark ? .lightContent : .darkContent)
        .preferredColorScheme(isCompact ? colorScheme : regularColorScheme)
        #endif
        .transparentSystemNavigationBar(colorScheme: navigationColorScheme)
        .hiddenTabBar()
        .navigationTitle("")
        .inlineNavigationTitle()
        .navigationBarBackButtonHidden(true)
        #if os(iOS)
        .background {
            SystemSwipeBack()
                .frame(width: 0, height: 0)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
        #endif
        .toolbar {
            VeloxBackToolbarItem(button: backButton)
            if isCompact && showNavTitle {
                ToolbarItem(placement: .principal) {
                    Text(verbatim: detail.show.title)
                        .veloxFont(.rowTitlePad)
                        .foregroundStyle(palette.text)
                        .lineLimit(1)
                        .accessibilityIdentifier("navTitle")
                }
                if detail.seasons.count > 1 {
                    ToolbarItem(placement: .primaryAction) {
                        Menu {
                            ForEach(detail.seasons, id: \.season.id) { season in
                                Button {
                                    selectSeason(season, fromNav: true)
                                } label: {
                                    if season.season.id == selectedSeasonId {
                                        Label(seasonName(season), systemImage: "checkmark")
                                    } else {
                                        Text(verbatim: seasonName(season))
                                    }
                                }
                            }
                        } label: {
                            HStack(spacing: 4) {
                                Text(verbatim: selectedSeason.map(seasonName) ?? "")
                                Image(systemName: "chevron.down")
                                    .font(.system(size: 11, weight: .semibold))
                            }
                            .veloxFont(.captionStrong)
                            .foregroundStyle(palette.text)
                        }
                        .accessibilityIdentifier("navSeasonMenu")
                    }
                }
            }
        }
    }

    private var backButton: VeloxBackButton {
        VeloxBackButton(
            color: backButtonColor, darkScrim: backButtonUsesDarkScrim, isCompact: isCompact
        ) { dismiss() }
    }

    private func seasonName(_ season: SeasonDetail) -> String {
        VeloxFormat.seasonDisplayName(number: season.season.seasonNumber, title: season.season.title, locale: locale)
    }

    private func selectSeason(_ season: SeasonDetail, fromNav: Bool) {
        selectedSeasonId = season.season.id
        if fromNav {
            seasonJumpToken += 1
        }
    }

    // MARK: Phone

    private var backdrop: ImageRef? { Artwork.present(detail.backdropImage, unless: gone) }
    private var poster: ImageRef? { Artwork.present(detail.posterImage, unless: gone) }
    private var hasBackdrop: Bool { backdrop != nil }
    private var hasPoster: Bool { poster != nil }
    private var pictures: DetailPictures { DetailPictures(backdrop: hasBackdrop, poster: hasPoster) }

    private func backdropPixels(width: CGFloat, height: CGFloat) -> Double {
        ArtworkRequest.pixels(frameWidth: width, frameHeight: height, aspect: 16 / 9, scale: displayScale)
    }

    private func compactPixels(_ width: CGFloat) -> Double {
        backdropPixels(width: width,
                       height: isLightPhone ? VeloxMetrics.phoneHeroLightHeight : VeloxMetrics.phoneHeroHeight)
    }

    private var compactHeroHeight: CGFloat {
        if !hasBackdrop { return 0 }
        return isLightPhone ? VeloxMetrics.phoneHeroLightHeight : VeloxMetrics.phoneHeroHeight
    }

    private var compactBodyTop: CGFloat {
        if !hasBackdrop { return 16 }
        if isLightPhone { return compactHeroHeight + 20 }
        return compactHeroHeight - VeloxMetrics.phoneBodyOverlap
    }

    private var compactLayout: some View {
        GeometryReader { root in
            let threshold = hasBackdrop ? max(60, compactHeroHeight - 120) : 80
            let titleThreshold = (hasBackdrop ? compactHeroHeight : 0) + 140
            let topInset = VeloxWindow.safeAreaTop > 0 ? VeloxWindow.safeAreaTop : 54
            let navBottom = topInset + 44
            ZStack(alignment: .top) {
                if hasBackdrop || hasPoster {
                    AmbientBackdrop(ref: backdrop ?? poster)
                } else {
                    PlainPageBackground(palette: palette)
                }
                ScrollViewReader { proxy in
                    ScrollView {
                        ZStack(alignment: .top) {
                            if hasBackdrop {
                                compactHero(pixels: compactPixels(root.size.width))
                            }
                            VStack(alignment: .leading, spacing: 0) {
                                seriesInfo(palette: palette, compact: true, availableWidth: root.size.width - VeloxMetrics.phoneHorizontal * 2)
                                synopsisView(palette: palette, compact: true)
                                episodeSection(palette: palette, compact: true)
                                    .overlay(alignment: .top) {
                                        Color.clear
                                            .frame(width: 1, height: 1)
                                            .offset(y: -(navBottom - 18))
                                            .id("episodeJumpAnchor")
                                    }
                            }
                            .padding(.horizontal, VeloxMetrics.phoneHorizontal)
                            .padding(.top, compactBodyTop)
                            .padding(.bottom, 48)
                        }
                    }
                    .onScrollGeometryChange(for: Bool.self) { geometry in
                        geometry.contentOffset.y + geometry.contentInsets.top > threshold
                    } action: { _, past in
                        if scrolledPastHero != past { scrolledPastHero = past }
                    }
                    .onScrollGeometryChange(for: Bool.self) { geometry in
                        geometry.contentOffset.y + geometry.contentInsets.top > titleThreshold
                    } action: { _, show in
                        if showNavTitle != show { showNavTitle = show }
                    }
                    .modifier(ScrollEdgeEffectModifier(active: false))
                    .modifier(HeroTopIgnoreModifier(ignores: hasBackdrop))
                    .task {
                        guard let focusEpisode else { return }
                        try? await Task.sleep(for: .milliseconds(350))
                        proxy.scrollTo(focusEpisode, anchor: .center)
                    }
                    .onChange(of: seasonJumpToken) { _, _ in
                        if reduceMotion {
                            proxy.scrollTo("episodeJumpAnchor", anchor: .top)
                        } else {
                            withAnimation(VeloxMotion.quick) {
                                proxy.scrollTo("episodeJumpAnchor", anchor: .top)
                            }
                        }
                    }
                }
                if scrolledPastHero {
                    TopScrollMask(palette: palette, topInset: topInset, plain: pictures.isPlain)
                }
            }
            .followArtwork(detail.backdropImage, pixels: compactPixels(root.size.width), gone: $gone)
            .followArtwork(hasBackdrop ? nil : detail.posterImage, pixels: 176 * displayScale, gone: $gone)
            .task(id: detail.backdropImage) {
                if let backdrop = detail.backdropImage {
                    await Artwork.facts.prepare(.topStrip, of: backdrop)
                }
            }
        }
    }

    private func compactHero(pixels: Double) -> some View {
        ZStack {
            if hasBackdrop {
                ArtworkView(ref: backdrop, palette: palette, pixels: pixels)
                    .frame(maxWidth: .infinity)
                    .frame(height: compactHeroHeight)
                    .mask(
                        LinearGradient(
                            stops: [
                                .init(color: .black, location: 0),
                                .init(color: .black, location: 0.62),
                                .init(color: .clear, location: 1)
                            ],
                            startPoint: .top,
                            endPoint: .bottom
                        )
                    )
            } else if hasPoster {
                Color.clear.frame(height: compactHeroHeight)
            }
            compactShade
        }
        .frame(height: compactHeroHeight)
        .clipped()
    }

    private var compactShade: some View {
        Group {
            if isLightPhone {
                ZStack {
                    LinearGradient(
                        colors: [Color(red: 10 / 255, green: 10 / 255, blue: 12 / 255).opacity(0.5), .clear],
                        startPoint: .top,
                        endPoint: UnitPoint(x: 0.5, y: 0.34)
                    )
                    LinearGradient(
                        stops: [
                            .init(color: Color(hex: 0xF5F3EF).opacity(0), location: 0.46),
                            .init(color: Color(hex: 0xF5F3EF).opacity(0.5), location: 0.78),
                            .init(color: Color(hex: 0xF5F3EF).opacity(0), location: 1)
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    )
                }
            } else {
                LinearGradient(
                    stops: [
                        .init(color: palette.background.opacity(0.42), location: 0),
                        .init(color: .clear, location: 0.22),
                        .init(color: .clear, location: 0.46),
                        .init(color: palette.background.opacity(0.50), location: 0.78),
                        .init(color: .clear, location: 1)
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
            }
        }
    }

    // MARK: Regular

    private var panelWidth: CGFloat {
        #if os(macOS)
        VeloxMetrics.seriesPanelMac
        #else
        VeloxMetrics.seriesPanelPad
        #endif
    }

    private func regularLayout(wide: Bool, size: CGSize) -> some View {
        let regPalette = regularPalette
        return ZStack(alignment: .topLeading) {
            if usesDarkBackdropPage {
                VeloxPalette.dark.background.ignoresSafeArea()
            } else if let poster {
                AmbientBackdrop(ref: poster)
            } else {
                regPalette.background.ignoresSafeArea()
            }
            #if os(macOS)
            if VeloxMetrics.usesMacDetailSingleScroll(width: size.width, height: size.height) {
                macScrollableSeriesLayout(size: size, palette: regPalette)
            } else if wide {
                HStack(spacing: 0) {
                    leftPanel(height: size.height, width: panelWidth, wide: true, palette: regPalette)
                    regularRightColumn(wide: true, size: size)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                VStack(spacing: 0) {
                    leftPanel(height: VeloxMetrics.seriesPortraitHero, width: size.width, wide: false, palette: regPalette)
                    regularRightColumn(wide: false, size: size)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            #else
            if wide {
                HStack(spacing: 0) {
                    leftPanel(height: size.height, width: panelWidth, wide: true, palette: regPalette)
                    regularRightColumn(wide: true, size: size)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                VStack(spacing: 0) {
                    leftPanel(height: VeloxMetrics.seriesPortraitHero, width: size.width, wide: false, palette: regPalette)
                    regularRightColumn(wide: false, size: size)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            #endif
        }
        .frame(width: size.width, height: size.height)
        #if os(iOS)
        .ignoresSafeArea()
        #endif
        .followArtwork(detail.backdropImage, pixels: regularHeroPixels(wide: wide, size: size), gone: $gone)
    }

    /// The pixels of the backdrop in the panel beside or above the episodes.
    private func regularHeroPixels(wide: Bool, size: CGSize) -> Double {
        #if os(macOS)
        if VeloxMetrics.usesMacDetailSingleScroll(width: size.width, height: size.height) {
            return backdropPixels(width: size.width, height: min(440, max(320, size.height * 0.55)))
        }
        #endif
        return wide
            ? backdropPixels(width: panelWidth, height: size.height)
            : backdropPixels(width: size.width, height: VeloxMetrics.seriesPortraitHero)
    }

    #if os(macOS)
    private func macScrollableSeriesLayout(size: CGSize, palette panelPalette: VeloxPalette) -> some View {
        let heroHeight: CGFloat = min(440, max(320, size.height * 0.55))
        return ScrollViewReader { proxy in
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                leftPanel(height: heroHeight, width: size.width, wide: false, palette: panelPalette)
                VStack(alignment: .leading, spacing: 0) {
                    seasonPicker(palette: panelPalette, compact: false)
                        .padding(.top, 20)
                        .padding(.bottom, 8)
                    EpisodeRows(
                        episodes: selectedSeason?.episodes ?? [],
                        showBackdrop: backdrop,
                        palette: panelPalette,
                        compact: false,
                        onPlay: playEpisode
                    )
                    .id(selectedSeasonId)
                }
                .padding(.horizontal, 40)
                .padding(.bottom, 48)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollIndicators(.automatic)
        .defaultScrollAnchor(.top)
        .task {
            guard let focusEpisode else { return }
            try? await Task.sleep(for: .milliseconds(350))
            proxy.scrollTo(focusEpisode, anchor: .center)
        }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
    #endif

    private func leftPanel(height: CGFloat, width: CGFloat, wide: Bool, palette panelPalette: VeloxPalette) -> some View {
        let atTop = wide && pictures.titleAtTop
        return ZStack(alignment: .bottomLeading) {
            if let backdrop {
                ArtworkView(ref: backdrop, palette: .dark, pixels: backdropPixels(width: width, height: height))
                    .frame(width: width, height: height)
                    .clipped()
                if wide {
                    LinearGradient(
                        stops: [
                            .init(color: Color(hex: 0x0A0A0C).opacity(0), location: 0.58),
                            .init(color: Color(hex: 0x0A0A0C), location: 0.98)
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    )
                }
                LinearGradient(
                    stops: [
                        .init(color: Color(hex: 0x0A0A0C).opacity(0.42), location: 0),
                        .init(color: Color(hex: 0x0A0A0C).opacity(0), location: 0.26),
                        .init(color: Color(hex: 0x0A0A0C).opacity(0.10), location: 0.40),
                        .init(color: Color(hex: 0x0A0A0C).opacity(0.80), location: 0.80),
                        .init(color: Color(hex: 0x0A0A0C), location: 0.98)
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
                VStack(spacing: 0) {
                    TopStatusScrim(ref: backdrop, height: 110, maxOpacity: 0.6)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
            GeometryReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        seriesInfo(palette: panelPalette, compact: false, availableWidth: width - (wide ? 48 : 40) - 40)
                        synopsisView(palette: panelPalette, compact: false)
                    }
                    .padding(.leading, wide ? 48 : 40)
                    .padding(.trailing, 40)
                    .padding(.top, atTop ? plainColumnsTop : 0)
                    .padding(.bottom, 44)
                    .frame(minHeight: proxy.size.height, alignment: atTop ? .top : .bottom)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .scrollIndicators(.hidden)
                .modifier(TopScrollEdgeHidden(hidden: atTop))
            }
        }
        .frame(width: width, height: height)
        .clipped()
    }

    /// Where both columns start without a big picture: below the back button.
    private var plainColumnsTop: CGFloat {
        #if os(macOS)
        52
        #else
        (VeloxWindow.safeAreaTop > 0 ? VeloxWindow.safeAreaTop : 24) + 56
        #endif
    }

    private func regularRightColumn(wide: Bool, size: CGSize) -> some View {
        let leadingInset: CGFloat = wide ? 28 : 40
        let safeTop = VeloxWindow.safeAreaTop > 0 ? VeloxWindow.safeAreaTop : 24
        let regPalette = regularPalette
        return ZStack(alignment: .top) {
            EpisodeList(
                episodes: selectedSeason?.episodes ?? [],
                showBackdrop: backdrop,
                palette: regPalette,
                compact: false,
                currentEpisodeId: focusEpisode ?? currentEpisode(in: selectedSeason)?.episode.id,
                scrollCoordinateSpace: "episodeScrollPad",
                autoScroll: true,
                leadingInset: leadingInset,
                trailingInset: 40,
                headerTopPadding: wide ? (pictures.titleAtTop ? plainColumnsTop : 52) : 20,
                onScrolledPastTop: wide ? { scrolled in
                    if regularRightScrolled != scrolled { regularRightScrolled = scrolled }
                } : nil,
                onPlay: playEpisode
            ) {
                seasonPicker(palette: regPalette, compact: false)
                    .padding(.bottom, 8)
            }
            .id(selectedSeasonId)
            if wide && regularRightScrolled {
                TopScrollMask(palette: regPalette, topInset: safeTop)
            }
        }
    }

    // MARK: Info

    private func seriesInfo(palette: VeloxPalette, compact: Bool, availableWidth: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if !hasBackdrop, let poster, compact {
                ZStack {
                    ArtworkView(ref: poster, palette: palette, pixels: 176 * displayScale, aspect: 2 / 3)
                        .frame(width: 176, height: 264)
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .shadow(color: .black.opacity(0.4), radius: 18, x: 0, y: 10)
                    Color.clear
                        .frame(width: 176, height: 264)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(Text(verbatim: detail.show.title))
                        .accessibilityIdentifier("posterCard")
                }
                .padding(.leading, max(0, (availableWidth - 176) / 2))
                .padding(.bottom, 16)
            }
            TitleLockup(
                title: detail.show.title,
                originalTitle: detail.show.originalTitle,
                titleLogoImage: detail.titleLogoImage,
                palette: palette,
                style: compact ? .phoneHero : .padHero,
                shadow: !(compact && colorScheme == .light) && !(palette.isLight),
                accessibilityIdentifier: "detailTitle",
                availableWidth: availableWidth
            )
            MetaLine(parts: metaParts, palette: palette)
                .padding(.top, 6)
            if !detail.badges.isEmpty {
                QualityBadges(badges: detail.badges, palette: palette)
                    .padding(.top, 8)
            }
            resumeButton(palette: palette, compact: compact)
                .padding(.top, 18)
            if allOffline {
                OfflineNote(text: offlineNoteText, palette: palette)
                    .padding(.top, 14)
            }
            actionsRow(palette: palette, compact: compact)
                .padding(.top, 14)
        }
    }

    private func synopsisView(palette: VeloxPalette, compact: Bool) -> some View {
        Group {
            if let overview = detail.show.overview, !overview.isEmpty {
                CollapsibleSynopsis(text: overview, palette: palette)
                    .padding(.top, 18)
            }
        }
    }

    private var metaParts: [String] {
        var parts: [String] = []
        if let year = detail.show.year { parts.append(String(year)) }
        parts.append(contentsOf: detail.show.genres)
        parts.append(VeloxFormat.seasonCount(detail.seasons.count, locale: locale))
        return parts
    }

    private var allOffline: Bool {
        !allEpisodes.isEmpty && allEpisodes.allSatisfy { !$0.available }
    }

    private var offlineSourcesText: String {
        var seen = Set<String>()
        var names: [String] = []
        for item in allEpisodes {
            if let name = item.sourceName, !name.isEmpty, seen.insert(name).inserted {
                names.append(name)
            }
        }
        return names.isEmpty ? "" : names.joined(separator: "、")
    }

    private var offlineNoteText: String {
        let sources = offlineSourcesText
        if let next = detail.nextUp, next.inProgress {
            let template = L10n.template("detail.offlineNoteResume", locale: locale)
            return String(format: template, locale: locale, sources, VeloxFormat.clock(milliseconds: next.startMs))
        }
        let template = L10n.template("detail.offlineNote", locale: locale)
        return String(format: template, locale: locale, sources)
    }

    private var resumeTarget: ResumeTarget? {
        if let next = detail.nextUp {
            let episode = allEpisodes.first(where: { $0.episode.id == next.episodeId })
            let sameSeason = next.seasonId == selectedSeasonId
            let label: String
            if next.inProgress {
                if sameSeason {
                    label = VeloxFormat.resumeEpisode(next.episodeNumber, locale: locale)
                } else if next.seasonNumber == 0 {
                    label = VeloxFormat.resumeEpisode(next.episodeNumber, locale: locale)
                } else {
                    label = VeloxFormat.resumeSeasonEpisode(season: next.seasonNumber, episode: next.episodeNumber, locale: locale)
                }
            } else if !sameSeason {
                label = VeloxFormat.seasonEpisode(season: next.seasonNumber, episode: next.episodeNumber, locale: locale)
            } else {
                label = VeloxFormat.playEpisode(next.episodeNumber, locale: locale)
            }
            return ResumeTarget(
                label: label,
                startMs: next.startMs,
                episodeTitle: episode?.episode.title ?? "",
                available: next.available,
                fileId: next.fileId,
                episodeId: next.episodeId
            )
        }
        guard let first = allEpisodes.first else { return nil }
        if allWatched {
            return ResumeTarget(
                label: VeloxFormat.replayEpisode(first.episode.episodeNumber, locale: locale),
                startMs: 0,
                episodeTitle: first.episode.title,
                available: first.available,
                fileId: first.fileId,
                episodeId: first.episode.id
            )
        }
        return nil
    }

    private struct ResumeTarget {
        let label: String
        let startMs: UInt64
        let episodeTitle: String
        let available: Bool
        let fileId: UInt64?
        let episodeId: UInt64
    }

    private func resumeButton(palette: VeloxPalette, compact: Bool) -> some View {
        let target = resumeTarget
        let enabled = allOffline || (target?.available ?? false)
        let displayLabel: String = {
            if allOffline { return L10n.string("detail.reconnect", locale: locale) }
            if target == nil || !(target?.available ?? false) { return L10n.string("detail.sourceOffline", locale: locale) }
            return target?.label ?? L10n.string("detail.play", locale: locale)
        }()
        return Button {
            if allOffline {
                toast = ToastMessage(L10n.string("detail.reconnecting", locale: locale), kind: .progress)
                onReconnect()
                return
            }
            guard let target, target.available else { return }
            play(target)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: allOffline ? "arrow.triangle.2.circlepath" : (enabled ? "play.fill" : "wifi.slash"))
                    .font(.system(size: 18, weight: .semibold))
                Text(verbatim: displayLabel)
                    .veloxFont(.button)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            .foregroundStyle(enabled ? VeloxPalette.lampInk : palette.dimText)
            .padding(.horizontal, 26)
            .padding(.vertical, 12)
            .frame(maxWidth: compact ? .infinity : nil)
            .frame(minHeight: 52)
            .modifier(LampPlayButtonModifier(palette: palette, compact: compact, isEnabled: enabled))
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .accessibilityIdentifier("seriesPlayButton")
        .accessibilityValue(Text(verbatim: displayLabel))
    }

    private func play(_ target: ResumeTarget) {
        guard let item = allEpisodes.first(where: { $0.episode.id == target.episodeId }),
              !refusesEmpty(item),
              let context = PlayerContext.episode(item, of: detail.show, startMs: target.startMs, locale: locale)
        else { return }
        onPlay(context)
    }

    private func actionsRow(palette: VeloxPalette, compact: Bool) -> some View {
        let accessibility = dynamicTypeSize.isAccessibilitySize
        return Group {
            if accessibility {
                VStack(spacing: 4) { actionButtons(palette: palette) }
            } else {
                HStack(spacing: compact ? 0 : 20) {
                    actionButtons(palette: palette)
                    if !compact { Spacer(minLength: 0) }
                }
            }
        }
    }

    @ViewBuilder
    private func actionButtons(palette: VeloxPalette) -> some View {
        DetailActionButton(
            systemName: allWatched ? "checkmark.circle.fill" : "checkmark",
            titleKey: allWatched ? "detail.markUnwatched" : "detail.markWatched",
            palette: palette,
            accessibilityIdentifier: "seriesMarkWatchedButton",
            fillWidth: isCompact,
            minWidth: isCompact ? nil : 58
        ) {
            onSetWatched(!allWatched)
        }
        .frame(maxWidth: isCompact ? .infinity : nil)

        if !allEpisodes.isEmpty {
            LibraryMoreMenu(
                hasFileInfo: allEpisodes.contains(where: { $0.file != nil }),
                palette: palette,
                fillWidth: isCompact,
                minWidth: isCompact ? nil : 58,
                onRematch: moreActions.rematch,
                onFileInfo: onOpenFileInfo,
                onShowInSource: moreActions.showInSource
            )
            .frame(maxWidth: isCompact ? .infinity : nil)
        }
    }

    @ViewBuilder
    private func seasonPicker(palette: VeloxPalette, compact: Bool) -> some View {
        let seasons = detail.seasons
        if seasons.count == 1, let season = seasons.first {
            Text(verbatim: seasonName(season))
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
                .accessibilityIdentifier("seasonPicker")
        } else if seasons.count <= 4 && !seasons.isEmpty {
            HStack(spacing: 0) {
                ForEach(seasons, id: \.season.id) { season in
                    let isSelected = season.season.id == selectedSeasonId
                    Button {
                        selectSeason(season, fromNav: false)
                    } label: {
                        Text(verbatim: seasonName(season))
                            .veloxFont(.rowTitle)
                            .foregroundStyle(palette.text)
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .background(
                                isSelected ? palette.segmentSelected : Color.clear,
                                in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("seasonButton-\(season.season.seasonNumber)")
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
            .padding(3)
            .background(palette.segmentBackground, in: RoundedRectangle(cornerRadius: VeloxRadius.segment, style: .continuous))
            .frame(width: 300)
            .accessibilityIdentifier("seasonPicker")
        } else if !seasons.isEmpty {
            Menu {
                ForEach(seasons, id: \.season.id) { season in
                    Button {
                        selectSeason(season, fromNav: false)
                    } label: {
                        if season.season.id == selectedSeasonId {
                            Label(seasonName(season), systemImage: "checkmark")
                        } else {
                            Text(verbatim: seasonName(season))
                        }
                    }
                }
            } label: {
                HStack(spacing: 6) {
                    Text(verbatim: selectedSeason.map(seasonName) ?? "")
                        .veloxFont(.rowTitle)
                        .foregroundStyle(palette.text)
                        .lineLimit(1)
                    Image(systemName: "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.dimText)
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 44)
                .background(palette.segmentBackground, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .accessibilityIdentifier("seasonPicker")
        }
    }

    /// Says so and stops when the episode's file has nothing in it. A server
    /// that does not give a size reads as zero, so its files are let through.
    private func refusesEmpty(_ item: EpisodeWithProgress) -> Bool {
        guard let file = item.file, file.metadata.sizeBytes == 0,
              app?.sources.isServer(file.sourceId) != true
        else { return false }
        toast = ToastMessage(SourcesStrings(locale: locale)("toast.empty"), kind: .problem)
        return true
    }

    private func playEpisode(_ item: EpisodeWithProgress) {
        guard item.available else {
            toast = ToastMessage(L10n.string("detail.offlineUnavailable", locale: locale), kind: .problem)
            return
        }
        guard !refusesEmpty(item) else { return }
        let start = PlaybackRule.resumeStart(
            positionMs: item.progress?.positionMs,
            durationMs: item.progress?.durationMs ?? item.episode.runtimeMs ?? 0
        )
        if let context = PlayerContext.episode(item, of: detail.show, startMs: start, locale: locale) {
            onPlay(context)
        }
    }

    private func currentEpisode(in season: SeasonDetail?) -> EpisodeWithProgress? {
        guard let season else { return nil }
        if let next = detail.nextUp, next.seasonId == season.season.id,
           let match = season.episodes.first(where: { $0.episode.id == next.episodeId }) {
            return match
        }
        return season.episodes.first(where: { item in
            guard let progress = item.progress else { return false }
            return progress.positionMs > 0 && !progress.isEffectivelyWatched
        })
    }

    private func episodeSection(palette: VeloxPalette, compact: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            seasonPicker(palette: palette, compact: compact)
                .padding(.top, 26)
                .padding(.bottom, 6)
            EpisodeRows(
                episodes: selectedSeason?.episodes ?? [],
                showBackdrop: backdrop,
                palette: palette,
                compact: compact,
                onPlay: playEpisode
            )
        }
        .id("episodeSection")
    }
}

struct EpisodeRows: View {
    let episodes: [EpisodeWithProgress]
    let showBackdrop: ImageRef?
    let palette: VeloxPalette
    let compact: Bool
    let onPlay: (EpisodeWithProgress) -> Void

    private var boxes: Bool {
        DetailPictures.showsEpisodeBoxes(
            stills: episodes.map { Artwork.present($0.stillImage) != nil }, backdrop: showBackdrop != nil)
    }

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(episodes, id: \.episode.id) { item in
                EpisodeRow(
                    item: item,
                    showBackdrop: showBackdrop,
                    palette: palette,
                    compact: compact,
                    showsBox: boxes,
                    onPlay: { onPlay(item) }
                )
                .id(item.episode.id)
            }
        }
    }
}

struct EpisodeList<Header: View>: View {
    let episodes: [EpisodeWithProgress]
    let showBackdrop: ImageRef?
    let palette: VeloxPalette
    let compact: Bool
    let currentEpisodeId: UInt64?
    let scrollCoordinateSpace: String
    let autoScroll: Bool
    let leadingInset: CGFloat
    let trailingInset: CGFloat
    let headerTopPadding: CGFloat
    let header: Header
    let onScrolledPastTop: ((Bool) -> Void)?
    let onPlay: (EpisodeWithProgress) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var viewportHeight: CGFloat = 0
    @State private var didScroll = false

    init(
        episodes: [EpisodeWithProgress],
        showBackdrop: ImageRef?,
        palette: VeloxPalette,
        compact: Bool,
        currentEpisodeId: UInt64?,
        scrollCoordinateSpace: String,
        autoScroll: Bool,
        leadingInset: CGFloat = 0,
        trailingInset: CGFloat = 0,
        headerTopPadding: CGFloat = 0,
        onScrolledPastTop: ((Bool) -> Void)? = nil,
        onPlay: @escaping (EpisodeWithProgress) -> Void = { _ in },
        @ViewBuilder header: () -> Header
    ) {
        self.episodes = episodes
        self.showBackdrop = showBackdrop
        self.palette = palette
        self.compact = compact
        self.currentEpisodeId = currentEpisodeId
        self.scrollCoordinateSpace = scrollCoordinateSpace
        self.autoScroll = autoScroll
        self.leadingInset = leadingInset
        self.trailingInset = trailingInset
        self.headerTopPadding = headerTopPadding
        self.header = header()
        self.onScrolledPastTop = onScrolledPastTop
        self.onPlay = onPlay
    }

    private var boxes: Bool {
        DetailPictures.showsEpisodeBoxes(
            stills: episodes.map { Artwork.present($0.stillImage) != nil }, backdrop: showBackdrop != nil)
    }

    var body: some View {
        ScrollViewReader { proxy in
            GeometryReader { viewport in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        header
                            .padding(.top, headerTopPadding)
                        ForEach(episodes, id: \.episode.id) { item in
                            EpisodeRow(
                                item: item,
                                showBackdrop: showBackdrop,
                                palette: palette,
                                compact: compact,
                                showsBox: boxes,
                                onPlay: { onPlay(item) }
                            )
                            .id(item.episode.id)
                        }
                    }
                    .padding(.leading, compact ? 0 : leadingInset)
                    .padding(.trailing, compact ? 0 : trailingInset)
                    .padding(.bottom, 40)
                }
                .coordinateSpace(name: scrollCoordinateSpace)
                .modifier(ScrollEdgeEffectModifier(active: false))
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    geometry.contentOffset.y + geometry.contentInsets.top > 8
                } action: { _, past in
                    onScrolledPastTop?(past)
                }
                .onAppear { viewportHeight = viewport.size.height }
                .onChange(of: viewport.size.height) { _, newValue in viewportHeight = newValue }
            }
            .task(id: "\(scrollCoordinateSpace)-\(episodes.first?.episode.id ?? 0)-\(currentEpisodeId ?? 0)") {
                guard autoScroll, !didScroll, let currentEpisodeId,
                      let index = episodes.firstIndex(where: { $0.episode.id == currentEpisodeId }) else { return }
                for _ in 0..<10 {
                    try? await Task.sleep(for: .milliseconds(50))
                    if viewportHeight > 0 { break }
                }
                let estimatedRowHeight: CGFloat = boxes ? (compact ? 96 : 128) : 52
                let visibleRows = max(1, Int(viewportHeight / estimatedRowHeight))
                let isVisible = index < visibleRows
                if !isVisible {
                    if reduceMotion {
                        proxy.scrollTo(currentEpisodeId, anchor: .center)
                    } else {
                        withAnimation(VeloxMotion.quick) {
                            proxy.scrollTo(currentEpisodeId, anchor: .center)
                        }
                    }
                }
                didScroll = true
            }
        }
        .onAppear { didScroll = false }
        .onChange(of: episodes.first?.episode.id) { _, _ in didScroll = false }
    }
}

extension EnvironmentValues {
    @Entry var flashedEpisode: UInt64? = nil
}

struct EpisodeRow: View {
    let item: EpisodeWithProgress
    let showBackdrop: ImageRef?
    let palette: VeloxPalette
    let compact: Bool
    let showsBox: Bool
    let onPlay: () -> Void
    @Environment(\.flashedEpisode) private var flashedEpisode
    @Environment(\.locale) private var locale
    @Environment(\.displayScale) private var displayScale

    private var progress: PlaybackProgress? { item.progress }
    private var isInProgress: Bool { PlaybackRule.isInProgress(progress) }
    private var isDone: Bool { PlaybackRule.isFinished(progress) }
    private var isCurrent: Bool { isInProgress }

    private var thumbWidth: CGFloat {
        compact ? VeloxMetrics.episodeThumbPhone : VeloxMetrics.episodeThumbPad
    }

    var body: some View {
        Button(action: onPlay) {
            HStack(spacing: 14) {
                if showsBox { thumbnail }
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: VeloxFormat.episodeTitle(number: item.episode.episodeNumber, title: item.episode.title, locale: locale))
                        .veloxFont(compact ? .episodeTitle : .rowTitlePad)
                        .foregroundStyle(titleColor)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                        .accessibilityIdentifier("episodeTitle-\(item.episode.episodeNumber)")
                    if showsBox { status }
                    if !compact, let overview = item.episode.overview, !overview.isEmpty {
                        Text(verbatim: overview)
                            .veloxFont(.caption)
                            .foregroundStyle(palette.dimText)
                            .lineLimit(3)
                            .multilineTextAlignment(.leading)
                            .padding(.top, 2)
                    }
                    if !showsBox, let progress, isInProgress {
                        progressBar(progress, track: palette.text.opacity(0.14))
                            .padding(.top, 4)
                    }
                }
                Spacer(minLength: 0)
                if !showsBox { status }
                if isDone {
                    Image(systemName: "checkmark")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.dimText)
                        .frame(width: 20)
                        .accessibilityHidden(true)
                }
            }
            .padding(.vertical, showsBox ? 10 : 12)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .background {
                RoundedRectangle(cornerRadius: VeloxRadius.card, style: .continuous)
                    .fill(palette.lamp.opacity(flashedEpisode == item.episode.id ? 0.2 : 0))
                    .padding(.horizontal, -8)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("episodeRow-\(item.episode.id)")
    }

    private var status: some View {
        Text(verbatim: statusText)
            .veloxFont(.episodeStatus)
            .foregroundStyle(palette.dimText)
            .lineLimit(1)
            .accessibilityIdentifier("episodeStatus-\(item.episode.episodeNumber)")
    }

    private func progressBar(_ progress: PlaybackProgress, track: Color) -> some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                track
                LinearGradient(
                    colors: [palette.lamp.opacity(0.35), palette.lamp],
                    startPoint: .leading,
                    endPoint: .trailing
                )
                .frame(width: proxy.size.width * progress.ratio)
            }
        }
        .frame(height: 3)
    }

    private var titleColor: Color {
        if isCurrent { return palette.lampText }
        if isDone { return palette.dimText }
        return palette.text
    }

    private var statusText: String {
        var base = ""
        if let progress, isInProgress {
            base = VeloxFormat.remainingText(milliseconds: progress.remainingMs, locale: locale)
        } else if isDone {
            base = L10n.string("series.watched", locale: locale)
        } else if let runtime = item.episode.runtimeMs {
            base = VeloxFormat.durationText(milliseconds: runtime, locale: locale)
        }
        return base
    }

    /// Stands in for a still: a part of the show's backdrop, a different one
    /// for each episode.
    private func backdropCrop(number: Int, height: CGFloat) -> some View {
        ArtworkView(ref: showBackdrop, palette: palette, pixels: thumbWidth * 1.25 * displayScale)
            .frame(width: thumbWidth, height: height)
            .scaleEffect(1.25)
            .offset(x: CGFloat((number * 37) % 30 - 15), y: CGFloat((number * 23) % 20 - 10))
            .clipped()
    }

    private var thumbnail: some View {
        let height = thumbWidth * 9 / 16
        let number = Int(item.episode.episodeNumber)
        let still = Artwork.present(item.stillImage)
        let hasArtwork = still != nil || showBackdrop != nil
        return ZStack(alignment: .bottomLeading) {
            if !hasArtwork && palette.isLight {
                Color.black.opacity(0.05)
            } else {
                palette.raisedSurface
            }
            switch DetailPictures.episodePicture(still: still != nil, backdrop: showBackdrop != nil) {
            case .still:
                ArtworkView(ref: still, palette: palette, pixels: thumbWidth * displayScale) {
                    backdropCrop(number: number, height: height)
                }
                .frame(width: thumbWidth, height: height)
                .clipped()
            case .backdrop:
                backdropCrop(number: number, height: height)
            case .number:
                Text(verbatim: "\(number)")
                    .font(.system(size: compact ? 20 : 26, weight: .semibold))
                    .monospacedDigit()
                    .foregroundStyle(palette.dimText.opacity(0.55))
                    .frame(width: thumbWidth, height: height)
                    .accessibilityHidden(true)
            }
            if let progress, isInProgress {
                progressBar(progress, track: Color.white.opacity(0.24))
            }
        }
        .frame(width: thumbWidth, height: height)
        .clipShape(RoundedRectangle(cornerRadius: VeloxRadius.episodeThumb, style: .continuous))
        .opacity(item.available ? 1 : 0.45)
        .accessibilityIdentifier("episodeThumb")
    }
}
