import SwiftUI
#if os(iOS)
import UIKit
#endif

/// The library tab: where you left off, then everything there is.
struct LibraryView: View {
    let namespace: Namespace.ID
    let showSources: () -> Void
    /// True once the reader has scrolled beyond where the big picture is.
    var pastHero: Binding<Bool> = .constant(false)
    /// True while another page is pushed on top of this one.
    var covered = false
    /// Set where this page carries the gear, which is on a phone.
    var openSettings: (() -> Void)?
    /// Carries on with a title, from the big picture or the row under it.
    var onContinue: (ContinueItem) -> Void = { _ in }

    @State private var store: LibraryBrowseStore
    @State private var scroll = LibraryScrollModel()
    @State private var position = ScrollPosition()
    @State private var toast: ToastMessage?
    @State private var menu: LibraryMenu?
    @State private var layout: WallLayout?
    @State private var leftAt: CGFloat?
    @State private var returnTo: CGFloat?
    @State private var restoring = false

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif
    @AppStorage(PosterBadgeChoice.key) private var posterBadges = PosterBadgeChoice.off
    #if DEBUG
    @Environment(AppModel.self) private var app
    @State private var stagedSample = false
    #endif
    @ScaledMetric(relativeTo: .body) private var captionLine: CGFloat = 20
    @ScaledMetric(relativeTo: .largeTitle) private var titleSize: CGFloat = 32

    init(client: any LibraryBrowseClient, namespace: Namespace.ID, showSources: @escaping () -> Void) {
        self.init(store: LibraryBrowseStore(client: client), namespace: namespace, showSources: showSources)
    }

    init(
        store: LibraryBrowseStore,
        namespace: Namespace.ID,
        showSources: @escaping () -> Void,
        pastHero: Binding<Bool> = .constant(false),
        covered: Bool = false,
        openSettings: (() -> Void)? = nil,
        onContinue: @escaping (ContinueItem) -> Void = { _ in }
    ) {
        _store = State(initialValue: store)
        _returnTo = State(initialValue: store.wallOffset > 0 ? store.wallOffset : nil)
        self.namespace = namespace
        self.showSources = showSources
        self.pastHero = pastHero
        self.covered = covered
        self.openSettings = openSettings
        self.onContinue = onContinue
    }

    static func route(_ key: WallItemKey) -> LibraryRoute {
        route(key.mediaType == .movie ? .movie(key.id) : .show(key.id))
    }

    /// The generated sample wall has pages for only some of its titles.
    static func route(_ route: LibraryRoute) -> LibraryRoute {
        #if DEBUG
        switch route {
        case .movie(let id): return .movie(SampleWall.detailID(id))
        case .show(let id): return .show(SampleWall.detailID(id))
        case .player: return route
        }
        #else
        return route
        #endif
    }

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: LibraryText { LibraryText(locale: locale) }

    private var device: WallDevice {
        #if os(macOS)
        return .mac
        #else
        return UIDevice.current.userInterfaceIdiom == .pad && sizeClass == .regular ? .pad : .phone
        #endif
    }

    var body: some View {
        GeometryReader { proxy in
            let insets = proxy.safeAreaInsets
            let metrics = LibraryMetrics(device: device, size: proxy.size,
                                         safeTop: insets.top, safeBottom: insets.bottom)
            page(metrics)
        }
        .background(palette.background.ignoresSafeArea())
        .hiddenNavigationBar()
        // The sidebar can change the category from outside the page.
        .onChange(of: store.query.category) { position.scrollTo(edge: .top) }
        .onAppear {
            // This page is new each time its sidebar row is picked again.
            if let offset = returnTo {
                returnTo = nil
                restore(offset)
            }
        }
        .task {
            await store.start()
            #if DEBUG
            await stageSample()
            #endif
        }
        .task(id: posterBadges) { await store.setPosterBadges(posterBadges) }
        .veloxToast($toast, palette: palette)
        .onChange(of: store.message, initial: true) { _, message in toast = said(message) }
        .onChange(of: toast) { _, toast in
            if toast == nil { store.message = nil }
        }
        .onChange(of: covered) { _, covered in
            if covered {
                leftAt = scroll.offset
            } else if let offset = leftAt {
                leftAt = nil
                restore(offset)
            }
        }
    }

    /// The bar above the tabs goes away while another page is on top, which
    /// makes this page's bottom margin smaller and pulls a list that was at
    /// its end back by that much. Once the bar is back, so is the place.
    private func restore(_ offset: CGFloat) {
        restoring = true
        Task {
            defer { restoring = false }
            // The bar comes back some way into the return, so keep looking
            // until the list is long enough to hold the place again.
            for _ in 0..<25 {
                try? await Task.sleep(for: .milliseconds(60))
                guard leftAt == nil, scroll.idle else { return }
                if scroll.offset < offset - 1, scroll.maximumOffset >= offset - 1 {
                    position.scrollTo(y: offset - scroll.insetTop)
                }
            }
        }
    }

    private func said(_ message: LibraryBrowseStore.Message?) -> ToastMessage? {
        switch message {
        case .loadFailed: ToastMessage(text("toast.failed"), kind: .problem)
        case .stillOffline: ToastMessage(text("offline.still"), kind: .problem)
        case nil: nil
        }
    }

    // MARK: - States

    @ViewBuilder
    private func page(_ metrics: LibraryMetrics) -> some View {
        if let overview = store.overview, store.phase != .failed {
            if !overview.hasSources {
                message(metrics, LibraryMessageView(
                    symbol: "externaldrive.badge.plus", title: text("nosource.title"),
                    actionTitle: text("nosource.add"), identifier: "libraryNoSource",
                    palette: palette, action: showSources
                ))
            } else if let found = overview.unrecognized, overview.allCount == 0 {
                message(metrics, LibraryMessageView(
                    symbol: "folder", title: text("unk.title"),
                    message: text.format("unk.message", found.sourceName, found.videoCount),
                    actionTitle: text("unk.open"), identifier: "libraryUnrecognized",
                    palette: palette, action: showSources
                ))
            } else if overview.isBare {
                message(metrics, LibraryMessageView(
                    symbol: "folder", title: text("bare.title"), message: text("bare.message"),
                    actionTitle: text("unk.open"), identifier: "libraryBare",
                    palette: palette, action: showSources
                ))
            } else {
                wallPage(metrics, overview: overview)
            }
        } else if store.phase == .failed {
            message(metrics, LibraryMessageView(
                symbol: "exclamationmark.triangle", title: text("failed.title"),
                actionTitle: text("failed.retry"), identifier: "libraryFailed",
                palette: palette, action: { Task { await store.retry() } }
            ))
        } else {
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private var gear: some View {
        if let openSettings {
            SettingsGearButton(label: SettingsStrings(locale: locale)("title"), action: openSettings)
        }
    }

    private func message(_ metrics: LibraryMetrics, _ content: LibraryMessageView) -> some View {
        ScrollView {
            VStack(spacing: 0) {
                heading(metrics, showsSort: false)
                    .padding(.horizontal, metrics.leading)
                content
            }
            .padding(.top, metrics.headerTop)
        }
        .ignoresSafeArea(edges: .top)
    }

    private func heading(_ metrics: LibraryMetrics, showsSort: Bool) -> some View {
        HStack {
            Text(verbatim: text("title"))
                .font(.system(size: titleSize, weight: .bold))
                .foregroundStyle(palette.text)
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("libraryTitle")
            Spacer(minLength: 8)
            if showsSort {
                LibrarySortButton(query: store.query, text: text, palette: palette, menu: $menu,
                                  device: metrics.device, change: change)
                    .padding(.trailing, metrics.isPhone ? 0 : -10)
            }
            gear
        }
        .frame(minHeight: 44)
        .padding(.bottom, metrics.isPhone ? 18 : 14)
    }

    // MARK: - Wall

    private func wallPage(_ metrics: LibraryMetrics, overview: LibraryOverview) -> some View {
        let split = store.split
        let scanning = overview.scan != nil
        let showsTop = !store.query.isFiltered && !scanning
        let hero = showsTop ? split.hero : nil
        let others = showsTop ? split.others : []
        let showsCaption = !metrics.isPhone
        let layout = WallLayout(
            device: metrics.device, contentWidth: metrics.contentWidth, landscape: metrics.landscape,
            captionHeight: showsCaption ? 9 + captionLine * 3 : 0
        )

        return ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let hero {
                    // The picture is shaded dark in both themes, so what
                    // sits on it keeps the dark theme's colours.
                    LibraryHero(
                        item: hero, image: split.heroImage, metrics: metrics,
                        height: heroHeight(metrics, offline: !overview.offlineSources.isEmpty),
                        text: text, palette: .palette(for: .dark),
                        detail: hero.detailRoute.map(Self.route),
                        fades: metrics.isPhone && !palette.isLight,
                        onPlay: { onContinue(hero) }
                    )
                    .environment(\.colorScheme, .dark)
                    .overlay(alignment: .top) { spokenTitle(metrics) }
                    .overlay(alignment: .topTrailing) {
                        gear.padding(.top, metrics.safeTop).padding(.trailing, 16)
                    }
                    .clipShape(UnevenRoundedRectangle(
                        bottomLeadingRadius: roundsHero(metrics) ? 34 : 0,
                        bottomTrailingRadius: roundsHero(metrics) ? 34 : 0,
                        style: .continuous
                    ))
                } else {
                    heading(metrics, showsSort: !scanning)
                        .padding(.horizontal, metrics.leading)
                        .padding(.top, metrics.headerTop)
                }
                if !others.isEmpty {
                    LibraryAlsoRow(
                        items: others, metrics: metrics, text: text, palette: palette,
                        onOpen: onContinue)
                }
                VStack(alignment: .leading, spacing: 0) {
                    if let progress = overview.scan {
                        LibraryScanBanner(progress: progress, text: text, palette: palette)
                    } else {
                        LibraryFilterBar(
                            overview: overview, query: store.query, metrics: metrics,
                            showsSort: hero != nil, text: text, palette: palette,
                            menu: $menu, change: change
                        )
                    }
                    if !overview.offlineSources.isEmpty {
                        LibraryOfflineBanner(
                            sources: overview.offlineSources, compact: metrics.isPhone,
                            text: text, palette: palette
                        ) {
                            Task { await store.retryOffline() }
                        }
                        .padding(.top, metrics.isPhone ? 0 : 14)
                    }
                    wall(metrics, layout: layout, showsCaption: showsCaption)
                        .padding(.top, scanning ? 16 : metrics.isPhone ? 12 : 16)
                }
                .padding(.leading, metrics.leading)
                .padding(.trailing, metrics.trailing)
                .padding(.top, hero == nil && others.isEmpty ? 0 : metrics.isPhone ? 14 : 10)
                .padding(.bottom, metrics.isPhone ? 24 : 40)
            }
            .coordinateSpace(.named("libraryContent"))
        }
        .scrollPosition($position)
        .ignoresSafeArea(edges: .top)
        .libraryStatusBar(overPicture: hero != nil && !scroll.scrolledAway && !covered)
        .background {
            if metrics.isPhone, hero != nil, let image = split.heroImage {
                LibraryBackdrop(image: image, palette: palette)
            }
        }
        .onScrollGeometryChange(for: LibraryScrollSample.self, of: LibraryScrollSample.init) { _, sample in
            scroll.offset = sample.offset
            if returnTo == nil, !restoring { store.wallOffset = sample.offset }
            scroll.viewport = sample.viewport
            scroll.content = sample.content
            scroll.insetTop = sample.insetTop
            scroll.insetBottom = sample.insetBottom
            tell(scroll.rest.moved(offset: sample.offset, scrollable: scroll.maximumOffset))
            scrolled(metrics)
        }
        .onScrollPhaseChange { _, phase in
            scroll.idle = phase == .idle
            if phase == .idle {
                scroll.scheduleHide()
            } else {
                scroll.pinned = false
                scroll.reveal()
            }
            let motion: WallRest.Motion = switch phase {
            case .idle: .still
            case .animating: .scripted
            default: .touched
            }
            tell(scroll.rest.phase(motion))
        }
        .onChange(of: store.total) { scrolled(metrics) }
        .onChange(of: store.sections) { scrolled(metrics) }
        .onChange(of: layout, initial: true) {
            self.layout = layout
            scrolled(metrics)
        }
        .overlay(alignment: .top) {
            if metrics.isPhone { StatusFade(scroll: scroll, palette: palette, height: metrics.safeTop) }
        }
        .overlay {
            LibraryScrubberHost(
                scroll: scroll, barInset: metrics.isPhone ? 6 : metrics.device == .pad ? 14 : 9,
                text: text, palette: palette,
                drag: { scrub(to: $0) },
                step: { step($0) }
            )
            .padding(.top, scrubberTop(metrics))
            .padding(.bottom, metrics.isPhone ? 108 : 24)
            .ignoresSafeArea()
        }
    }

    /// The picture carries no title, so VoiceOver gets the page's name here.
    private func spokenTitle(_ metrics: LibraryMetrics) -> some View {
        Text(verbatim: text("title"))
            .font(.system(size: 1))
            .foregroundStyle(.clear)
            .padding(.top, metrics.safeTop)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("libraryTitle")
    }

    private func roundsHero(_ metrics: LibraryMetrics) -> Bool {
        metrics.isPhone && palette.isLight
    }

    private func heroHeight(_ metrics: LibraryMetrics, offline: Bool) -> CGFloat {
        offline && metrics.isPhone ? min(346, metrics.heroHeight) : metrics.heroHeight
    }

    private func scrubberTop(_ metrics: LibraryMetrics) -> CGFloat {
        switch metrics.device {
        case .phone: metrics.safeTop + 58
        case .pad: metrics.safeTop + 24
        case .mac: 52
        }
    }

    @ViewBuilder
    private func wall(_ metrics: LibraryMetrics, layout: WallLayout, showsCaption: Bool) -> some View {
        let total = store.total
        if total == 0, store.query.isFiltered {
            LibraryMessageView(
                symbol: "magnifyingglass", title: text("nores.title"),
                message: text.format("nores.message", text.activeFilters(store.query)),
                actionTitle: text("nores.clear"), identifier: "libraryNoResults",
                palette: palette, action: { change(store.query.cleared) }
            )
        } else {
            let waiting = store.isScanning ? placeholders(metrics, filled: total ?? 0) : 0
            ZStack(alignment: .topLeading) {
                LibraryWallView(
                    store: store, layout: layout, scroll: scroll, showsCaption: showsCaption,
                    text: text, palette: palette, namespace: namespace
                )
                if waiting > 0 {
                    LibraryScanPlaceholders(count: waiting, filled: total ?? 0, layout: layout, palette: palette)
                }
            }
            .frame(height: layout.height(for: (total ?? 0) + waiting), alignment: .top)
            .onGeometryChange(for: CGFloat.self) {
                $0.frame(in: .named("libraryContent")).minY
            } action: {
                scroll.wallTop = $0
                scrolled(metrics)
            }
        }
    }

    /// Grey places fill what is left of the first screen.
    private func placeholders(_ metrics: LibraryMetrics, filled: Int) -> Int {
        let screenful = switch metrics.device {
        case .phone: 15
        case .pad: metrics.landscape ? 18 : 20
        case .mac: 21
        }
        return filled < screenful ? max(3, screenful - filled) : 0
    }

    // MARK: - Scrolling

    private func tell(_ atRest: Bool?) {
        guard let atRest else { return }
        Task { await store.setAtRest(atRest) }
    }

    private func scrolled(_ metrics: LibraryMetrics) {
        guard let layout, scroll.viewport > 0 else { return }
        let total = store.total ?? 0
        let into = scroll.offset - scroll.wallTop
        let next = layout.visible(offset: into, viewport: scroll.viewport, count: total)
        if next != scroll.visibleRange {
            scroll.visibleRange = next
        }
        store.show(next)

        let maximum = scroll.maximumOffset
        let long = total > 0 && maximum > 1
        if scroll.isLong != long { scroll.isLong = long }
        let away = scroll.offset > 8
        if scroll.scrolledAway != away { scroll.scrolledAway = away }
        let beyond = scroll.offset > max(60, metrics.heroHeight - metrics.safeTop - 40)
        if !covered, pastHero.wrappedValue != beyond { pastHero.wrappedValue = beyond }
        guard long else { return }
        scroll.fraction = min(1, max(0, scroll.offset / maximum))
        if scroll.scrubberShown {
            if store.sections.isEmpty { Task { await store.loadSections() } }
            let top = maximum - scroll.offset < 2
                ? total - 1
                : layout.topIndex(offset: into + metrics.safeTop, count: total)
            scroll.label = store.sectionLabel(at: top).map(text.sectionLabel) ?? ""
        }
    }

    private func scrub(to fraction: CGFloat) {
        scroll.reveal()
        position.scrollTo(y: fraction * scroll.maximumOffset - scroll.insetTop)
    }

    /// VoiceOver moves a screen at a time.
    private func step(_ direction: Int) {
        scroll.reveal()
        let target = scroll.offset + CGFloat(direction) * scroll.viewport * 0.9
        position.scrollTo(y: min(scroll.maximumOffset, max(0, target)) - scroll.insetTop)
        scroll.scheduleHide()
    }

    // MARK: - Query

    private func change(_ next: WallQuery) {
        let animation: Animation? = reduceMotion ? nil : .spring(response: 0.46, dampingFraction: 0.9)
        position.scrollTo(edge: .top)
        Task {
            scroll.visibleRange = 0..<0
            await store.setQuery(next)
            withAnimation(animation) { scrolled(after: next) }
        }
    }

    /// Posters for the first screen, before the scroll view reports again.
    private func scrolled(after query: WallQuery) {
        guard let layout, store.query == query else { return }
        scroll.visibleRange = layout.visible(offset: scroll.offset - scroll.wallTop,
                                             viewport: scroll.viewport, count: store.total ?? 0)
        store.show(scroll.visibleRange)
    }

    #if DEBUG
    /// Puts the page where the named state of the prototype has it.
    private func stageSample() async {
        guard !stagedSample else { return }
        stagedSample = true
        var query = store.query.cleared
        switch app.configuration.caseName {
        case "filter":
            query.longUnwatched = true
            change(query)
        case "nores":
            query.category = .animation
            query.hdr = true
            change(query)
        case "sort": await openMenu(.sort)
        case "year": await openMenu(.year)
        case "genre": await openMenu(.genre)
        case "big", "scrub":
            try? await Task.sleep(for: .milliseconds(500))
            guard let layout, let total = store.total, total > 0 else { return }
            let index = Int(Double(total) * 0.36)
            let top: CGFloat = device == .phone ? 96 : device == .mac ? 56 : 44
            let target = scroll.wallTop + layout.origin(of: index).y - top
            position.scrollTo(y: target - scroll.insetTop)
            await store.loadSections()
            try? await Task.sleep(for: .milliseconds(300))
            scroll.reveal()
            scroll.pinned = app.configuration.caseName == "scrub"
            scroll.scrubberShown = true
            scrolled(LibraryMetrics(device: device, size: CGSize(width: 0, height: 0), safeTop: 54, safeBottom: 0))
        default:
            break
        }
    }

    private func openMenu(_ kind: LibraryMenu) async {
        try? await Task.sleep(for: .milliseconds(500))
        menu = kind
    }
    #endif
}

private extension View {
    /// Light status bar text while the dark picture is under it.
    @ViewBuilder
    func libraryStatusBar(overPicture: Bool) -> some View {
        #if os(iOS)
        modifier(LibraryStatusBar(overPicture: overPicture))
        #else
        self
        #endif
    }
}

#if os(iOS)
private struct LibraryStatusBar: ViewModifier {
    let overPicture: Bool
    @Environment(\.colorScheme) private var colorScheme

    func body(content: Content) -> some View {
        content.veloxStatusBarStyle(overPicture || colorScheme == .dark ? .lightContent : .darkContent)
    }
}
#endif

/// The page's backdrop: the picture's colours near the top, the plain page
/// colour by the time the wall begins.
private struct LibraryBackdrop: View {
    let image: ImageRef
    let palette: VeloxPalette

    var body: some View {
        ZStack {
            AmbientBackdrop(ref: image, strength: palette.isLight ? 0.78 : 0.74)
            GeometryReader { proxy in
                LinearGradient(stops: [
                    .init(color: palette.background.opacity(0), location: 0.55),
                    .init(color: palette.background.opacity(0.35), location: 0.71),
                    .init(color: palette.background.opacity(0.75), location: 0.80),
                    .init(color: palette.background.opacity(0.92), location: 1),
                ], startPoint: .top, endPoint: .bottom)
                .frame(height: proxy.size.height)
            }
            .ignoresSafeArea()
        }
        .allowsHitTesting(false)
    }
}

/// Keeps the status bar readable once the page has scrolled under it: what is
/// below is blurred and fades out rather than being cut off.
private struct StatusFade: View {
    let scroll: LibraryScrollModel
    let palette: VeloxPalette
    let height: CGFloat

    var body: some View {
        ZStack {
            Rectangle().fill(.ultraThinMaterial)
            LinearGradient(
                stops: [
                    .init(color: palette.background.opacity(0.82), location: 0.45),
                    .init(color: palette.background.opacity(0), location: 1),
                ],
                startPoint: .top, endPoint: .bottom
            )
        }
        .mask {
            LinearGradient(stops: [
                .init(color: .black, location: 0.6),
                .init(color: .clear, location: 1),
            ], startPoint: .top, endPoint: .bottom)
        }
        .frame(height: height + 32)
        .opacity(scroll.scrolledAway ? 1 : 0)
        .animation(.easeOut(duration: 0.2), value: scroll.scrolledAway)
        .ignoresSafeArea()
        .allowsHitTesting(false)
    }
}
