import SwiftUI
#if os(macOS)
import AppKit
import UniformTypeIdentifiers
#else
import UIKit
#endif
import VeloxPlayer

struct RootView: View {
    @Environment(AppModel.self) private var app
    @State private var selectedTab: AppTab
    @State private var libraryPath: [LibraryRoute]
    @State private var pastHero = false
    @Namespace private var zoomNamespace
    @Environment(\.colorScheme) private var colorScheme
    @State private var sourcePlay: SourcePlayRequest?
    /// Whether the app is in its first-run layout. It only changes while
    /// neither the settings nor the add source sheet is open.
    @State private var firstRun = false
    /// Whether the iPad is showing the tabs as a sidebar, as the page on screen
    /// reports it.
    @State private var sidebarShown = false
    #if os(macOS)
    @State private var showMacFilePicker = false
    #else
    /// The settings page pushed over a phone tab.
    @State private var settingsOver: AppTab?
    /// The settings page pushed over the first-run page.
    @State private var firstRunSettings = false
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif

    enum AppTab: Hashable {
        case library
        case sources
        case search
        case settings
        /// A source picked in the iPad sidebar.
        case source(UInt64)

        init(page: LaunchPage) {
            switch page {
            case .sources: self = .sources
            case .search: self = .search
            case .settings: self = .settings
            default: self = .library
            }
        }

        var isSources: Bool {
            switch self {
            case .sources, .source: true
            case .library, .search, .settings: false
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
            } else if showsFirstRun {
                firstRunContent
                    .accessibilityHidden(app.playerPresented)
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
        .onChange(of: wantsFirstRun, initial: true) { updateFirstRun() }
        .onChange(of: layoutIsHeld) { updateFirstRun() }
        // A core that opens after a failure has not reported its sources.
        .onChange(of: coreIsReady) {
            if coreIsReady { Task { await app.sources.store.refresh() } }
        }
        .task {
            connectSources()
            #if !os(macOS)
            // A window without the sidebar has no settings tab to start on.
            if selectedTab == .settings, openSettings(over: .library) != nil {
                selectedTab = .library
                settingsOver = .library
            }
            #endif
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
        .onReceive(NotificationCenter.default.publisher(for: .veloxOpenSettings)) { _ in
            selectedTab = .settings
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

    // MARK: First run

    /// `nil` until the sources have been read, so that nothing flashes by.
    private var wantsFirstRun: Bool? {
        let store = app.sources.store
        guard store.loaded else { return nil }
        return FirstRun.wanted(sources: store.state.sources, appFolderHasContent: app.appFolderHasContent)
    }

    /// Changing the layout now would take away what the user is using.
    private var layoutIsHeld: Bool {
        if app.openSourceSheets > 0 { return true }
        #if os(macOS)
        return selectedTab == .settings
        #else
        return selectedTab == .settings || settingsOver != nil || firstRunSettings
        #endif
    }

    private func updateFirstRun() {
        guard let wanted = wantsFirstRun, !layoutIsHeld, wanted != firstRun else { return }
        selectedTab = .library
        libraryPath = []
        firstRun = wanted
    }

    private var showsFirstRun: Bool {
        #if os(macOS)
        // Command-comma leads from the first-run page to the usual layout.
        firstRun && selectedTab != .settings
        #else
        firstRun
        #endif
    }

    /// The first-run page stands alone: no tab bar and no sidebar.
    @ViewBuilder
    private var firstRunContent: some View {
        #if os(macOS)
        FirstRunView()
            .preferredColorScheme(app.preferredColorScheme)
        #else
        NavigationStack {
            FirstRunView()
                .overlay(alignment: .topTrailing) {
                    SettingsGearButton(label: settingsTitle) { firstRunSettings = true }
                        .environment(\.colorScheme, .dark)
                        .padding(.trailing, 16)
                }
                .hiddenNavigationBar()
                .navigationDestination(isPresented: $firstRunSettings) {
                    SettingsScreen(close: { firstRunSettings = false })
                        .hiddenNavigationBar()
                        .background(SystemSwipeBack(wholePage: true))
                }
        }
        .preferredColorScheme(app.preferredColorScheme)
        .veloxStatusBarStyle(firstRunSettings && colorScheme == .light ? .darkContent : .lightContent)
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
                case .settings:
                    SettingsScreen()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(VeloxPalette.palette(for: colorScheme).background)
        .preferredColorScheme(app.preferredColorScheme)
        #else
        tabView
            .preferredColorScheme(pagePreferredColorScheme)
            // The bar needs the library even when another tab is first; the
            // library page reads it itself otherwise.
            .task {
                if selectedTab != .library { await app.library.start() }
            }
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

    /// Search stands on its own at the end of the tab bar. From iOS 27 the
    /// search role no longer does that on the phone; the prominent role does.
    private var searchRole: TabRole {
        if #available(iOS 27.0, *), UIDevice.current.userInterfaceIdiom == .phone {
            return .prominent
        }
        return .search
    }

    private var tabView: some View {
        TabView(selection: tabSelection) {
            Tab("tab.library", systemImage: "square.grid.2x2", value: AppTab.library) {
                libraryNavigation.modifier(pageTint)
            }
            Tab("tab.sources", systemImage: "externaldrive", value: AppTab.sources) {
                sourcesScreen.modifier(pageTint)
            }
            Tab("tab.search", systemImage: "magnifyingglass", value: AppTab.search, role: searchRole) {
                SearchPlaceholderView().modifier(pageTint)
            }
            TabSection {
                ForEach(padSources) { source in
                    Tab(value: AppTab.source(source.id)) {
                        sourcesScreen.modifier(pageTint)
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
            // Reached from the bottom of the sidebar, not from a row in it.
            if isPad {
                Tab(value: AppTab.settings) {
                    SettingsScreen().modifier(pageTint)
                } label: {
                    Label { Text(verbatim: settingsTitle) } icon: { Image(systemName: "gearshape") }
                }
                .tabPlacement(.sidebarOnly)
                .defaultVisibility(.hidden, for: .sidebar)
            }
        }
        .tabViewSidebarBottomBar {
            Button {
                selectedTab = .settings
            } label: {
                Label { Text(verbatim: settingsTitle) } icon: { Image(systemName: "gearshape") }
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 12)
            .background(
                selectedTab == .settings ? VeloxPalette.palette(for: colorScheme).onFill : .clear,
                in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .padding(.horizontal, 8)
            .accessibilityAddTraits(selectedTab == .settings ? .isSelected : [])
            .accessibilityIdentifier("sidebarSettings")
        }
        .tabViewStyle(.sidebarAdaptable)
        .defaultAdaptableTabBarPlacement(.sidebar)
        .tint(barTint)
        .modifier(SystemTabChrome(accessory: accessory, isAccessoryEnabled: showsAccessory))
    }
    #endif

    #if !os(macOS)
    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    private var settingsTitle: String { SettingsStrings(locale: app.locale)("title") }

    /// The gear of a phone page, and of an iPad window too narrow for the sidebar.
    private func openSettings(over tab: AppTab) -> (() -> Void)? {
        guard !isPad || sizeClass == .compact else { return nil }
        return { settingsOver = tab }
    }

    private func settingsPushed(over tab: AppTab) -> Binding<Bool> {
        Binding(get: { settingsOver == tab }, set: { if !$0, settingsOver == tab { settingsOver = nil } })
    }

    /// The accent of the pages, and of the tab bar wherever it writes in it.
    private var lampTint: Color {
        colorScheme == .light ? VeloxPalette.lampInk : Color(hex: 0xFFD9A0)
    }

    /// The sidebar fills its selected row with the tint and writes on it in
    /// white, so in dark mode it needs a deeper amber: white reads on it, and
    /// the other rows' icons still show against the sidebar. The top tab bar
    /// writes in the tint on a near-black pill, so it keeps the lamp colour.
    private var barTint: Color {
        let deepen = colorScheme == .dark && sidebarShown && UIDevice.current.userInterfaceIdiom == .pad
        return deepen ? Color(hex: 0x9A6420) : lampTint
    }

    private var pageTint: PageTint {
        PageTint(tint: lampTint, sidebarShown: $sidebarShown)
    }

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
        #if os(macOS)
        SourcesScreen(session: app.sources, openFile: { app.openLocalFile($0) })
        #else
        SourcesScreen(
            session: app.sources, openFile: { app.openLocalFile($0) },
            settings: openSettings(over: .sources) == nil ? nil : settingsPushed(over: .sources))
        #endif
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
            LibraryView(store: app.library, namespace: zoomNamespace, showSources: { selectedTab = .sources },
                        pastHero: $pastHero, covered: libraryCovered,
                        openSettings: libraryOpenSettings,
                        onContinue: openContinue, missingKey: app.missingMetadataKey)
                #if !os(macOS)
                .navigationDestination(isPresented: settingsPushed(over: .library)) {
                    SettingsScreen(close: { settingsOver = nil })
                        .hiddenNavigationBar()
                        .background(SystemSwipeBack(wholePage: true))
                }
                #endif
                .navigationDestination(for: LibraryRoute.self) { route in
                    destination(for: route)
                }
        }
    }

    private var libraryCovered: Bool {
        #if !os(macOS)
        if settingsOver == .library { return true }
        #endif
        return !libraryPath.isEmpty
    }

    private var libraryOpenSettings: (() -> Void)? {
        #if os(macOS)
        nil
        #else
        openSettings(over: .library)
        #endif
    }

    /// Never over the big picture, which already offers the same thing, never
    /// on a pushed page and never among the file sources.
    private var showsAccessory: Bool {
        #if !os(macOS)
        if settingsOver != nil { return false }
        #endif
        return app.library.resumeItem != nil && selectedTab != .settings && libraryPath.isEmpty
            && !selectedTab.isSources && (selectedTab != .library || pastHero)
    }

    @ViewBuilder
    private var accessory: some View {
        if let item = app.library.resumeItem {
            Button {
                openContinue(item)
            } label: {
                ContinueAccessoryView(item: item)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("continueAccessory")
        }
    }

    @ViewBuilder
    private func destination(for route: LibraryRoute) -> some View {
        switch route {
        case .movie(let id):
            MovieDetailScreen(
                movieId: id,
                client: app.client,
                browse: app.browse,
                initiallyShowQuality: app.configuration.page == .quality,
                zoomNamespace: zoomNamespace,
                moreActions: [],
                onPlay: play
            )
        case .show(let id):
            SeriesDetailScreen(
                showId: id,
                client: app.client,
                browse: app.browse,
                zoomNamespace: zoomNamespace,
                moreActions: [],
                onPlay: play
            )
        case .player(let context):
            PlayerPlaceholderView(context: context)
        }
    }

    /// Without a core there is nothing to play, only a page that says what would.
    private func play(_ context: PlayerContext) {
        if !app.playLibrary(context) {
            selectedTab = .library
            libraryPath.append(.player(context))
        }
    }

    private func openContinue(_ item: ContinueItem) {
        if item.opensDetail, let route = item.detailRoute {
            selectedTab = .library
            libraryPath.append(LibraryView.route(route))
        } else {
            play(.continuing(item, locale: app.locale))
        }
    }
}

#if !os(macOS)
/// Gives a tab's page the lamp accent back, and passes on where the tabs are.
private struct PageTint: ViewModifier {
    let tint: Color
    @Binding var sidebarShown: Bool
    @Environment(\.tabBarPlacement) private var placement

    func body(content: Content) -> some View {
        content
            .tint(tint)
            .onChange(of: placement, initial: true) {
                if let placement { sidebarShown = placement == .sidebar }
            }
    }
}
#endif

#if os(macOS)
struct MacSidebar: View {
    @Binding var selectedTab: RootView.AppTab
    let sources: SourcesSession
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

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
            row(.settings, icon: "gearshape", titleKey: SettingsStrings(locale: locale)("title"), palette: palette)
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
    let item: ContinueItem
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme

    private var palette: VeloxPalette { .palette(for: colorScheme) }
    private var text: LibraryText { LibraryText(locale: locale) }

    var body: some View {
        let title = text.title(item.title, original: item.originalTitle)
        let detail = item.isNextEpisode ? text.continueDetail(item) : text.remaining(item)
        HStack(spacing: 10) {
            LibraryImage(ref: item.pauseFrame ?? item.still ?? item.backdrop ?? item.poster, palette: palette)
                .frame(width: 44, height: 25)
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .circular))
            VStack(alignment: .leading, spacing: 1) {
                Text(verbatim: title)
                    .veloxFont(.rowTitle)
                    .foregroundStyle(palette.text)
                    .lineLimit(1)
                // The minimised bar has little room: drop the length before cutting it off.
                ViewThatFits(in: .horizontal) {
                    Text(verbatim: detail)
                    Text(verbatim: detail.components(separatedBy: " · ").first ?? detail)
                }
                .veloxFont(.tiny)
                .foregroundStyle(palette.secondaryText)
                .lineLimit(1)
            }
            Spacer(minLength: 4)
            Image(systemName: "play.fill")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(palette.lampText)
                .frame(width: 44, height: 44)
        }
        .padding(.leading, 10)
        .padding(.trailing, 6)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Text(verbatim: "\(L10n.string("a11y.continueWatching", locale: locale)) \(title)"))
    }
}
