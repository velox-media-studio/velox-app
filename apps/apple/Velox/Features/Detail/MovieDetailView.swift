import SwiftUI

struct MovieDetailScreen: View {
    @Environment(AppModel.self) private var app: AppModel?
    let movieId: UInt64
    let initiallyShowQuality: Bool
    let zoomNamespace: Namespace.ID
    let moreActions: LibraryMoreActions
    let onPlay: (PlayerContext) -> Void
    let client: any LibraryClient
    let browse: any LibraryBrowseClient
    @State private var model: MovieDetailModel
    @State private var showQuality = false
    @State private var selectedVersionFileId: UInt64?
    /// The version the user tapped, as opposed to the one the page starts on.
    @State private var pickedVersionFileId: UInt64?
    @State private var selectedQualityId: String = "original"
    @State private var scrolledPastHero = false
    @State private var showError = false
    @State private var showFileInfo = false
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride
    @Environment(\.horizontalSizeClass) private var sizeClass
    @Environment(\.dismiss) private var dismiss
    private var colorScheme: ColorScheme { appearanceOverride ?? systemColorScheme }

    init(
        movieId: UInt64,
        client: any LibraryClient,
        browse: any LibraryBrowseClient,
        initiallyShowQuality: Bool,
        zoomNamespace: Namespace.ID,
        moreActions: LibraryMoreActions = LibraryMoreActions(),
        onPlay: @escaping (PlayerContext) -> Void
    ) {
        self.movieId = movieId
        self.client = client
        self.browse = browse
        self.initiallyShowQuality = initiallyShowQuality
        self.zoomNamespace = zoomNamespace
        self.moreActions = moreActions
        self.onPlay = onPlay
        _model = State(initialValue: MovieDetailModel(client: client, movieId: movieId))
    }

    private var isCompact: Bool { sizeClass == .compact }
    private var schemePalette: VeloxPalette { .palette(for: colorScheme) }

    private var backButton: VeloxBackButton {
        VeloxBackButton(
            color: backButtonColor, darkScrim: backButtonUsesDarkScrim, isCompact: isCompact
        ) { dismiss() }
    }

    private var loadedDetail: MovieDetail? {
        if case .loaded(let detail) = model.state { return detail }
        return nil
    }

    var body: some View {
        content
            .background(isCompact ? schemePalette.background : VeloxPalette.dark.background)
            .overlay(alignment: .top) {
                if isCompact && scrolledPastHero {
                    TopScrollMask(palette: schemePalette)
                }
            }
            #if os(iOS)
            .veloxStatusBarStyle(navigationColorScheme == .dark ? .lightContent : .darkContent)
            .preferredColorScheme(isCompact ? colorScheme : .dark)
            #endif
            .transparentSystemNavigationBar(colorScheme: navigationColorScheme)
            .hiddenTabBar()
            .inlineNavigationTitle()
            .navigationTitle("")
            .navigationBarBackButtonHidden(true)
            .toolbar {
                VeloxBackToolbarItem(button: backButton)
            }
            #if os(iOS)
            .background {
                SystemSwipeBack()
                    .frame(width: 0, height: 0)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
            #endif
            .sidebarHidden(isCompact ? false : true)
            .task(id: loadedDetail?.backdropImage) {
                if isCompact, let backdrop = loadedDetail?.backdropImage {
                    await Artwork.facts.prepare(.topStrip, of: backdrop)
                }
            }
            .task {
                if initiallyShowQuality {
                    showQuality = true
                }
                await model.loadIfNeeded()
                if let detail = loadedDetail {
                    configureSelection(for: detail)
                }
            }
            .task {
                await model.follow(browse.updates())
            }
            .onChange(of: loadedDetail) { _, detail in
                if let detail {
                    configureSelection(for: detail)
                }
            }
            .sheet(isPresented: $showFileInfo) {
                if case .loaded(let detail) = model.state, let version = selectedVersion(in: detail) {
                    LibraryFileInfoSheet(
                        client: client,
                        fileId: version.file.id,
                        fileName: app?.sources.shownFile(version.file, title: detail.movie.title).name ?? "",
                        folder: app?.sources.shownFile(version.file, title: detail.movie.title).folder ?? "",
                        sourceName: version.sourceName,
                        metadata: version.file.metadata
                    )
                    .environment(\.veloxAppearance, isCompact ? colorScheme : .dark)
                    .preferredColorScheme(isCompact ? colorScheme : .dark)
                }
            }
            .alert(Text("common.error.title"), isPresented: $showError) {
                Button(role: .cancel) {} label: { Text("common.close") }
            } message: {
                Text("common.error.message")
            }
            .onKeyPress(.escape) {
                if showQuality {
                    showQuality = false
                    return .handled
                }
                return .ignored
            }
    }

    private var navigationColorScheme: ColorScheme? {
        if isCompact {
            if scrolledPastHero {
                return colorScheme == .dark ? .dark : .light
            }
            if case .loaded(let detail) = model.state, let backdrop = Artwork.present(detail.backdropImage) {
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
        return .dark
    }

    private var backButtonColor: Color {
        if isCompact {
            if colorScheme == .dark { return Color(hex: 0xF3F1EC) }
            return scrolledPastHero ? schemePalette.text : Color(hex: 0xF3F1EC)
        }
        return Color(hex: 0xF3F1EC)
    }

    private var backButtonUsesDarkScrim: Bool {
        if isCompact {
            return colorScheme == .dark || !scrolledPastHero
        }
        return true
    }

    @ViewBuilder
    private var content: some View {
        switch model.state {
        case .idle, .loading:
            LoadingStateView(palette: schemePalette)
        case .failed:
            FailureStateView(palette: schemePalette) {
                Task { await model.retry() }
            }
        case .removed:
            RemovedStateView(palette: isCompact ? schemePalette : .dark) { dismiss() }
        case .loaded(let detail):
            MovieDetailLoadedView(
                detail: detail,
                showQuality: $showQuality,
                selectedVersionFileId: $selectedVersionFileId,
                pickedVersionFileId: $pickedVersionFileId,
                selectedQualityId: $selectedQualityId,
                scrolledPastHero: $scrolledPastHero,
                moreActions: moreActions,
                palette: isCompact ? schemePalette : .dark,
                isCompact: isCompact,
                onPlay: onPlay,
                onSetWatched: { watched in setWatched(watched) },
                onReconnect: { Task { await browse.retryOffline() } },
                onOpenFileInfo: { showFileInfo = true }
            )
        }
    }

    private func configureSelection(for detail: MovieDetail) {
        let resolved: UInt64?
        if selectedVersionFileId == nil {
            resolved = VersionSelection.preferredInitialId(versions: detail.versions, progressFileId: detail.progress?.fileId)
        } else {
            resolved = VersionSelection.resolvedVersionId(
                versions: detail.versions,
                progressFileId: detail.progress?.fileId,
                currentId: selectedVersionFileId
            )
        }
        selectedVersionFileId = resolved
        if let selected = selectedVersion(in: detail) {
            let qualities = effectiveQualities(for: selected)
            if !qualities.contains(where: { $0.id == selectedQualityId }) {
                selectedQualityId = qualities.first?.id ?? "original"
            }
        }
    }

    private func selectedVersion(in detail: MovieDetail) -> MovieVersion? {
        let id = VersionSelection.resolvedVersionId(
            versions: detail.versions,
            progressFileId: detail.progress?.fileId,
            currentId: selectedVersionFileId
        )
        if let id, let version = detail.versions.first(where: { $0.file.id == id }) {
            return version
        }
        return VersionSelection.bestAvailable(in: detail.versions) ?? detail.versions.first
    }

    private func effectiveQualities(for version: MovieVersion) -> [MediaQuality] {
        let offered = ServerQualityRules.offered(version.qualities, kind: app?.sources.kind(of: version.file.sourceId))
        if offered.isEmpty {
            return [MediaQuality(id: "original", bitrateMbps: 0, labelKey: nil, directPlay: true)]
        }
        return offered
    }

    private func setWatched(_ watched: Bool) {
        guard case .loaded(let old) = model.state else { return }
        var optimistic = old
        if watched {
            let duration = old.movie.runtimeMs ?? 0
            let fileId = selectedVersion(in: old)?.file.id ?? old.progress?.fileId
            optimistic.progress = PlaybackProgress(positionMs: duration, durationMs: duration, watched: true, fileId: fileId)
            for index in optimistic.versions.indices {
                optimistic.versions[index].resumePositionMs = 0
            }
        } else {
            optimistic.progress = nil
            for index in optimistic.versions.indices {
                optimistic.versions[index].resumePositionMs = 0
            }
        }
        Task {
            do {
                try await model.write(optimistic) { [client, movieId] in
                    try await client.setMovieWatched(id: movieId, watched: watched)
                }
            } catch {
                showError = true
            }
        }
    }

    static func fileName(_ locator: String) -> String {
        locator.split(separator: "/").last.map(String.init) ?? locator
    }

    static func parentPath(_ locator: String) -> String {
        let parts = locator.split(separator: "/").dropLast()
        return parts.joined(separator: " / ")
    }
}

struct MovieDetailLoadedView: View {
    @Environment(AppModel.self) private var app: AppModel?
    let detail: MovieDetail
    @Binding var showQuality: Bool
    @Binding var selectedVersionFileId: UInt64?
    @Binding var pickedVersionFileId: UInt64?
    @Binding var selectedQualityId: String
    @Binding var scrolledPastHero: Bool
    let moreActions: LibraryMoreActions
    let palette: VeloxPalette
    let isCompact: Bool
    let onPlay: (PlayerContext) -> Void
    let onSetWatched: (Bool) -> Void
    let onReconnect: () -> Void
    let onOpenFileInfo: () -> Void
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.veloxAppearance) private var appearanceOverride
    @Environment(\.locale) private var locale
    @State private var suppressTap = false
    @State private var toast: ToastMessage?
    /// Pictures of this page that turned out not to be had.
    @State private var gone: Set<ImageRef> = []
    @Environment(\.displayScale) private var displayScale
    private var colorScheme: ColorScheme { appearanceOverride ?? systemColorScheme }

    private var isLightPhone: Bool { isCompact && colorScheme == .light }
    private var isDarkTheme: Bool { !isCompact || colorScheme == .dark }

    private var selectedVersion: MovieVersion? {
        let id = VersionSelection.resolvedVersionId(
            versions: detail.versions,
            progressFileId: detail.progress?.fileId,
            currentId: selectedVersionFileId
        )
        if let id, let version = detail.versions.first(where: { $0.file.id == id }) {
            return version
        }
        return VersionSelection.bestAvailable(in: detail.versions) ?? detail.versions.first
    }

    private var allVersionsOffline: Bool {
        !detail.versions.isEmpty && !detail.versions.contains(where: \.available)
    }

    private var offlineSourcesText: String {
        var seen = Set<String>()
        var names: [String] = []
        for version in detail.versions where seen.insert(version.sourceName).inserted && !version.sourceName.isEmpty {
            names.append(version.sourceName)
        }
        return names.joined(separator: "、")
    }

    private var offlineNoteText: String {
        let sources = offlineSourcesText
        if let progress = detail.progress, progress.positionMs > 0, !progress.isEffectivelyWatched {
            let template = L10n.template("detail.offlineNoteResume", locale: locale)
            return String(format: template, locale: locale, sources, VeloxFormat.clock(milliseconds: progress.positionMs))
        }
        let template = L10n.template("detail.offlineNote", locale: locale)
        return String(format: template, locale: locale, sources)
    }

    private var qualities: [MediaQuality] {
        guard let version = selectedVersion else { return [] }
        let offered = ServerQualityRules.offered(version.qualities, kind: app?.sources.kind(of: version.file.sourceId))
        if offered.isEmpty {
            return [MediaQuality(id: "original", bitrateMbps: 0, labelKey: nil, directPlay: true)]
        }
        return offered
    }

    private var selectedQuality: MediaQuality {
        qualities.first(where: { $0.id == selectedQualityId }) ?? qualities.first
            ?? MediaQuality(id: "original", bitrateMbps: 0, labelKey: nil, directPlay: true)
    }

    private var isPlayable: Bool {
        selectedVersion?.available == true && detail.versions.contains(where: \.available)
    }

    private var isWatched: Bool { detail.progress?.isEffectivelyWatched ?? false }

    private var selectedDurationMs: UInt64 {
        selectedVersion?.file.metadata.durationMs ?? detail.movie.runtimeMs ?? detail.progress?.durationMs ?? 0
    }

    private var resumePositionMs: UInt64? {
        if let resume = selectedVersion?.resumePositionMs, resume > 0 { return resume }
        if let progress = detail.progress,
           (progress.fileId == nil || progress.fileId == selectedVersion?.file.id),
           progress.positionMs > 0 {
            return progress.positionMs
        }
        return nil
    }

    private var playbackAction: PlaybackRule.Action {
        PlaybackRule.action(resumePositionMs: resumePositionMs, durationMs: selectedDurationMs, watched: isWatched)
    }

    private var startMs: UInt64 {
        if case .resume(let position) = playbackAction { return position }
        return 0
    }

    private var showsPlayFromStart: Bool {
        if case .resume = playbackAction { return isPlayable }
        return false
    }

    private var playLabel: String {
        if allVersionsOffline { return L10n.string("detail.reconnect", locale: locale) }
        if !isPlayable { return L10n.string("detail.sourceOffline", locale: locale) }
        switch playbackAction {
        case .resume(let position):
            return VeloxFormat.resumeFrom(VeloxFormat.clock(milliseconds: position), locale: locale)
        case .replay:
            return L10n.string("detail.replay", locale: locale)
        case .play:
            return L10n.string("detail.play", locale: locale)
        }
    }

    var body: some View {
        Group {
            if isCompact {
                compactLayout
            } else {
                GeometryReader { proxy in
                    let wide = VeloxMetrics.isWide(width: proxy.size.width, height: proxy.size.height)
                    regularLayout(wide: wide, size: proxy.size)
                }
            }
        }
        .veloxToast($toast, palette: palette)
    }

    // MARK: Phone

    private var backdrop: ImageRef? { Artwork.present(detail.backdropImage, unless: gone) }
    private var poster: ImageRef? { Artwork.present(detail.posterImage, unless: gone) }
    private var hasBackdrop: Bool { backdrop != nil }
    private var hasPoster: Bool { poster != nil }
    private var pictures: DetailPictures { DetailPictures(backdrop: hasBackdrop, poster: hasPoster) }
    private var posterCardWidth: CGFloat { isCompact ? 176 : 200 }

    private func backdropPixels(_ size: CGSize, heroHeight: CGFloat? = nil) -> Double {
        ArtworkRequest.pixels(frameWidth: size.width, frameHeight: heroHeight ?? size.height,
                              aspect: 16 / 9, scale: displayScale)
    }

    private var compactHeroHeight: CGFloat {
        if !hasBackdrop { return 0 }
        return isLightPhone ? VeloxMetrics.phoneHeroLightHeight : VeloxMetrics.phoneHeroHeight
    }

    private var compactLayout: some View {
        GeometryReader { root in
            let scrollThreshold = hasBackdrop ? max(60, compactHeroHeight - 120) : 80
            let topInset = VeloxWindow.safeAreaTop > 0 ? VeloxWindow.safeAreaTop : 54
            ZStack(alignment: .top) {
                if hasBackdrop || hasPoster {
                    AmbientBackdrop(ref: backdrop ?? poster)
                } else {
                    PlainPageBackground(palette: palette)
                }
                ScrollView {
                    ZStack(alignment: .top) {
                        if hasBackdrop {
                            compactHero(pixels: compactPixels(root.size))
                        }
                        VStack(alignment: .leading, spacing: 0) {
                            movieInfo(availableWidth: root.size.width - VeloxMetrics.phoneHorizontal * 2)
                            compactSections
                        }
                        .padding(.horizontal, VeloxMetrics.phoneHorizontal)
                        .padding(.top, compactBodyTop)
                        .padding(.bottom, 48)
                    }
                }
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    geometry.contentOffset.y + geometry.contentInsets.top > scrollThreshold
                } action: { _, past in
                    if scrolledPastHero != past { scrolledPastHero = past }
                }
                .modifier(ScrollEdgeEffectModifier(active: false))
                .background(Color.clear)
                .modifier(HeroTopIgnoreModifier(ignores: hasBackdrop))
                if showQuality {
                    veil
                        .onTapGesture { withAnimation(VeloxMotion.quick) { showQuality = false } }
                        .accessibilityAction(.escape) { showQuality = false }
                }
                if scrolledPastHero {
                    TopScrollMask(palette: palette, topInset: topInset, plain: pictures.isPlain)
                }
            }
            .followArtwork(detail.backdropImage, pixels: compactPixels(root.size), gone: $gone)
            .followArtwork(hasBackdrop ? nil : detail.posterImage, pixels: posterCardWidth * displayScale, gone: $gone)
            .overlayPreferenceValue(PlayButtonAnchorKey.self) { anchor in
                if showQuality, selectedVersion?.hasMultipleQualities == true, let anchor {
                    GeometryReader { geo in
                        qualityMenuOverlay(compact: true, playRect: geo[anchor])
                    }
                }
            }
        }
    }

    private var compactBodyTop: CGFloat {
        if !hasBackdrop { return 16 }
        if isLightPhone { return compactHeroHeight + 20 }
        return compactHeroHeight - VeloxMetrics.phoneBodyOverlap
    }

    private var veil: some View {
        Group {
            if colorScheme == .light {
                Color(red: 20 / 255, green: 18 / 255, blue: 14 / 255).opacity(0.36)
            } else {
                Color.black.opacity(0.42)
            }
        }
        .ignoresSafeArea()
        .contentShape(Rectangle())
    }

    private func compactPixels(_ size: CGSize) -> Double {
        backdropPixels(size, heroHeight: isLightPhone ? VeloxMetrics.phoneHeroLightHeight : VeloxMetrics.phoneHeroHeight)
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

    private var compactSections: some View {
        VStack(alignment: .leading, spacing: 0) {
            versionSection
                .padding(.top, 26)
            trackSection(showHeader: false)
                .padding(.top, 26)
            if !detail.people.isEmpty {
                castSection
                    .padding(.top, 26)
            }
        }
    }

    // MARK: Regular

    private func regularLayout(wide: Bool, size: CGSize) -> some View {
        ZStack {
            regularBackground(wide: wide, size: size)
            #if os(macOS)
            if VeloxMetrics.usesMacDetailSingleScroll(width: size.width, height: size.height) {
                macScrollableLayout(size: size)
            } else if wide {
                landscapeForeground(size: size)
            } else {
                portraitForeground(size: size)
            }
            #else
            if wide {
                landscapeForeground(size: size)
            } else {
                portraitForeground(size: size)
            }
            #endif
            if showQuality {
                Color.black.opacity(0.42).ignoresSafeArea()
                    .contentShape(Rectangle())
                    .onTapGesture { withAnimation(VeloxMotion.quick) { showQuality = false } }
                    .accessibilityAction(.escape) { showQuality = false }
            }
        }
        .followArtwork(detail.backdropImage, pixels: backdropPixels(size), gone: $gone)
        .followArtwork(hasBackdrop ? nil : detail.posterImage, pixels: posterCardWidth * displayScale, gone: $gone)
        .overlayPreferenceValue(PlayButtonAnchorKey.self) { anchor in
            if showQuality, selectedVersion?.hasMultipleQualities == true, let anchor {
                GeometryReader { geo in
                    qualityMenuOverlay(compact: false, playRect: geo[anchor])
                }
            }
        }
    }

    private func regularBackground(wide: Bool, size: CGSize) -> some View {
        ZStack {
            if let backdrop {
                ArtworkView(ref: backdrop, palette: .dark, pixels: backdropPixels(size))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .clipped()
            } else if let poster {
                AmbientBackdrop(ref: poster)
            } else {
                LinearGradient(
                    colors: [Color(hex: 0x161619), Color(hex: 0x0A0A0C)],
                    startPoint: .top,
                    endPoint: .bottom
                )
            }
            regularShade(wide: wide)
            if let backdrop {
                VStack(spacing: 0) {
                    TopStatusScrim(ref: backdrop, height: 110, maxOpacity: 0.6)
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        .ignoresSafeArea()
    }

    @ViewBuilder
    private func regularShade(wide: Bool) -> some View {
        if wide {
            ZStack {
                LinearGradient(
                    stops: [
                        .init(color: Color(red: 10 / 255, green: 10 / 255, blue: 12 / 255).opacity(0.80), location: 0),
                        .init(color: Color(red: 10 / 255, green: 10 / 255, blue: 12 / 255).opacity(0.42), location: 0.34),
                        .init(color: .clear, location: 0.62)
                    ],
                    startPoint: .leading,
                    endPoint: .trailing
                )
                LinearGradient(
                    stops: [
                        .init(color: .clear, location: 0.44),
                        .init(color: Color(hex: 0x0A0A0C).opacity(0.86), location: 1)
                    ],
                    startPoint: .top,
                    endPoint: .bottom
                )
            }
        } else {
            LinearGradient(
                stops: [
                    .init(color: Color(hex: 0x0A0A0C), location: 0.38),
                    .init(color: Color(hex: 0x0A0A0C).opacity(0.74), location: 0.52),
                    .init(color: Color(hex: 0x0A0A0C).opacity(0.40), location: 0.68),
                    .init(color: Color(hex: 0x0A0A0C).opacity(0), location: 0.86)
                ],
                startPoint: .bottom,
                endPoint: .top
            )
        }
    }

    #if os(macOS)
    private func macScrollableLayout(size: CGSize) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                movieInfo(availableWidth: min(VeloxMetrics.detailLeftWidth, max(240, size.width - 80)))
                detailPanel
                    .frame(maxWidth: 460, alignment: .leading)
            }
            .padding(.horizontal, 40)
            .padding(.top, 24)
            .padding(.bottom, 48)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollIndicators(.automatic)
        .defaultScrollAnchor(.top)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
    #endif

    private func landscapeForeground(size: CGSize) -> some View {
        let atTop = pictures.titleAtTop
        let alignment: Alignment = atTop ? .top : .bottom
        return HStack(alignment: atTop ? .top : .bottom, spacing: 24) {
            BottomAlignedScroll(alignment: alignment) {
                movieInfo(availableWidth: min(VeloxMetrics.detailLeftWidth, size.width - 60 - 32 - 24 - VeloxMetrics.detailPanelWidth))
            }
            .frame(maxWidth: VeloxMetrics.detailLeftWidth)
            Spacer(minLength: 0)
            BottomAlignedScroll(alignment: alignment) {
                detailPanel
            }
            .frame(width: VeloxMetrics.detailPanelWidth)
        }
        .padding(.leading, 60)
        .padding(.trailing, 32)
        .padding(.top, atTop ? 24 : 0)
        .padding(.bottom, 48)
        .frame(width: size.width, height: size.height, alignment: atTop ? .topLeading : .bottomLeading)
    }

    private func portraitForeground(size: CGSize) -> some View {
        ZStack(alignment: .bottom) {
            BottomAlignedScroll {
                movieInfo(availableWidth: size.width - 80)
            }
            .padding(.horizontal, 40)
            .frame(height: max(120, size.height - 490), alignment: .bottom)
            .padding(.bottom, 490)

            BottomAlignedScroll {
                detailPanel
            }
            .padding(.horizontal, 40)
            .frame(maxHeight: 420, alignment: .bottom)
            .padding(.bottom, 40)
        }
        .frame(width: size.width, height: size.height)
    }

    private var detailPanel: some View {
        VStack(alignment: .leading, spacing: 0) {
            PanelHeader(textKey: "detail.versions")
            ForEach(detail.versions, id: \.file.id) { version in
                VersionRow(
                    version: version,
                    selected: version.file.id == selectedVersion?.file.id,
                    palette: .dark,
                    compact: false,
                    onSelect: { select(version) },
                    onOfflineTap: { toast = ToastMessage(L10n.string("detail.offlineUnavailable", locale: locale), kind: .problem) }
                )
                if version.file.id != detail.versions.last?.file.id {
                    Rectangle().fill(VeloxPalette.dark.hairline).frame(height: 0.5).padding(.leading, 14)
                }
            }
            if hasTracks {
                PanelHeader(textKey: "detail.audioSubtitles")
                trackRows(.dark, divided: false)
            }
            PanelHeader(textKey: "detail.file")
            PanelFileRow(version: selectedVersion, title: detail.movie.title, palette: .dark)
        }
        .padding(8)
        .veloxGlass(cornerRadius: VeloxRadius.panel, level: .panel)
        .environment(\.colorScheme, .dark)
    }

    // MARK: Shared info

    private func movieInfo(availableWidth: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if !hasBackdrop, let poster {
                let cardWidth: CGFloat = posterCardWidth
                let cardHeight: CGFloat = cardWidth * 3 / 2
                ZStack {
                    ArtworkView(ref: poster, palette: palette, pixels: cardWidth * displayScale, aspect: 2 / 3)
                        .frame(width: cardWidth, height: cardHeight)
                        .clipShape(RoundedRectangle(cornerRadius: isCompact ? 14 : 10, style: .continuous))
                        .shadow(color: .black.opacity(0.35), radius: isCompact ? 18 : 12, x: 0, y: isCompact ? 10 : 6)
                    Color.clear
                        .frame(width: cardWidth, height: cardHeight)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(Text(verbatim: detail.movie.title))
                        .accessibilityIdentifier("posterCard")
                }
                .padding(.leading, isCompact ? max(0, (availableWidth - cardWidth) / 2) : 0)
                .padding(.bottom, 16)
            }
            TitleLockup(
                title: detail.movie.title,
                originalTitle: detail.movie.originalTitle,
                titleLogoImage: detail.titleLogoImage,
                palette: palette,
                style: isCompact ? .phoneHero : .padHero,
                shadow: isDarkTheme,
                accessibilityIdentifier: "detailTitle",
                availableWidth: availableWidth
            )
            metaRow.padding(.top, 6)
            specsRow.padding(.top, 8)
            playArea.padding(.top, 18)
            if allVersionsOffline {
                OfflineNote(text: offlineNoteText, palette: palette)
                    .padding(.top, 14)
            }
            actionsRow.padding(.top, 14)
            if let overview = detail.movie.overview, !overview.isEmpty {
                CollapsibleSynopsis(text: overview, palette: palette)
                    .padding(.top, 18)
            }
        }
    }

    private var metaRow: some View {
        MetaLine(parts: metaParts, palette: palette)
    }

    private var metaParts: [String] {
        var parts: [String] = []
        if let year = detail.movie.year { parts.append(String(year)) }
        parts.append(contentsOf: detail.movie.genres)
        if let runtime = detail.movie.runtimeMs {
            parts.append(VeloxFormat.durationText(milliseconds: runtime, locale: locale))
        }
        return parts
    }

    private var specsRow: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                specBadges
                qualityControl
            }
            VStack(alignment: .leading, spacing: 6) {
                specBadges
                qualityControl
            }
        }
    }

    private var specBadges: some View {
        QualityBadges(badges: selectedVersion?.badges ?? [], palette: palette)
    }

    @ViewBuilder
    private var qualityControl: some View {
        if qualities.count > 1 {
            Button {
                guard isPlayable else { return }
                withAnimation(showQuality ? nil : VeloxMotion.quick) {
                    showQuality.toggle()
                }
            } label: {
                HStack(spacing: 3) {
                    Text(verbatim: qualityTitle(selectedQuality))
                    Image(systemName: "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                }
                .veloxFont(.spec)
                .foregroundStyle(isPlayable ? palette.lampText : palette.dimText)
                .padding(.vertical, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("qualityButton")
            .accessibilityLabel(Text("detail.quality"))
        } else {
            Text(verbatim: qualityTitle(selectedQuality))
                .veloxFont(.spec)
                .foregroundStyle(palette.secondaryText)
                .padding(.vertical, 6)
        }
    }

    private var playArea: some View {
        let enabled = isPlayable || allVersionsOffline
        return Button {
            if suppressTap {
                suppressTap = false
                return
            }
            if allVersionsOffline {
                toast = ToastMessage(L10n.string("detail.reconnecting", locale: locale), kind: .progress)
                onReconnect()
                return
            }
            guard isPlayable, let version = selectedVersion else { return }
            play(version, startMs: startMs)
        } label: {
            HStack(spacing: 8) {
                Image(systemName: allVersionsOffline ? "arrow.triangle.2.circlepath" : (isPlayable ? "play.fill" : "wifi.slash"))
                    .font(.system(size: 18, weight: .semibold))
                Text(verbatim: playLabel)
                    .veloxFont(.button)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
            }
            .foregroundStyle(enabled ? VeloxPalette.lampInk : palette.dimText)
            .padding(.horizontal, 26)
            .padding(.vertical, 12)
            .frame(maxWidth: isCompact ? .infinity : nil)
            .frame(minHeight: 52)
            .frame(minWidth: isCompact ? nil : 240)
            .modifier(LampPlayButtonModifier(palette: palette, compact: isCompact, isEnabled: enabled))
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .anchorPreference(key: PlayButtonAnchorKey.self, value: .bounds) { $0 }
        .onLongPressGesture(minimumDuration: 0.45, pressing: { pressing in
            if !pressing {
                // If the finger slides out and releases, clear the guard shortly after.
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(120))
                    suppressTap = false
                }
            }
        }, perform: {
            guard isPlayable, qualities.count > 1 else { return }
            suppressTap = true
            showQuality = true
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(600))
                suppressTap = false
            }
        })
        .accessibilityIdentifier("playButton")
        .accessibilityLabel(Text("detail.play"))
        .accessibilityValue(Text(verbatim: playLabel))
        .accessibilityHint(Text("detail.qualityHint"))
    }

    private var actionsRow: some View {
        let accessibility = dynamicTypeSize.isAccessibilitySize
        return Group {
            if accessibility {
                VStack(spacing: 4) { actionButtons }
            } else {
                HStack(spacing: isCompact ? 0 : 16) {
                    actionButtons
                    if !isCompact { Spacer(minLength: 0) }
                }
            }
        }
    }

    @ViewBuilder
    private var actionButtons: some View {
        if showsPlayFromStart {
            DetailActionButton(
                systemName: "arrow.counterclockwise",
                titleKey: "detail.playFromStart",
                palette: palette,
                accessibilityIdentifier: "playFromStartButton",
                fillWidth: isCompact,
                minWidth: isCompact ? nil : 52
            ) {
                guard isPlayable, let version = selectedVersion else { return }
                play(version, startMs: 0, fromStart: true)
            }
            .frame(maxWidth: isCompact ? .infinity : nil)
        }
        DetailActionButton(
            systemName: isWatched ? "checkmark.circle.fill" : "checkmark",
            titleKey: isWatched ? "detail.markUnwatched" : "detail.markWatched",
            palette: palette,
            accessibilityIdentifier: "markWatchedButton",
            fillWidth: isCompact,
            minWidth: isCompact ? nil : 52
        ) {
            onSetWatched(!isWatched)
        }
        .frame(maxWidth: isCompact ? .infinity : nil)

        if moreActions.rematch != nil || moreActions.showInSource != nil || selectedVersion != nil {
            LibraryMoreMenu(
                hasFileInfo: selectedVersion != nil,
                palette: palette,
                fillWidth: isCompact,
                minWidth: isCompact ? nil : 52,
                onRematch: moreActions.rematch,
                onFileInfo: onOpenFileInfo,
                onShowInSource: moreActions.showInSource
            )
            .frame(maxWidth: isCompact ? .infinity : nil)
        }
    }

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize

    private func qualityTitle(_ quality: MediaQuality) -> String {
        if let key = quality.labelKey { return L10n.string(key, locale: locale) }
        return L10n.string("detail.original", locale: locale)
    }

    private func qualityDetail(_ quality: MediaQuality) -> String {
        let bitrate = Self.bitrateText(quality.bitrateMbps)
        let format = quality.directPlay
            ? L10n.template("format.quality.direct", locale: locale)
            : L10n.template("format.quality.transcode", locale: locale)
        return String(format: format, locale: locale, bitrate)
    }

    static func bitrateText(_ mbps: Double) -> String {
        if mbps <= 0 { return "—" }
        if mbps >= 10 || abs(mbps.rounded() - mbps) < 0.05 {
            return String(format: "%.0f", mbps)
        }
        return String(format: "%.1f", mbps)
    }

    @ViewBuilder
    private func qualityMenuOverlay(compact: Bool, playRect: CGRect) -> some View {
        let menuWidth = VeloxMetrics.qualityMenuWidth
        let x: CGFloat = compact
            ? min(playRect.minX, 20) + menuWidth / 2
            : playRect.minX + 258 + menuWidth / 2
        if compact {
            let maxHeight = max(120, playRect.minY - 10)
            VStack(spacing: 0) {
                Spacer(minLength: 0)
                QualityMenu(
                    qualities: qualities,
                    selectedId: $selectedQualityId,
                    sourceName: selectedVersion?.sourceName ?? "",
                    palette: palette,
                    onSelect: { id in
                        selectedQualityId = id
                        withAnimation(VeloxMotion.quick) { showQuality = false }
                    }
                )
                .fixedSize(horizontal: false, vertical: true)
            }
            .frame(width: menuWidth, height: maxHeight, alignment: .bottom)
            .position(x: x, y: maxHeight / 2)
            .accessibilityIdentifier("qualityMenu")
            .accessibilityAction(.escape) { showQuality = false }
        } else {
            let bottom = max(120, playRect.maxY)
            VStack(spacing: 0) {
                Spacer(minLength: 0)
                QualityMenu(
                    qualities: qualities,
                    selectedId: $selectedQualityId,
                    sourceName: selectedVersion?.sourceName ?? "",
                    palette: palette,
                    onSelect: { id in
                        selectedQualityId = id
                        withAnimation(VeloxMotion.quick) { showQuality = false }
                    }
                )
                .fixedSize(horizontal: false, vertical: true)
            }
            .frame(width: menuWidth, height: bottom, alignment: .bottom)
            .position(x: x, y: bottom / 2)
            .accessibilityIdentifier("qualityMenu")
            .accessibilityAction(.escape) { showQuality = false }
        }
    }

    private func play(_ version: MovieVersion, startMs: UInt64, fromStart: Bool = false) {
        // A server that does not give a size reads as zero, so only files
        // Velox reads itself are called empty.
        if version.file.metadata.sizeBytes == 0, app?.sources.isServer(version.file.sourceId) != true {
            toast = ToastMessage(SourcesStrings(locale: locale)("toast.empty"), kind: .problem)
            return
        }
        onPlay(.movie(
            detail, fileId: version.file.id, picked: pickedVersionFileId, startMs: startMs,
            fromStart: fromStart,
            qualityLabelKey: selectedQuality.labelKey ?? "detail.original"
        ))
    }

    private func select(_ version: MovieVersion) {
        guard version.available else { return }
        selectedVersionFileId = version.file.id
        pickedVersionFileId = version.file.id
        let newQualities = version.qualities.isEmpty
            ? [MediaQuality(id: "original", bitrateMbps: 0, labelKey: nil, directPlay: true)]
            : version.qualities
        if !newQualities.contains(where: { $0.id == selectedQualityId }) {
            selectedQualityId = newQualities.first?.id ?? "original"
        }
    }

    private var versionSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("detail.versions")
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
            VStack(spacing: 0) {
                ForEach(Array(detail.versions.enumerated()), id: \.element.file.id) { index, version in
                    VersionRow(
                        version: version,
                        selected: version.file.id == selectedVersion?.file.id,
                        palette: palette,
                        compact: true,
                        onSelect: { select(version) },
                        onOfflineTap: { toast = ToastMessage(L10n.string("detail.offlineUnavailable", locale: locale), kind: .problem) }
                    )
                    if index < detail.versions.count - 1 {
                        Rectangle()
                            .fill(palette.hairline)
                            .frame(height: 0.5)
                            .padding(.leading, 16)
                    }
                }
            }
            .background(palette.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
    }

    @ViewBuilder
    private func trackSection(showHeader: Bool) -> some View {
        if hasTracks {
            VStack(alignment: .leading, spacing: 10) {
                if showHeader {
                    Text("detail.audioSubtitles")
                        .veloxFont(.sectionTitle)
                        .foregroundStyle(palette.text)
                }
                VStack(spacing: 0) {
                    trackRows(palette, divided: true)
                }
                .background(palette.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
        }
    }

    /// Rows for what is known; a file not read yet has neither.
    @ViewBuilder
    private func trackRows(_ palette: VeloxPalette, divided: Bool) -> some View {
        if let audioSummary {
            TrackRow(labelKey: "detail.audio", value: audioSummary, palette: palette)
        }
        if divided, audioSummary != nil, subtitleSummary != nil {
            Rectangle()
                .fill(palette.hairline)
                .frame(height: 0.5)
                .padding(.leading, 16)
        }
        if let subtitleSummary {
            TrackRow(labelKey: "detail.subtitles", value: subtitleSummary, palette: palette)
        }
    }

    private var hasTracks: Bool { audioSummary != nil || subtitleSummary != nil }

    private var actors: [Credit] {
        CastCuration.actors(from: detail.people, limit: 20)
    }

    private var castSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("detail.cast")
                .veloxFont(.sectionTitle)
                .foregroundStyle(palette.text)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 14) {
                    ForEach(actors, id: \.person.id) { credit in
                        VStack(spacing: 6) {
                            Text(verbatim: String(credit.person.name.prefix(1)))
                                .font(.system(size: 20, weight: .medium, design: .serif))
                                .foregroundStyle(palette.dimText)
                                .frame(width: 60, height: 60)
                                .background(palette.raisedSurface, in: Circle())
                            Text(verbatim: credit.person.name)
                                .veloxFont(.tiny)
                                .foregroundStyle(palette.dimText)
                                .lineLimit(1)
                                .accessibilityIdentifier("castName")
                        }
                        .frame(width: 66)
                    }
                }
                .padding(.horizontal, isCompact ? VeloxMetrics.phoneHorizontal : 0)
            }
            .padding(.horizontal, isCompact ? -VeloxMetrics.phoneHorizontal : 0)
        }
    }

    private var audioSummary: String? {
        if let key = detail.audioSummaryKey { return L10n.string(key, locale: locale) }
        guard let version = selectedVersion else { return nil }
        return TrackSummary.audio(version.tracks, fileHasAtmos: version.hasAtmos, locale: locale)
    }

    private var subtitleSummary: String? {
        if let key = detail.subtitleSummaryKey { return L10n.string(key, locale: locale) }
        guard let version = selectedVersion else { return nil }
        return TrackSummary.subtitles(version.tracks, locale: locale)
    }
}

struct BottomAlignedScroll<Content: View>: View {
    var alignment: Alignment = .bottom
    @ViewBuilder let content: () -> Content

    var body: some View {
        GeometryReader { proxy in
            ScrollView {
                content()
                    .frame(minHeight: proxy.size.height, alignment: alignment)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollIndicators(.hidden)
            .modifier(TopScrollEdgeHidden(hidden: alignment == .top))
        }
    }
}

struct PlayButtonAnchorKey: PreferenceKey {
    static var defaultValue: Anchor<CGRect>? = nil
    static func reduce(value: inout Anchor<CGRect>?, nextValue: () -> Anchor<CGRect>?) {
        value = nextValue() ?? value
    }
}

struct HeroTopIgnoreModifier: ViewModifier {
    let ignores: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if ignores {
            content.ignoresSafeArea(edges: .top)
        } else {
            content
        }
    }
}

struct QualityMenu: View {
    let qualities: [MediaQuality]
    @Binding var selectedId: String
    let sourceName: String
    let palette: VeloxPalette
    let onSelect: (String) -> Void
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("detail.quality")
                .veloxFont(.caption)
                .foregroundStyle(palette.dimText)
                .padding(.horizontal, 14)
                .padding(.top, 8)
                .padding(.bottom, 4)
            ForEach(qualities) { quality in
                Button {
                    onSelect(quality.id)
                } label: {
                    HStack(spacing: 8) {
                        VStack(alignment: .leading, spacing: 1) {
                            Text(verbatim: title(for: quality))
                                .veloxFont(.qualityTitle)
                                .foregroundStyle(palette.text)
                            Text(verbatim: detail(for: quality))
                                .veloxFont(.qualityDetail)
                                .foregroundStyle(palette.dimText)
                        }
                        Spacer(minLength: 0)
                        if selectedId == quality.id {
                            Image(systemName: "checkmark")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(palette.lampText)
                                .accessibilityHidden(true)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .frame(minHeight: 58)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("qualityOption-\(quality.id)")
            }
            if qualities.count > 1 {
                Text(verbatim: footnote)
                    .veloxFont(.tiny)
                    .foregroundStyle(palette.dimText)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 14)
                    .padding(.top, 8)
                    .padding(.bottom, 10)
            }
        }
        .padding(8)
        .veloxGlass(cornerRadius: VeloxRadius.glass, level: .control)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .contain)
    }

    private func title(for quality: MediaQuality) -> String {
        if let key = quality.labelKey { return L10n.string(key, locale: locale) }
        return L10n.string("detail.original", locale: locale)
    }

    private func detail(for quality: MediaQuality) -> String {
        let bitrate = MovieDetailLoadedView.bitrateText(quality.bitrateMbps)
        let format = quality.directPlay
            ? L10n.template("format.quality.direct", locale: locale)
            : L10n.template("format.quality.transcode", locale: locale)
        return String(format: format, locale: locale, bitrate)
    }

    private var footnote: String {
        let template = L10n.template("format.qualityFootnote", locale: locale)
        return String(format: template, locale: locale, sourceName)
    }
}

struct PanelHeader: View {
    let textKey: String

    var body: some View {
        Text(LocalizedStringKey(textKey))
            .veloxFont(.panelHeader)
            .foregroundStyle(VeloxPalette.dark.dimText)
            .padding(.horizontal, 14)
            .padding(.top, 12)
            .padding(.bottom, 4)
    }
}

struct VersionRow: View {
    @Environment(AppModel.self) private var app: AppModel?
    let version: MovieVersion
    let selected: Bool
    let palette: VeloxPalette
    let compact: Bool
    let onSelect: () -> Void
    var onOfflineTap: () -> Void = {}
    @Environment(\.locale) private var locale

    var body: some View {
        Button {
            if version.available {
                onSelect()
            } else {
                onOfflineTap()
            }
        } label: {
            row
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("versionRow-\(version.file.id)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var row: some View {
        HStack(spacing: 13) {
            if version.available {
                ZStack {
                    if selected {
                        Circle()
                            .strokeBorder(palette.lampFill, lineWidth: 6)
                    } else {
                        Circle()
                            .strokeBorder(palette.faintText, lineWidth: 1.5)
                    }
                }
                .frame(width: 20, height: 20)
                .accessibilityHidden(true)
            } else {
                Image(systemName: "icloud")
                    .font(.system(size: 18, weight: .regular))
                    .foregroundStyle(palette.secondaryText)
                    .frame(width: 20, height: 20)
                    .accessibilityHidden(true)
            }
            VStack(alignment: .leading, spacing: 2) {
                if let title = QualityBadgeRules.plainTitle(
                    version.badges, fileName: app?.sources.shownFile(version.file, title: "").name ?? ""
                ) {
                    FittedFileName(name: title, size: 15)
                        .foregroundStyle(palette.text)
                        .accessibilityIdentifier("versionTitle")
                } else {
                    QualityBadges(badges: version.badges, size: .medium, palette: palette)
                        .accessibilityIdentifier("versionTitle")
                        .padding(.vertical, 1)
                }
                Text(verbatim: subtitle)
                    .veloxFont(.caption)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
                    .accessibilityIdentifier("versionSubtitle")
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, compact ? 16 : 14)
        .padding(.vertical, compact ? 13 : 10)
        .frame(minHeight: compact ? 52 : 44)
        .contentShape(Rectangle())
    }

    private var subtitle: String {
        let size = VeloxFormat.fileSize(bytes: version.file.metadata.sizeBytes, locale: locale)
        let template = L10n.template("format.versionDetail", locale: locale)
        var text = String(format: template, locale: locale, size, version.sourceName)
        if !version.sourceAvailable || !version.available {
            text += L10n.string("detail.offlineSuffix", locale: locale)
        }
        return text
    }
}

struct TrackRow: View {
    let labelKey: String
    let value: String
    let palette: VeloxPalette

    var body: some View {
        HStack(spacing: 12) {
            Text(LocalizedStringKey(labelKey))
                .veloxFont(.rowTitle)
                .foregroundStyle(palette.secondaryText)
            Spacer(minLength: 12)
            Text(verbatim: value)
                .veloxFont(.meta)
                .foregroundStyle(palette.secondaryText)
                .lineLimit(1)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(minHeight: 52)
        .accessibilityIdentifier("trackRow-\(labelKey)")
    }
}

struct PanelFileRow: View {
    @Environment(AppModel.self) private var app: AppModel?
    let version: MovieVersion?
    /// What a server file is called: its path is made of ids.
    let title: String
    let palette: VeloxPalette
    @Environment(\.locale) private var locale

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            FittedFileName(name: fileName, size: 15)
                .foregroundStyle(palette.text)
            Text(verbatim: folderPath)
                .veloxFont(.caption)
                .foregroundStyle(palette.dimText)
                .lineLimit(1)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(minHeight: 44)
    }

    private var fileName: String {
        guard let version else { return "—" }
        let shown = app?.sources.shownFile(version.file, title: title)
        return shown?.name ?? MovieDetailScreen.fileName(version.file.locator)
    }

    private var folderPath: String {
        guard let version else { return "—" }
        let folder = app?.sources.shownFile(version.file, title: "").folder
            ?? MovieDetailScreen.parentPath(version.file.locator)
        return folder.isEmpty ? "—" : folder
    }
}
