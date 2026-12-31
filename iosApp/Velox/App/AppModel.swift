import Foundation
import SwiftUI
import Observation
import VeloxPlayer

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
    let sources: SourcesSession
    private let core: CoreHost?
    /// Finds what to hand the player when something in the library is played.
    /// Nil on sample screens.
    private(set) var playback: LibraryPlayback?
    /// Whether this build cannot look titles up online.
    let missingMetadataKey: Bool
    let appearance: AppearancePreference
    let imageCache: any ImageCacheClient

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
        self.initialLibraryPath = initialLibraryPath
        self.core = core
        missingMetadataKey = core != nil
            && CoreSettings.cleanedKey(
                Bundle.main.object(forInfoDictionaryKey: "VeloxTMDBKey") as? String) == nil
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
        #else
        appearance = AppearancePreference(defaults: .standard)
        #endif
        // Sample screens open no core and keep their sample numbers.
        if let core {
            imageCache = CoreImageCacheClient(host: core)
        } else {
            #if DEBUG
            imageCache = SampleImageCacheClient()
            #else
            imageCache = EmptyImageCacheClient()
            #endif
        }
        sources.willRemoveSource = { [weak self] source in await self?.stopPlaying(source: source) }
        if core != nil, let titles = client as? CoreLibraryClient {
            let locale = configuration.locale
            playback = LibraryPlayback(page: self) { fileId, title in
                try await titles.playTarget(fileId: fileId, title: .movie(title), locale: locale)
            }
        }
        #if DEBUG
        if PlayerSelfTest.runFromLaunchArgumentsIfRequested() {
            self.playerPresented = true
        } else if let path = configuration.playFile {
            PlayerModel.shared.open(path: path)
            self.playerPresented = true
        }
        #endif
    }

    /// Whether there is anything in the app's own folder; `nil` until looked at.
    var appFolderHasContent: Bool? {
        guard let folder = CoreBootstrap.appFolder else { return false }
        return folder.hasContent
    }

    func openLocalFile(_ url: URL) {
        playback?.cancel()
        playerPresented = true
        PlayerModel.shared.open(url: url)
    }

    /// Plays a file of a source. False without a core, as on sample screens.
    func play(_ request: SourcePlayRequest) -> Bool {
        // The file was listed by the core, so it is open by now.
        guard let core, case .ready(let services) = core.state else { return false }
        playback?.cancel()
        playerPresented = true
        PlayerModel.shared.openSourceFile(SourceFileRequest(
            core: services.core,
            sourceId: request.folder.sourceId,
            path: request.file.path,
            fileId: request.file.fileId,
            title: request.file.title ?? request.file.name,
            startAt: request.resume ? .resume : .beginning
        ))
        return true
    }

    /// Plays something from the library. False without a core, as on sample
    /// screens.
    func playLibrary(_ context: PlayerContext) -> Bool {
        guard let playback else { return false }
        playback.play(context)
        return true
    }

    func dismissPlayer() {
        playerPresented = false
        playback?.cancel()
        // Read the folder and the library again once the progress is saved.
        guard PlayerModel.shared.sourceFile != nil else { return PlayerModel.shared.close() }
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
        guard PlayerModel.shared.sourceFile?.sourceId == source else { return }
        playback?.cancel()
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

extension AppModel: LibraryPlayerPage {
    func prepare(title: String) {
        playerPresented = true
        PlayerModel.shared.prepare(title: title)
    }

    func open(_ target: LibraryPlayTarget, fromStart: Bool) {
        guard let core, case .ready(let services) = core.state else { return failed() }
        PlayerModel.shared.openSourceFile(SourceFileRequest(
            core: services.core,
            sourceId: target.sourceId,
            path: target.path,
            fileId: target.fileId,
            title: target.title,
            startAt: fromStart ? .beginning : .resume
        ))
    }

    func failed() {
        PlayerModel.shared.failPreparing()
    }
}
