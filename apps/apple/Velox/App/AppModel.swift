import Foundation
import SwiftUI
import Observation
import VeloxPlayer
@preconcurrency import VeloxCoreBindings

@MainActor
@Observable
final class AppModel {
    let client: any LibraryClient
    let browse: any LibraryBrowseClient
    /// The search page's text and results, kept while other tabs are on screen.
    let search: SearchModel
    /// Shared by the library page and the bar above the tabs.
    let library: LibraryBrowseStore
    let configuration: LaunchConfiguration
    let initialLibraryPath: [LibraryRoute]
    var playerPresented = false
    /// Sheets of adding or changing a source that are on screen.
    var openSourceSheets = 0
    /// Kept here so that a window made later does not bring the cover back.
    var launchCover: LaunchCover
    let sources: SourcesSession
    /// Whether the library knows the picture being opened to be taller than wide.
    private(set) var knownUpright: Bool?
    private let core: CoreHost?
    let appearance: AppearancePreference
    let imageCache: any ImageCacheClient
    let previewCache: any ImageCacheClient
    let storage: any StorageClient
    let scrubPictures: ScrubPicturePreference
    let graphics: GraphicsPreference
    let trackLanguages: TrackLanguagePreference

    init(
        client: any LibraryClient,
        configuration: LaunchConfiguration,
        initialLibraryPath: [LibraryRoute] = [],
        browse: any LibraryBrowseClient = EmptyLibraryBrowseClient(),
        search: any SearchClient = EmptySearchClient(),
        core: CoreHost? = CoreBootstrap.host
    ) {
        self.client = client
        self.browse = browse
        #if DEBUG
        // The picture measurement never pauses, and the wall only reads ahead
        // in a pause; without this it would scroll grey places.
        let measuring = configuration.caseName.hasPrefix("pictures")
        self.library = LibraryBrowseStore(client: browse, settleDelay: measuring ? .zero : .milliseconds(90))
        #else
        self.library = LibraryBrowseStore(client: browse)
        #endif
        self.configuration = configuration
        #if DEBUG
        launchCover = LaunchCover(arguments: ProcessInfo.processInfo.arguments)
        #else
        launchCover = LaunchCover()
        #endif
        self.initialLibraryPath = initialLibraryPath
        self.core = core
        sources = .forLaunch(configuration, browse: browse, core: core)
        #if DEBUG
        // Sample screens never touch what the user searched for.
        let preview = core == nil ? UserDefaults(suiteName: "velox.search.preview") : nil
        preview?.removePersistentDomain(forName: "velox.search.preview")
        self.search = SearchModel(client: search, defaults: preview ?? SourcesSession.debugDefaults(configuration))
        if core == nil { SampleSearchClient.stage(self.search, caseName: configuration.caseName) }
        #else
        self.search = SearchModel(client: search)
        #endif
        #if DEBUG
        appearance = AppearancePreference(defaults: SourcesSession.debugDefaults(configuration))
        PlayerModel.shared.pictureStore = PictureStore(defaults: SourcesSession.debugDefaults(configuration))
        PlayerModel.shared.soundStore = SoundStore(defaults: SourcesSession.debugDefaults(configuration))
        PlayerModel.shared.subtitleStore = SubtitleStore(defaults: SourcesSession.debugDefaults(configuration))
        scrubPictures = ScrubPicturePreference(defaults: SourcesSession.debugDefaults(configuration))
        graphics = GraphicsPreference(defaults: SourcesSession.debugDefaults(configuration))
        trackLanguages = TrackLanguagePreference(defaults: SourcesSession.debugDefaults(configuration))
        #if os(iOS)
        PlayerOrientation.shared.defaults = SourcesSession.debugDefaults(configuration)
        #endif
        #else
        appearance = AppearancePreference(defaults: .standard)
        scrubPictures = ScrubPicturePreference(defaults: .standard)
        graphics = GraphicsPreference(defaults: .standard)
        trackLanguages = TrackLanguagePreference(defaults: .standard)
        #endif
        PlayerModel.shared.prefersMetal = graphics.choice == .metal
        graphics.onChange = { PlayerModel.shared.prefersMetal = $0 == .metal }
        let tell = { [trackLanguages] in
            PlayerModel.shared.trackLanguages = TrackLanguages(
                audio: trackLanguages.audioList, subtitle: trackLanguages.subtitleList)
        }
        tell()
        trackLanguages.onChange = tell
        PlayerModel.shared.setPreviewsEnabled(scrubPictures.isOn)
        scrubPictures.onChange = { PlayerModel.shared.setPreviewsEnabled($0) }
        // Sample screens open no core and keep their sample numbers.
        if let core {
            imageCache = CoreImageCacheClient(
                host: core, playerCacheDirectory: PlayerModel.cacheDirectory())
            previewCache = CorePreviewCacheClient(directory: PlayerModel.cacheDirectory())
            storage = CoreStorageClient(settings: core.settings, playerCacheDirectory: PlayerModel.cacheDirectory())
        } else {
            #if DEBUG
            imageCache = SampleImageCacheClient()
            previewCache = SampleImageCacheClient(bytes: 86_000_000)
            storage = SampleStorageClient()
            #else
            imageCache = EmptyImageCacheClient()
            previewCache = EmptyImageCacheClient()
            storage = EmptyStorageClient()
            #endif
        }
        sources.willRemoveSource = { [weak self] source in await self?.stopPlaying(source: source) }
        let locale = configuration.locale
        PlayerModel.shared.nameItem = { PlayTitle.name(of: $0, locale: locale) }
        PlayerModel.shared.onCloseRequested = { [weak self] in self?.dismissPlayer() }
        #if DEBUG
        if PlayerSelfTest.runFromLaunchArgumentsIfRequested() {
            self.playerPresented = true
        } else if let path = configuration.playFile {
            PlayerModel.shared.open(path: path)
            self.playerPresented = true
        }
        // A test scrolls a page first, then has the player come up over it.
        let arguments = ProcessInfo.processInfo.arguments
        if let index = arguments.firstIndex(of: "-veloxPlayLater"), arguments.indices.contains(index + 1) {
            let url = URL(fileURLWithPath: arguments[index + 1])
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(8))
                self?.openLocalFile(url)
            }
        }
        #endif
    }

    func openLocalFile(_ url: URL) {
        knownUpright = nil
        playerPresented = true
        PlayerModel.shared.open(url: url)
    }

    /// Plays a file of a source. False without a core, as on sample screens.
    func play(_ request: SourcePlayRequest) -> Bool {
        start(request.playerContext)
    }

    /// Plays something from the library. False without a core, as on sample
    /// screens.
    func playLibrary(_ context: PlayerContext) -> Bool {
        start(context)
    }

    /// Everything on screen was listed by the core, so it is open by now.
    private func start(_ context: PlayerContext) -> Bool {
        guard let core, case .ready(let services) = core.state, let target = context.target else {
            return false
        }
        knownUpright = context.videoIsUpright
        playerPresented = true
        PlayerModel.shared.open(PlayRequest(
            core: services.core, target: FfiPlayTarget(target),
            startAt: context.fromStart ? .beginning : .resume, title: context.title,
            file: context.file.map { PlayingSourceFile(sourceId: $0.sourceId, path: $0.path) },
            showTitle: context.showTitle))
        return true
    }

    func dismissPlayer() {
        playerPresented = false
        // Read the folder and the library again once the progress is saved.
        guard PlayerModel.shared.needsRefreshAfterClose else { return PlayerModel.shared.close() }
        let store = sources.store
        let library = library
        PlayerModel.shared.close {
            Task {
                await store.refresh()
                await library.apply(.sources)
            }
        }
    }

    private func stopPlaying(source: UInt64) async {
        guard PlayerModel.shared.playsFrom(source: source) else { return }
        playerPresented = false
        await PlayerModel.shared.closeSourceFile(of: source)
    }

    var locale: Locale { configuration.locale }

    var preferredColorScheme: ColorScheme? {
        switch configuration.appearance {
        case .light: .light
        case .dark: .dark
        // A launch argument wins over what the user picked.
        case nil:
            switch appearance.choice {
            case .light: .light
            case .dark: .dark
            case .system: nil
            }
        }
    }

    var dynamicTypeSizeOverride: DynamicTypeSize? {
        configuration.dynamicTypeSize
    }
}
