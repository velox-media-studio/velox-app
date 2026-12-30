import Foundation
import SwiftUI
import Observation
import VeloxPlayer

@MainActor
@Observable
final class AppModel {
    let client: any LibraryClient
    let configuration: LaunchConfiguration
    let continueWatching: ContinueWatchingItem?
    let initialLibraryPath: [LibraryRoute]
    var playerPresented = false
    let sources: SourcesSession

    init(
        client: any LibraryClient,
        configuration: LaunchConfiguration,
        continueWatching: ContinueWatchingItem?,
        initialLibraryPath: [LibraryRoute] = []
    ) {
        self.client = client
        self.configuration = configuration
        self.continueWatching = continueWatching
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
