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
    let appearance: AppearancePreference
    let imageCache: any ImageCacheClient

    init(
        client: any LibraryClient,
        configuration: LaunchConfiguration,
        initialLibraryPath: [LibraryRoute] = [],
        browse: any LibraryBrowseClient = EmptyLibraryBrowseClient()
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
        sources = .forLaunch(configuration, browse: browse)
        #if DEBUG
        appearance = AppearancePreference(defaults: SourcesSession.debugDefaults(configuration))
        #else
        appearance = AppearancePreference(defaults: .standard)
        #endif
        // Sample screens open no core and keep their sample numbers.
        if let host = CoreBootstrap.host {
            imageCache = CoreImageCacheClient(host: host)
        } else {
            #if DEBUG
            imageCache = SampleImageCacheClient()
            #else
            imageCache = EmptyImageCacheClient()
            #endif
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

    func openLocalFile(_ url: URL) {
        playerPresented = true
        PlayerModel.shared.open(url: url)
    }

    func dismissPlayer() {
        PlayerModel.shared.close()
        playerPresented = false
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
