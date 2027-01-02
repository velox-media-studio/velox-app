// The settings pages: one column on a phone, categories beside their content on
// iPad and Mac.
import SwiftUI
import UniformTypeIdentifiers

enum SettingsCategory: String, CaseIterable {
    case playback, appearance, library, storage, sources, about

    var icon: String {
        switch self {
        case .playback: "play.circle"
        case .appearance: "sun.max"
        case .library: "square.grid.2x2"
        case .storage: "internaldrive"
        case .sources: "folder"
        case .about: "list.bullet"
        }
    }
}

/// Where the settings pages open, so that a launch argument can ask for one.
struct SettingsStart {
    var category = SettingsCategory.sources
    var showsSources = false
    /// On a phone, where storage is a page of its own.
    var showsStorage = false
    var source: UInt64?
    /// `connection`, `folders`, `certificate`, `remove`, `cache`, `licenses` or
    /// `license:name`.
    var action: String?

    #if DEBUG
    /// `-uiSettings home|sources|playback|appearance|library|storage|about|licenses|license:name|source[:id]` and, for
    /// a source, `connection|folders|certificate|remove`.
    static func fromLaunch() -> SettingsStart {
        var start = SettingsStart()
        let arguments = ProcessInfo.processInfo.arguments
        guard let index = arguments.firstIndex(of: "-uiSettings"), arguments.indices.contains(index + 1)
        else { return start }
        let parts = arguments[index + 1].split(separator: ":").map(String.init)
        if let category = SettingsCategory(rawValue: parts[0]) { start.category = category }
        switch parts[0] {
        case "sources": start.showsSources = true
        case "storage": start.showsStorage = true
        case "licenses": (start.category, start.action) = (.about, "licenses")
        case "license": (start.category, start.action) = (.about, "license:" + (parts.count > 1 ? parts[1] : ""))
        case "cache": (start.category, start.action) = (.library, "cache")
        case "source", "connection", "folders", "certificate", "remove":
            start.showsSources = true
            start.source = parts.count > 1 ? UInt64(parts[1]) : SampleSourcesClient.nasID
            start.action = parts[0] == "source" ? nil : parts[0]
        default: break
        }
        return start
    }
    #endif

    var showsLicenses: Bool { action?.hasPrefix("license") == true }

    var license: LicenseList.Component? {
        guard let action, action.hasPrefix("license:") else { return nil }
        return LicenseList.bundled.components.first { "license:" + $0.name == action }
    }

    static var initial: SettingsStart {
        #if DEBUG
        fromLaunch()
        #else
        SettingsStart()
        #endif
    }
}

struct SettingsScreen: View {
    /// Closes a pushed page; `nil` where settings are a tab.
    var close: (() -> Void)? = nil
    #if !os(macOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
    #endif

    private var oneColumn: Bool {
        #if os(macOS)
        false
        #else
        UIDevice.current.userInterfaceIdiom != .pad || sizeClass == .compact
        #endif
    }

    var body: some View {
        if let close, oneColumn {
            SettingsPhoneView(close: close)
                #if os(iOS)
                .background(SettingsTabBar())
                #endif
        } else {
            SettingsSplitView(close: close)
        }
    }
}

// MARK: - Phone

private struct SettingsPhoneView: View {
    let close: () -> Void
    @Environment(AppModel.self) private var app
    @State private var showsSources = SettingsStart.initial.showsSources
    @State private var source = SettingsStart.initial.source
    @State private var showsStorage = SettingsStart.initial.showsStorage

    @State private var showsLicenses = SettingsStart.initial.showsLicenses
    @State private var license = SettingsStart.initial.license

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        SettingsPage(top: 7) {
            SettingsHeader(title: strings("title"), backLabel: strings("back"), back: close)
                .padding(.bottom, 14)
            TracksSection(top: 0)
            SettingsGroup {
                Button {
                    showsSources = true
                } label: {
                    SettingsRow(icon: "externaldrive", title: strings("sources")) {
                        SettingsValue(text: strings.summary(app.sources.store.state.sources))
                    }
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("settingsSources")
            }
            PlaybackSection()
            AppearanceSection()
            LibrarySection { showsStorage = true }
            AboutSection { showsLicenses = true }
        }
        .navigationDestination(isPresented: $showsStorage) {
            SettingsPage(top: 7) {
                SettingsHeader(title: strings("storage"), backLabel: strings("back")) { showsStorage = false }
                    .padding(.bottom, 14)
                StorageSection()
            }
            .hiddenNavigationBar()
            .swipeBack()
        }
        .navigationDestination(isPresented: $showsLicenses) {
            SettingsPage(top: 7) {
                LicenseListContent(back: { showsLicenses = false }) { license = $0 }
            }
            .hiddenNavigationBar()
            .swipeBack()
            .navigationDestination(item: $license) { component in
                SettingsPage(top: 7) { LicenseTextContent(component: component) { license = nil } }
                    .hiddenNavigationBar()
                    .swipeBack()
            }
        }
        // The about rows are at the end, for a launch that asks for them.
        .defaultScrollAnchor(SettingsStart.initial.category == .about ? .bottom : .top)
        .task { app.sources.store.start() }
        .navigationDestination(isPresented: $showsSources) {
            SettingsPage(top: 7) {
                SettingsHeader(title: strings("sources"), backLabel: strings("back")) { showsSources = false }
                    .padding(.bottom, 14)
                SettingsSourceList { source = $0 }
            }
            .hiddenNavigationBar()
            .swipeBack()
            .navigationDestination(item: $source) { id in
                SourceDetailView(id: id) { source = nil }
                    .hiddenNavigationBar()
                    .swipeBack()
            }
        }
    }
}

/// A scrolling page on the page colour.
struct SettingsPage<Content: View>: View {
    /// Below the last row, clear of the home indicator where there is one.
    private var bottom: CGFloat {
        #if os(iOS)
        66
        #else
        32
        #endif
    }

    var top: CGFloat
    var leading: CGFloat = 20
    var trailing: CGFloat = 20
    @ViewBuilder var content: Content
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { content }
                .padding(.leading, leading)
                .padding(.trailing, trailing)
                .padding(.top, top)
                .padding(.bottom, bottom)
        }
        #if os(iOS)
        // The tab bar slides away under these pages but keeps its room.
        .ignoresSafeArea(.container, edges: .bottom)
        #endif
        .background(VeloxPalette.palette(for: colorScheme).background.ignoresSafeArea())
    }
}

// MARK: - iPad and Mac

private struct SettingsSplitView: View {
    var close: (() -> Void)?
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @State private var category = SettingsStart.initial.category
    @State private var source = SettingsStart.initial.source
    @State private var showsLicenses = SettingsStart.initial.showsLicenses
    @State private var license = SettingsStart.initial.license

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }
    private var palette: VeloxPalette { .palette(for: colorScheme) }

    var body: some View {
        GeometryReader { proxy in
            // The design measures from the top of the window.
            let safeTop = proxy.safeAreaInsets.top
            #if os(macOS)
            let (listWidth, listTop, detailTop): (CGFloat, CGFloat, CGFloat) = (310, 46, 69)
            #else
            let (listWidth, listTop, detailTop): (CGFloat, CGFloat, CGFloat) = (340, 52, 75)
            #endif
            HStack(spacing: 0) {
                SettingsPage(top: max(0, listTop - safeTop)) {
                    SettingsHeader(title: strings("title"), size: 32, backLabel: strings("back"), back: close)
                        .padding(.bottom, 14)
                    categories
                }
                .frame(width: min(listWidth, proxy.size.width * 0.42))
                Rectangle().fill(palette.hairline).frame(width: 0.5).ignoresSafeArea()
                detail(top: max(0, detailTop - safeTop))
                    .environment(\.veloxToastReach, min(listWidth, proxy.size.width * 0.42) + 0.5)
                    .frame(maxWidth: .infinity)
            }
            .ignoresSafeArea(.container, edges: safeTop < listTop ? [] : .top)
        }
        .background(palette.background.ignoresSafeArea())
        .task { app.sources.store.start() }
    }

    private var categories: some View {
        VStack(spacing: 0) {
            ForEach(Array(SettingsCategory.allCases.enumerated()), id: \.element) { index, item in
                let selected = category == item
                Button {
                    category = item
                    source = nil
                    showsLicenses = false
                    license = nil
                } label: {
                    SettingsRow(icon: item.icon, title: strings(item.rawValue))
                        .background(selected ? palette.hover : .clear)
                        .overlay(alignment: .top) {
                            if index > 0 {
                                Rectangle().fill(palette.hairline).frame(height: 0.5).padding(.leading, 16)
                            }
                        }
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .accessibilityIdentifier("settingsCategory-\(item.rawValue)")
            }
        }
        .background(palette.surface)
        .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
    }

    @ViewBuilder
    private func detail(top: CGFloat) -> some View {
        if category == .sources, let source {
            SourceDetailView(id: source, top: top, leading: 28, trailing: 36) { self.source = nil }
                .id(source)
        } else if category == .about, let license {
            SettingsPage(top: top, leading: 28, trailing: 36) {
                LicenseTextContent(component: license) { self.license = nil }
            }
            .id(license.id)
        } else if category == .about, showsLicenses {
            SettingsPage(top: top, leading: 28, trailing: 36) {
                LicenseListContent(back: { showsLicenses = false }) { license = $0 }
            }
        } else {
            SettingsPage(top: top, leading: 28, trailing: 36) {
                switch category {
                case .sources:
                    Text(verbatim: strings("sources"))
                        .sourceFont(17, .semibold, style: .headline)
                        .foregroundStyle(palette.text)
                        .padding(.bottom, 10)
                        .accessibilityAddTraits(.isHeader)
                    SettingsSourceList { source = $0 }
                case .playback:
                    TracksSection(top: 0)
                    PlaybackSection()
                case .appearance: AppearanceSection(top: 0)
                case .library: LibrarySection(top: 0) { category = .storage }
                case .storage: StorageSection()
                case .about: AboutSection(top: 0) { showsLicenses = true }
                }
            }
        }
    }
}

// MARK: - Sections

struct TracksSection: View {
    var top: CGFloat = 26
    @Environment(AppModel.self) private var app

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        @Bindable var tracks = app.trackLanguages
        SettingsGroup(title: strings("tracks"), top: top) {
            row(
                title: strings("tracks.audio"), unset: strings("tracks.original"),
                choice: $tracks.audio, identifier: "settingsAudioLanguage")
            row(
                title: strings("tracks.subtitle"), unset: strings("appearance.system"),
                choice: $tracks.subtitle, identifier: "settingsSubtitleLanguage")
        }
    }

    private func row(
        title: String, unset: String, choice: Binding<String?>, identifier: String
    ) -> some View {
        let value = choice.wrappedValue.map(TrackLanguagePreference.name) ?? unset
        return Menu {
            Picker(title, selection: choice) {
                Text(verbatim: unset).tag(String?.none)
                ForEach(TrackLanguagePreference.languages, id: \.code) { language in
                    Text(verbatim: language.name).tag(String?.some(language.code))
                }
            }
            .pickerStyle(.inline)
        } label: {
            SettingsRow(title: title) { SettingsValue(text: value) }
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .accessibilityIdentifier(identifier)
        .accessibilityValue(Text(verbatim: value))
    }
}

struct PlaybackSection: View {
    var top: CGFloat = 26
    @Environment(AppModel.self) private var app

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        @Bindable var pictures = app.scrubPictures
        @Bindable var graphics = app.graphics
        SettingsGroup(title: strings("playback"), top: top) {
            SettingsRow(title: strings("playback.preview"), detail: strings("playback.preview.detail")) {
                Toggle(isOn: $pictures.isOn) {
                    Text(verbatim: strings("playback.preview"))
                }
                .labelsHidden()
                .toggleStyle(.switch)
                .accessibilityIdentifier("settingsScrubPictures")
            }
            if graphics.offersChoice {
                Menu {
                    Picker(strings("graphics"), selection: $graphics.choice) {
                        ForEach(GraphicsChoice.allCases, id: \.self) { choice in
                            Text(verbatim: choice.name).tag(choice)
                        }
                    }
                    .pickerStyle(.inline)
                } label: {
                    SettingsRow(title: strings("graphics"), detail: strings("graphics.detail")) {
                        SettingsValue(text: graphics.choice.name)
                    }
                }
                .menuStyle(.button)
                .buttonStyle(.plain)
                .accessibilityIdentifier("settingsGraphics")
                .accessibilityValue(Text(verbatim: graphics.choice.name))
            }
        }
    }
}

struct AppearanceSection: View {
    var top: CGFloat = 26
    @Environment(AppModel.self) private var app

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        @Bindable var appearance = app.appearance
        SettingsGroup(title: strings("appearance"), top: top) {
            Menu {
                Picker(strings("appearance.row"), selection: $appearance.choice) {
                    ForEach(AppearanceChoice.allCases, id: \.self) { choice in
                        Text(verbatim: strings("appearance." + choice.rawValue)).tag(choice)
                    }
                }
                .pickerStyle(.inline)
            } label: {
                SettingsRow(title: strings("appearance.row")) {
                    SettingsValue(text: strings("appearance." + appearance.choice.rawValue))
                }
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .accessibilityIdentifier("settingsAppearance")
            .accessibilityValue(Text(verbatim: strings("appearance." + appearance.choice.rawValue)))
        }
    }
}

struct LibrarySection: View {
    var top: CGFloat = 26
    /// Opens the storage page; the group's last row.
    var openStorage: (() -> Void)? = nil
    @Environment(AppModel.self) private var app
    @State private var storageTotal: UInt64?
    @State private var size: UInt64?
    @State private var confirming = SettingsStart.initial.action == "cache"
    @State private var failed = false
    @State private var previewSize: UInt64?
    @State private var confirmingPreviews = SettingsStart.initial.action == "previews"
    @State private var previewsFailed = false
    @AppStorage(PosterBadgeChoice.key) private var posterBadges = PosterBadgeChoice.off

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        SettingsGroup(title: strings("library"), top: top) {
            Menu {
                Picker(strings("posterBadges"), selection: $posterBadges) {
                    ForEach(PosterBadgeChoice.allCases, id: \.self) { choice in
                        Text(verbatim: strings("posterBadges." + choice.rawValue)).tag(choice)
                    }
                }
                .pickerStyle(.inline)
            } label: {
                SettingsRow(title: strings("posterBadges")) {
                    SettingsValue(text: strings("posterBadges." + posterBadges.rawValue))
                }
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .accessibilityIdentifier("settingsPosterBadges")
            .accessibilityValue(Text(verbatim: strings("posterBadges." + posterBadges.rawValue)))
            Button {
                confirming = true
            } label: {
                SettingsRow(title: strings("cache"), detail: failed ? strings("toast.failed") : nil) {
                    SettingsValue(text: size.map(strings.cacheSize) ?? "")
                }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("settingsCache")
            Button {
                confirmingPreviews = true
            } label: {
                SettingsRow(title: strings("previews"), detail: previewsFailed ? strings("toast.failed") : nil) {
                    SettingsValue(text: previewSize.map(strings.cacheSize) ?? "")
                }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("settingsPreviews")
            if let openStorage {
                Button(action: openStorage) {
                    SettingsRow(title: strings("storage")) {
                        SettingsValue(text: storageTotal.map(strings.cacheSize) ?? "")
                    }
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("settingsStorage")
            }
        }
        .task(id: openStorage == nil) {
            if openStorage != nil { storageTotal = await app.storage.usage().totalBytes }
        }
        .task { size = try? await app.imageCache.size() }
        .alert(strings("cache.clear.title"), isPresented: $confirming) {
            Button(strings("cancel"), role: .cancel) {}
            Button(strings("cache.clear.confirm"), role: .destructive) {
                Task {
                    do {
                        try await app.imageCache.clear()
                        failed = false
                    } catch {
                        failed = true
                    }
                    size = try? await app.imageCache.size()
                }
            }
        } message: {
            Text(verbatim: strings("cache.clear.text"))
        }
        .task { previewSize = try? await app.previewCache.size() }
        .alert(strings("previews.clear.title"), isPresented: $confirmingPreviews) {
            Button(strings("cancel"), role: .cancel) {}
            Button(strings("cache.clear.confirm"), role: .destructive) {
                Task {
                    do {
                        try await app.previewCache.clear()
                        previewsFailed = false
                    } catch {
                        previewsFailed = true
                    }
                    previewSize = try? await app.previewCache.size()
                }
            }
        } message: {
            Text(verbatim: strings("previews.clear.text"))
        }
    }
}

struct AboutSection: View {
    var top: CGFloat = 26
    let openLicenses: () -> Void
    @Environment(AppModel.self) private var app
    @Environment(\.openURL) private var openURL

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    private var version: String {
        func value(_ key: String) -> String { Bundle.main.object(forInfoDictionaryKey: key) as? String ?? "" }
        return strings("version.value", value("CFBundleShortVersionString"), value("CFBundleVersion"))
    }

    var body: some View {
        SettingsGroup(title: strings("about"), top: top) {
            SettingsRow(title: strings("version")) { SettingsValue(text: version, arrow: false) }
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("settingsVersion")
            row("licenses", "settingsLicenses", action: openLicenses)
            row("source", "settingsSourceCode") { openURL(AboutLinks.repository) }
            row("privacy", "settingsPrivacy") { openURL(AboutLinks.privacy(app.locale)) }
            row("help", "settingsHelp") { openURL(AboutLinks.help(app.locale)) }
        }
    }

    private func row(_ key: String, _ identifier: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            SettingsRow(title: strings(key)) { SettingsArrow() }
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(identifier)
    }
}

// MARK: - Source list

struct SettingsSourceList: View {
    let open: (UInt64) -> Void
    @Environment(AppModel.self) private var app
    @Environment(\.colorScheme) private var colorScheme
    @State private var adding: SourceSetupModel?

    private var strings: SettingsStrings { SettingsStrings(locale: app.locale) }

    var body: some View {
        let palette = VeloxPalette.palette(for: colorScheme)
        let state = app.sources.store.state
        SettingsGroup(top: 0) {
            ForEach(state.sources) { source in
                let online = source.state == .online || source.state == .connecting || source.state == .unknown
                let line = strings.sourceLine(source, scanning: state.scans[source.id] != nil)
                let name = app.sources.strings.sourceName(source)
                Button {
                    open(source.id)
                } label: {
                    SettingsRow(icon: icon(source.kind), title: name, detail: line) {
                        HStack(spacing: 13) {
                            SourceDot(online: online, palette: palette)
                            SettingsArrow()
                        }
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: strings.joined([name, line])))
                .accessibilityIdentifier("settingsSource-\(source.id)")
            }
            Button {
                if let client = app.sources.setupClient {
                    adding = SourceSetupModel(client: client)
                }
            } label: {
                SettingsRow(icon: "plus", title: strings("addSource"))
            }
            .buttonStyle(.plain)
            .disabled(app.sources.setupClient == nil)
            .accessibilityIdentifier("settingsAddSource")
        }
        Text(verbatim: strings("sources.footer"))
            .sourceFont(13, style: .footnote)
            .foregroundStyle(palette.dimText)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 12)
            .padding(.top, 16)
            .hostedAddSource($adding)
    }

    private func icon(_ kind: SourceKind) -> String {
        switch kind {
        case .local:
            #if os(macOS)
            "desktopcomputer"
            #else
            UIDevice.current.userInterfaceIdiom == .pad ? "ipad" : "iphone"
            #endif
        case .smb: "externaldrive"
        case .webdav: "cloud"
        case .jellyfin, .emby, .plex: "tv"
        }
    }
}

// MARK: - The add sheet outside the Sources tab

private struct HostedAddSource: ViewModifier {
    @Binding var model: SourceSetupModel?
    @Environment(AppModel.self) private var app
    @State private var opensFileNext = false
    @State private var picksFile = false

    func body(content: Content) -> some View {
        content
            .sheet(item: $model) {
                if opensFileNext {
                    opensFileNext = false
                    picksFile = true
                }
            } content: { setup in
                AddSourceSheet(
                    model: setup, session: app.sources,
                    openFile: {
                        opensFileNext = true
                        model = nil
                    },
                    onFinish: { _ in
                        model = nil
                        Task { await app.sources.store.refresh() }
                    },
                    onLocalFolder: { url in
                        model = nil
                        app.sources.addLocalSource(url)
                    }
                )
                .interactiveDismissDisabled(setup.hasContent || setup.isSaving)
                .onDisappear { setup.discard() }
                #if os(iOS)
                .presentationDragIndicator(.hidden)
                #endif
            }
            .fileImporter(isPresented: $picksFile, allowedContentTypes: PlayerFileTypes.allowedContentTypes) { result in
                if case .success(let url) = result { app.openLocalFile(url) }
            }
    }
}

extension View {
    /// The add source sheet for a page that stays where it is afterwards.
    func hostedAddSource(_ model: Binding<SourceSetupModel?>) -> some View {
        modifier(HostedAddSource(model: model))
    }
}

extension View {
    /// Keeps the swipe back that hiding the bar would take away.
    @ViewBuilder
    fileprivate func swipeBack() -> some View {
        #if os(iOS)
        background(SystemSwipeBack(wholePage: true))
        #else
        self
        #endif
    }
}
