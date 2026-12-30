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
    let sources: SourcesSession

    init(
        client: any LibraryClient,
        configuration: LaunchConfiguration,
        initialLibraryPath: [LibraryRoute] = [],
        browse: any LibraryBrowseClient = EmptyLibraryBrowseClient()
    ) {
        self.client = client
        self.browse = browse
        self.library = LibraryBrowseStore(client: browse)
        self.configuration = configuration
        self.initialLibraryPath = initialLibraryPath
        sources = .forLaunch(configuration)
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
        case nil: nil
        }
    }

    var dynamicTypeSizeOverride: DynamicTypeSize? {
        configuration.dynamicTypeSize
    }
}
