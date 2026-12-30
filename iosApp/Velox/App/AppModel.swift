import Foundation
import SwiftUI
import Observation

@MainActor
@Observable
final class AppModel {
    let client: any LibraryClient
    let configuration: LaunchConfiguration
    let continueWatching: ContinueWatchingItem?
    let initialLibraryPath: [LibraryRoute]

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
