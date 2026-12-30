import SwiftUI
#if os(macOS)
import AppKit
import UniformTypeIdentifiers
#endif
import VeloxPlayer

struct RootView: View {
    @Environment(AppModel.self) private var app
    @State private var selectedTab: AppTab
    @State private var libraryPath: [LibraryRoute]
    @Namespace private var zoomNamespace
    @Environment(\.colorScheme) private var colorScheme
    @State private var sourcePlay: SourcePlayRequest?
    #if os(macOS)
    @State private var showMacFilePicker = false
    #endif

    enum AppTab: Hashable {
        case library
        case sources
        case search
        /// A source picked in the iPad sidebar.
        case source(UInt64)

        init(page: LaunchPage) {
            switch page {
            case .sources: self = .sources
            case .search: self = .search
            default: self = .library
            }
        }

        var isSources: Bool {
            switch self {
            case .sources, .source: true
            case .library, .search: false
            }
        }
    }

    init(initialTab: AppTab = .library, initialLibraryPath: [LibraryRoute] = []) {
        _selectedTab = State(initialValue: initialTab)
        _libraryPath = State(initialValue: initialLibraryPath)
    }

    var body: some View {
        ZStack {
            // A file opened from elsewhere still plays over the failure page.
            if let core = CoreBootstrap.host, case .failed = core.state {
                let palette = VeloxPalette.palette(for: colorScheme)
                FailureStateView(palette: palette) { core.retry() }
                    .background(palette.background.ignoresSafeArea())
            } else {
                platformContent
                    .accessibilityHidden(app.playerPresented)
            }
            if app.playerPresented {
                // No `ignoresSafeArea` here: the page fills the screen itself and
                // keeps its controls clear of the status bar.
                PlayerScreenView(onClose: { app.dismissPlayer() })
                    .transition(.opacity)
                    .zIndex(20)
            }
        }
        .task { connectSources() }
        // A core that opens after a failure has not reported its sources.
        .onChange(of: coreIsReady) {
            if coreIsReady { Task { await app.sources.store.refresh() } }
        }
        #if os(macOS)
        .sheet(item: $sourcePlay) { request in
            PlayerPlaceholderView(context: request.playerContext)
                .frame(minWidth: 800, minHeight: 500)
        }
        #else
        .fullScreenCover(item: $sourcePlay) { request in
            PlayerPlaceholderView(context: request.playerContext)
        }
        #endif
        #if os(macOS)
        .onReceive(NotificationCenter.default.publisher(for: .veloxOpenFile)) { _ in
            showMacFilePicker = true
        }
        .fileImporter(
            isPresented: $showMacFilePicker,
            allowedContentTypes: PlayerFileTypes.allowedContentTypes,
            allowsMultipleSelection: false
        ) { result in
            if case .success(let urls) = result, let url = urls.first {
                app.openLocalFile(url)
            }
        }
        .onDrop(of: [UTType.fileURL.identifier], isTargeted: nil) { providers in
            guard let provider = providers.first else { return false }
            provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
                var droppedURL: URL?
                if let url = item as? URL {
                    droppedURL = url
                } else if let data = item as? Data {
                    droppedURL = URL(dataRepresentation: data, relativeTo: nil)
                } else if let string = item as? String {
                    droppedURL = URL(string: string)
                }
                if let droppedURL, droppedURL.isFileURL {
                    DispatchQueue.main.async {
                        app.openLocalFile(droppedURL)
                    }
                }
            }
            return true
        }
        #endif
    }

    @ViewBuilder
    private var platformContent: some View {
        #if os(macOS)
        HStack(spacing: 0) {
            MacSidebar(selectedTab: $selectedTab, sources: app.sources)
            Group {
                switch selectedTab {
                case .library:
                    libraryNavigation
                case .sources, .source:
                    sourcesScreen
                case .search:
                    SearchPlaceholderView()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(VeloxPalette.palette(for: colorScheme).background)
        .preferredColorScheme(app.preferredColorScheme)
        #else
        tabView
            .preferredColorScheme(pagePreferredColorScheme)
        #endif
    }

    #if !os(macOS)
    private var pagePreferredColorScheme: ColorScheme? {
        switch libraryPath.last {
        case .movie, .show:
            return nil
        default:
            return app.preferredColorScheme
        }
    }

    private var tabView: some View {
        TabView(selection: tabSelection) {
            Tab("tab.library", systemImage: "square.grid.2x2", value: AppTab.library) {
                libraryNavigation
            }
            Tab("tab.sources", systemImage: "externaldrive", value: AppTab.sources) {
                sourcesScreen
            }
            Tab("tab.search", systemImage: "magnifyingglass", value: AppTab.search, role: .search) {
                SearchPlaceholderView()
            }
            TabSection {
                ForEach(padSources) { source in
                    Tab(value: AppTab.source(source.id)) {
                        sourcesScreen
                    } label: {
                        Label { Text(verbatim: source.name) } icon: { Image(systemName: source.icon) }
                    }
                    .badge(Text(verbatim: source.online ? "●" : "○"))
                    .accessibilityLabel(Text(verbatim: app.sources.strings.joined([
                        source.name, app.sources.strings(source.online ? "state.online" : "state.offline"),
                    ])))
                }
            } header: {
                Text(verbatim: app.sources.strings("sources"))
            }
            .tabPlacement(.sidebarOnly)
        }
        .tabViewStyle(.sidebarAdaptable)
        .defaultAdaptableTabBarPlacement(.sidebar)
        .tint(colorScheme == .light ? VeloxPalette.lampInk : Color(hex: 0xFFD9A0))
        .modifier(SystemTabChrome(accessory: accessory, isAccessoryEnabled: libraryPath.isEmpty && !selectedTab.isSources))
    }
    #endif

    #if !os(macOS)
    private var padSources: [SidebarSource] {
        UIDevice.current.userInterfaceIdiom == .pad ? app.sources.sidebarSources : []
    }

    /// Picking a source in the sidebar opens it; going back to the tab itself
    /// shows all sources again.
    private var tabSelection: Binding<AppTab> {
        Binding(get: { selectedTab }, set: { tab in
            if case .source(let id) = tab {
                app.sources.openSidebar(id)
            } else if tab == .sources, case .source = selectedTab {
                app.sources.open(.home)
            }
            selectedTab = tab
        })
    }
    #endif

    private var sourcesScreen: some View {
        SourcesScreen(session: app.sources, openFile: { app.openLocalFile($0) })
    }

    private var coreIsReady: Bool {
        if case .ready = CoreBootstrap.host?.state { true } else { false }
    }

    private func connectSources() {
        // Without a core there is nothing to play, only a page that says what would.
        app.sources.onPlay = { if !app.play($0) { sourcePlay = $0 } }
        app.sources.onShowMovie = { movie in
            selectedTab = .library
            libraryPath = [.movie(movie)]
        }
        app.sources.store.start()
    }

    private var libraryNavigation: some View {
        NavigationStack(path: $libraryPath) {
            LibraryPlaceholderView(client: app.client, namespace: zoomNamespace)
                .navigationDestination(for: LibraryRoute.self) { route in
                    destination(for: route)
                }
        }
    }

    @ViewBuilder
    private var accessory: some View {
        if let item = app.continueWatching {
            Button {
                openContinue(item)
            } label: {
                ContinueAccessoryView(item: item)
            }
            .buttonStyle(.plain)
        } else {
            EmptyView()
        }
    }

    @ViewBuilder
    private func destination(for route: LibraryRoute) -> some View {
        switch route {
        case .movie(let id):
            MovieDetailScreen(
                movieId: id,
                client: app.client,
                initiallyShowQuality: app.configuration.page == .quality,
                zoomNamespace: zoomNamespace,
                moreActions: [],
                onPlay: { context in libraryPath.append(.player(context)) }
            )
        case .show(let id):
            SeriesDetailScreen(
                showId: id,
                client: app.client,
                zoomNamespace: zoomNamespace,
                moreActions: [],
                onPlay: { context in libraryPath.append(.player(context)) }
            )
        case .player(let context):
            PlayerPlaceholderView(context: context)
        }
    }

    private func openContinue(_ item: ContinueWatchingItem) {
        let title = item.movie?.title ?? item.show?.title ?? ""
        selectedTab = .library
        libraryPath.append(.player(PlayerContext(
            title: title,
            startMs: item.positionMs,
            qualityLabelKey: "detail.original",
            fileId: item.fileId
        )))
    }
}

#if os(macOS)
struct MacSidebar: View {
    @Binding var selectedTab: RootView.AppTab
    let sources: SourcesSession
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let sidebarBackground = colorScheme == .dark ? Color(hex: 0x131316) : Color(hex: 0xEBE8E2)
        VStack(alignment: .leading, spacing: 2) {
            row(.library, icon: "square.grid.2x2", titleKey: "tab.library", palette: palette)
            row(.sources, icon: "externaldrive", titleKey: "tab.sources", palette: palette)
            ForEach(sources.sidebarSources) { source in
                sourceRow(source, palette: palette)
            }
            row(.search, icon: "magnifyingglass", titleKey: "tab.search", palette: palette)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .padding(.top, 48)
        .padding(.bottom, 12)
        .frame(width: 220, alignment: .leading)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(sidebarBackground)
        .overlay(alignment: .trailing) {
            Rectangle().fill(palette.hairline).frame(width: 0.5)
        }
    }

    private func row(_ tab: RootView.AppTab, icon: String, titleKey: String, palette: VeloxPalette) -> some View {
        let selected = selectedTab == tab && (tab != .sources || sources.currentSidebarID == nil)
        return Button {
            if tab == .sources, selectedTab == .sources { sources.open(.home) }
            selectedTab = tab
        } label: {
            HStack(spacing: 12) {
                Image(systemName: icon)
                    .font(.system(size: 14, weight: .medium))
                    .frame(width: 20)
                    .accessibilityHidden(true)
                Text(LocalizedStringKey(titleKey))
                    .font(.system(size: 14, weight: selected ? .semibold : .regular))
                Spacer(minLength: 0)
            }
            .foregroundStyle(selected ? palette.text : palette.secondaryText)
            .padding(.horizontal, 10)
            .frame(height: 34)
            .background(
                selected ? palette.onFill : Color.clear,
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("macSidebar-\(tab)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func sourceRow(_ source: SidebarSource, palette: VeloxPalette) -> some View {
        let selected = selectedTab == .sources && sources.currentSidebarID == source.id
        return Button {
            selectedTab = .sources
            sources.openSidebar(source.id)
        } label: {
            HStack(spacing: 8) {
                Text(verbatim: source.name)
                    .font(.system(size: 13, weight: selected ? .semibold : .regular))
                    .lineLimit(1)
                Spacer(minLength: 0)
                SourceDot(online: source.online, palette: palette)
            }
            .foregroundStyle(selected ? palette.text : palette.secondaryText)
            .padding(.leading, 42)
            .padding(.trailing, 6)
            .frame(minHeight: 30)
            .background(
                selected ? palette.onFill : Color.clear,
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: sources.strings.joined([
            source.name, sources.strings(source.online ? "state.online" : "state.offline"),
        ])))
        .accessibilityIdentifier("macSidebar-source-\(source.id)")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
#endif

struct ContinueAccessoryView: View {
    let item: ContinueWatchingItem
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme

    private var palette: VeloxPalette { .palette(for: colorScheme) }

    private var title: String {
        if locale.identifier.lowercased().hasPrefix("en"), let original = item.movie?.originalTitle ?? item.show?.originalTitle {
            return original
        }
        return item.movie?.title ?? item.show?.title ?? ""
    }

    private var remaining: String {
        let remainingMs = item.durationMs > item.positionMs ? item.durationMs - item.positionMs : 0
        return VeloxFormat.remainingText(milliseconds: remainingMs, locale: locale)
    }

    var body: some View {
        HStack(spacing: 10) {
            ArtworkView(assetName: item.posterImage, palette: palette)
                .frame(width: 40, height: 40)
                .clipShape(Circle())
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: title)
                    .veloxFont(.rowTitle)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                Text(verbatim: remaining)
                    .veloxFont(.tiny)
                    .foregroundStyle(palette.secondaryText)
                    .lineLimit(1)
            }
            Spacer(minLength: 12)
            Image(systemName: "play.fill")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(palette.lampText)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Text(verbatim: "\(L10n.string("a11y.continueWatching", locale: locale)) \(title)"))
    }
}
