import Foundation
import SwiftUI
import Observation
import VeloxPlayer

@MainActor
@Observable
final class AppModel {
    let client: any LibraryClient
    let browse: any LibraryBrowseClient
    /// Shared by the library page and the bar above the tabs.
    let library: LibraryBrowseStore
    let configuration: LaunchConfiguration
    let initialLibraryPath: [LibraryRoute]
    var playerPresented = false
    /// Sheets of adding or changing a source that are on screen.
    var openSourceSheets = 0
    let sources: SourcesSession
    private let core: CoreHost?
    let appearance: AppearancePreference
    let imageCache: any ImageCacheClient

    init(
        client: any LibraryClient,
        configuration: LaunchConfiguration,
        initialLibraryPath: [LibraryRoute] = [],
        browse: any LibraryBrowseClient = EmptyLibraryBrowseClient(),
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
        sources = .forLaunch(configuration, browse: browse, core: core)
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
        playerPresented = true
        PlayerModel.shared.open(url: url)
    }

    /// Plays a file of a source. False without a core, as on sample screens.
    func play(_ request: SourcePlayRequest) -> Bool {
        // The file was listed by the core, so it is open by now.
        guard let core, case .ready(let services) = core.state else { return false }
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

    func dismissPlayer() {
        playerPresented = false
        // Read the folder again once the progress is saved.
        guard PlayerModel.shared.sourceFile != nil else { return PlayerModel.shared.close() }
        let store = sources.store
        PlayerModel.shared.close {
            Task { await store.refresh() }
        }
    }

    private func stopPlaying(source: UInt64) async {
        guard PlayerModel.shared.sourceFile?.sourceId == source else { return }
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
