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
    @State private var folderPicker: SourceDetailModel?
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
    /// Whether the window is one whose iPad tabs start as a sidebar. The top
    /// tab bar until the window has been measured: a sidebar there at first
    /// would lie over an upright page.
    @State private var sidebarByDefault = false
    /// The tab Escape goes back to from an empty search field.
    @State private var tabBeforeSearch: AppTab = .library
    #if os(macOS)
    @State private var showMacFilePicker = false
    #else
    /// The settings page pushed over a phone tab.
    @State private var settingsOver: AppTab?
    /// The settings page pushed over the first-run page.
    @State private var firstRunSettings = false
    @Environment(\.horizontalSizeClass) private var sizeClass
    /// Takes the tab bar away under the settings.
    @State private var barSlider = TabBarSlider()
    #endif

    enum AppTab: Hashable {
        case library
        case sources
        case search
        case settings
        /// A source picked in the iPad sidebar.
        case source(UInt64)
        /// A library category picked in the iPad sidebar. The selected tab
        /// stays `library`; this is only what the sidebar highlights.
        case category(WallCategory)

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
            case .library, .search, .settings, .category: false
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
        .modifier(LaunchCoverModifier(model: app, facts: launchFacts))
        .onChange(of: wantsFirstRun, initial: true) { updateFirstRun() }
        .onChange(of: layoutIsHeld) { updateFirstRun() }
        .onChange(of: selectedTab) { old, new in
            if new == .search, old != .search { enterSearch(from: old) }
        }
        .background {
            // Command-F, on the Mac and with a keyboard attached to an iPad.
            Button(SearchText(locale: app.locale)("title")) { showSearch() }
                .keyboardShortcut("f", modifiers: .command)
                .disabled(app.playerPresented || showsFirstRun)
                .opacity(0)
                .accessibilityHidden(true)
        }
        // A core that opens after a failure has not reported its sources.
        .onChange(of: coreIsReady) {
            if coreIsReady { Task { await app.sources.store.refresh() } }
        }
        // Load the playback library once the first page is up and has settled,
        // so that the first play does not wait for it.
        .task(id: app.sources.store.loaded) {
            guard app.sources.store.loaded, (try? await Task.sleep(for: .seconds(1))) != nil else { return }
            PlaybackLibrary.shared.preload()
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

    private var launchFacts: LaunchCover.Facts {
        var facts = LaunchCover.Facts()
        if let core = CoreBootstrap.host, case .failed = core.state { facts.coreFailed = true }
        facts.playerPresented = app.playerPresented
        switch selectedTab {
        case .library, .category: break
        case .sources, .source, .search, .settings: facts.startsElsewhere = true
        }
        #if !os(macOS)
        if settingsOver != nil { facts.startsElsewhere = true }
        #endif
        facts.sourcesLoaded = app.sources.store.loaded
        facts.firstRun = wantsFirstRun == true
        facts.libraryAnswered = wantsFirstRun == false && app.library.phase != .loading
        return facts
    }

    // MARK: First run

    /// `nil` until the sources have been read, so that nothing flashes by.
    private var wantsFirstRun: Bool? {
        let store = app.sources.store
        guard store.loaded else { return nil }
        return FirstRun.wanted(sources: store.state.sources, skipped: app.sources.preferences.skippedFirstRun)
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
            .overlay(alignment: .topTrailing) { FirstRunSkipButton().padding(16) }
            .preferredColorScheme(app.preferredColorScheme)
        #else
        NavigationStack {
            FirstRunView()
                .overlay(alignment: .topTrailing) {
                    HStack(spacing: 10) {
                        FirstRunSkipButton()
                        SettingsGearButton(label: settingsTitle) { firstRunSettings = true }
                            .environment(\.colorScheme, .dark)
                    }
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
            MacSidebar(
                selectedTab: $selectedTab, sources: app.sources, library: app.library,
                showCategory: showCategory)
            Group {
                switch selectedTab {
                case .library, .category:
                    libraryNavigation
                case .sources, .source:
                    sourcesScreen
                case .search:
                    searchScreen
                case .settings:
                    SettingsScreen()
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(VeloxPalette.palette(for: colorScheme).background)
        .preferredColorScheme(app.preferredColorScheme)
        // The sidebar counts the library whichever page is first.
        .task { await app.library.start() }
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
                libraryPage(.library).modifier(pageTint)
            }
            .badge(isPad && sidebarShown ? app.library.overview?.allCount ?? 0 : 0)
            Tab("tab.sources", systemImage: "externaldrive", value: AppTab.sources) {
                sourcesScreen.modifier(pageTint)
            }
            Tab("tab.search", systemImage: "magnifyingglass", value: AppTab.search, role: searchRole) {
                searchScreen.modifier(pageTint)
            }
            TabSection {
                ForEach(padCategories, id: \.self) { category in
                    Tab(value: AppTab.category(category)) {
                        libraryPage(.category(category)).modifier(pageTint)
                    } label: {
                        Label {
                            Text(verbatim: LibraryText(locale: app.locale).category(category))
                        } icon: {
                            Image(systemName: category.icon)
                        }
                    }
                    .badge(app.library.overview?.count(category) ?? 0)
                }
            } header: {
                Text(verbatim: SearchText(locale: app.locale)("categories"))
            }
            .tabPlacement(.sidebarOnly)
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
            // The last tab of the top bar. The sidebar has it at its foot instead
            // of in a row, and the bar of a narrow window leaves it to the gear.
            // Hiding it for the sidebar also takes it off the top bar, so that
            // is only said while the sidebar shows.
            if isPad && sidebarShown {
                settingsTab.defaultVisibility(.hidden, for: .sidebar)
            } else if isPad {
                settingsTab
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
        .defaultAdaptableTabBarPlacement(sidebarByDefault ? .sidebar : .tabBar)
        .background { windowShape }
        .tint(barTint)
        .modifier(SystemTabChrome(accessory: accessory, isAccessoryEnabled: showsAccessory))
        .modifier(SearchTabActivation())
        .environment(barSlider)
    }
    #endif

    #if !os(macOS)
    private var settingsTab: some TabContent<AppTab> {
        Tab(value: AppTab.settings) {
            SettingsScreen().modifier(pageTint)
        } label: {
            Label { Text(verbatim: settingsTitle) } icon: { Image(systemName: "gearshape") }
        }
        .tabPlacement(sizeClass == .compact ? .sidebarOnly : .pinned)
    }

    private var isPad: Bool { UIDevice.current.userInterfaceIdiom == .pad }

    /// Measures the whole window: the keyboard and the bars take nothing off it.
    private var windowShape: some View {
        GeometryReader { proxy in
            Color.clear.onChange(
                of: NavigationLayout.startsWithSidebar(width: proxy.size.width, height: proxy.size.height),
                initial: true
            ) { _, wide in sidebarByDefault = wide }
        }
        .ignoresSafeArea()
    }

    private var settingsTitle: String { SettingsStrings(locale: app.locale)("title") }

    /// The gear of a phone page, and of an iPad window too narrow for the sidebar.
    private func openSettings(over tab: AppTab) -> (() -> Void)? {
        guard !isPad || sizeClass == .compact else { return nil }
        return { settingsOver = tab }
    }

    private func settingsPushed(over tab: AppTab) -> Binding<Bool> {
        Binding(get: { settingsOver == tab }, set: { shown in
            if shown {
                settingsOver = tab
            } else if settingsOver == tab {
                settingsOver = nil
            }
        })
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
        Binding(get: { shownTab }, set: { tab in
            if case .category(let category) = tab { return showCategory(category) }
            // The library row of the sidebar stands for everything.
            if tab == .library, case .category = shownTab { return showCategory(.all) }
            if case .source(let id) = tab {
                app.sources.openSidebar(id)
            } else if tab == .sources, case .source = selectedTab {
                app.sources.open(.home)
            }
            selectedTab = tab
        })
    }
    private var padCategories: [WallCategory] {
        isPad ? app.library.overview?.sidebarCategories ?? [] : []
    }

    /// The tab the bar or sidebar highlights.
    private var shownTab: AppTab {
        let category = app.library.query.category
        guard selectedTab == .library, sidebarShown, padCategories.contains(category) else { return selectedTab }
        return .category(category)
    }

    /// The wall exists only under the row that is selected: two of them would
    /// each tell the store what is on screen.
    @ViewBuilder
    private func libraryPage(_ tab: AppTab) -> some View {
        let isCategory = if case .category = shownTab { true } else { false }
        if tab == shownTab || (tab == .library && !isCategory) {
            libraryNavigation
        } else {
            Color.clear
        }
    }
    #endif

    // MARK: Search and categories

    private func showCategory(_ category: WallCategory) {
        var query = app.library.query
        selectedTab = .library
        // The one already shown keeps its pages and place.
        guard category != query.category else { return }
        libraryPath = []
        app.library.wallOffset = 0
        query.category = category
        Task { await app.library.setQuery(query) }
    }

    private func showSearch() {
        app.search.path = []
        selectedTab = .search
        app.search.focusField()
    }

    /// Coming from a folder of the sources, matches inside it come first.
    private func enterSearch(from tab: AppTab) {
        tabBeforeSearch = tab
        if tab.isSources, case .folder(let folder) = app.sources.current {
            app.search.enter(
                scope: SearchScope(sourceId: folder.sourceId, folder: folder.path),
                name: app.sources.title(of: app.sources.current))
        } else {
            app.search.enter(scope: nil, name: nil)
        }
    }

    private func partialLibrary() async -> PartialLibrary? {
        guard let setup = app.sources.setupClient else { return nil }
        var found: [(source: UInt64, rules: [LibraryFolderRule])] = []
        // A media server's libraries cannot be told from the whole of it.
        for source in app.sources.store.state.sources where !source.kind.isMediaServer {
            guard let rules = try? await setup.libraryFolders(source: source.id) else { continue }
            found.append((source.id, rules))
        }
        return LibraryRules.partial(found)
    }

    /// The folder picker of a source's settings, over the search.
    private func chooseFolders(_ source: UInt64) {
        guard let setup = app.sources.setupClient else { return }
        let model = SourceDetailModel(
            id: source, store: app.sources.store, setup: setup, locale: app.locale, names: app.sources.names)
        folderPicker = model
        Task {
            await model.load()
            model.changeFolders()
        }
    }

    private var searchScreen: some View {
        let store = app.sources.store
        var hasSources = !store.loaded || !store.state.sources.isEmpty
        #if DEBUG
        if app.configuration.caseName == "search-nosource" { hasSources = false }
        #endif
        let actions = SearchActions(
            openFolder: { folder in
                app.sources.open(folder)
                selectedTab = .sources
            },
            play: { await app.sources.playFound($0) },
            showInSources: { file in
                app.sources.show(file)
                selectedTab = .sources
            },
            addSource: { selectedTab = .sources },
            partialLibrary: { await partialLibrary() },
            chooseFolders: { chooseFolders($0) },
            leave: { selectedTab = tabBeforeSearch })
        return SearchScreen(
            model: app.search, hasSources: hasSources, updates: { app.browse.updates() },
            actions: actions, detail: searchDestination
        )
        .background {
            if let folderPicker {
                Color.clear.modifier(SourceSetupSheet(model: folderPicker, session: app.sources))
            }
        }
    }

    @ViewBuilder
    private func searchDestination(_ route: SearchRoute) -> some View {
        let play: (PlayerContext) -> Void = { context in
            if !app.playLibrary(context) { app.search.path.append(.player(context)) }
        }
        switch route {
        case .movie(let id):
            destination(for: .movie(id), onPlay: play)
        case .show(let id, let episode):
            destination(for: .show(id), episode: episode, onPlay: play)
        case .player(let context):
            PlayerPlaceholderView(context: context)
        case .person, .group:
            EmptyView()
        }
    }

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
                        onContinue: openContinue)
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
    /// on a pushed page, never among the file sources and never over search.
    private var showsAccessory: Bool {
        #if !os(macOS)
        if settingsOver != nil { return false }
        #endif
        return app.library.resumeItem != nil && selectedTab != .settings && selectedTab != .search
            && libraryPath.isEmpty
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
    private func destination(
        for route: LibraryRoute, episode: UInt64? = nil, onPlay: ((PlayerContext) -> Void)? = nil
    ) -> some View {
        let onPlay = onPlay ?? play
        switch route {
        case .movie(let id):
            MovieDetailScreen(
                movieId: id,
                client: app.client,
                browse: app.browse,
                initiallyShowQuality: app.configuration.page == .quality,
                zoomNamespace: zoomNamespace,
                onPlay: onPlay
            )
        case .show(let id):
            SeriesDetailScreen(
                showId: id,
                focusEpisode: episode,
                client: app.client,
                browse: app.browse,
                zoomNamespace: zoomNamespace,
                onPlay: onPlay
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
    let library: LibraryBrowseStore
    let showCategory: (WallCategory) -> Void
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let sidebarBackground = colorScheme == .dark ? Color(hex: 0x131316) : Color(hex: 0xEBE8E2)
        VStack(alignment: .leading, spacing: 2) {
            row(.library, icon: "square.grid.2x2", titleKey: "tab.library", palette: palette,
                count: library.overview?.allCount)
            ForEach(library.overview?.sidebarCategories ?? [], id: \.self) { category in
                categoryRow(category, palette: palette)
            }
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

    private func row(
        _ tab: RootView.AppTab, icon: String, titleKey: String, palette: VeloxPalette, count: Int? = nil
    ) -> some View {
        let selected = selectedTab == tab && (tab != .sources || sources.currentSidebarID == nil)
            && (tab != .library || !(library.overview?.sidebarCategories.contains(library.query.category) ?? false))
        return Button {
            if tab == .library { return showCategory(.all) }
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
                if let count, count > 0 { countText(count, palette: palette) }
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

    private func countText(_ count: Int, palette: VeloxPalette) -> some View {
        Text(verbatim: count.formatted(.number.locale(locale)))
            .font(.system(size: 12).monospacedDigit())
            .foregroundStyle(palette.dimText)
    }

    private func categoryRow(_ category: WallCategory, palette: VeloxPalette) -> some View {
        let selected = selectedTab == .library && library.query.category == category
        return Button {
            showCategory(category)
        } label: {
            HStack(spacing: 8) {
                Text(verbatim: LibraryText(locale: locale).category(category))
                    .font(.system(size: 13, weight: selected ? .semibold : .regular))
                    .lineLimit(1)
                Spacer(minLength: 0)
                countText(library.overview?.count(category) ?? 0, palette: palette)
            }
            .foregroundStyle(selected ? palette.text : palette.secondaryText)
            .padding(.leading, 42)
            .padding(.trailing, 10)
            .frame(minHeight: 30)
            .background(
                selected ? palette.onFill : Color.clear,
                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("macSidebar-category-\(category.rawValue)")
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

private extension WallCategory {
    var icon: String {
        switch self {
        case .all: "square.grid.2x2"
        case .movie: "film"
        case .show: "tv"
        case .animation: "sparkles"
        }
    }
}

#if !os(macOS)
/// From iOS 26 picking the search tab can put the cursor in its field at once.
private struct SearchTabActivation: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *), UIDevice.current.userInterfaceIdiom == .phone {
            content.tabViewSearchActivation(.searchTabSelection)
        } else {
            content
        }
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
