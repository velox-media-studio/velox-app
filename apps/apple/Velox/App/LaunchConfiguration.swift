import Foundation
import SwiftUI

enum LaunchPage: String, Sendable {
    case library
    case detail
    case quality
    case series
    case sources
    case search
    case player
    case settings
}

enum AppearanceOption: String, Sendable {
    case light
    case dark
}

struct LaunchConfiguration: Sendable {
    var page: LaunchPage = .library
    var caseName: String = "default"
    var appearance: AppearanceOption?
    var languageCode: String?
    var dynamicTypeRaw: String?
    #if DEBUG
    var playFile: String? = nil
    #endif

    init(arguments: [String] = ProcessInfo.processInfo.arguments) {
        // A release build takes nothing from launch arguments.
        #if DEBUG
        func value(after flag: String) -> String? {
            guard let index = arguments.firstIndex(of: flag), arguments.indices.contains(index + 1) else { return nil }
            let next = arguments[index + 1]
            if next.hasPrefix("-") { return nil }
            return next
        }

        if let raw = value(after: "-uiPage"), let page = LaunchPage(rawValue: raw) {
            self.page = page
        }
        if let raw = value(after: "-uiCase") {
            self.caseName = raw
        }
        if let raw = value(after: "-uiAppearance"), let value = AppearanceOption(rawValue: raw) {
            self.appearance = value
        }
        if let raw = value(after: "-uiLang") {
            self.languageCode = raw
        }
        if let raw = value(after: "-uiSize") {
            self.dynamicTypeRaw = raw
        }
        if let raw = value(after: "-playFile") {
            self.playFile = raw
        }
        #endif
    }

    var locale: Locale {
        if let languageCode {
            return Locale(identifier: languageCode)
        }
        return Locale.current
    }

    var dynamicTypeSize: DynamicTypeSize? {
        guard let raw = dynamicTypeRaw?.lowercased() else { return nil }
        switch raw {
        case "xsmall", "extra-small": return .xSmall
        case "small": return .small
        case "medium": return .medium
        case "large": return .large
        case "xlarge", "extra-large": return .xLarge
        case "xxlarge", "extra-extra-large": return .xxLarge
        case "xxxlarge", "extra-extra-extra-large": return .xxxLarge
        case "ax1", "accessibility1", "accessibility-medium": return .accessibility1
        case "ax2", "accessibility2", "accessibility-large": return .accessibility2
        case "ax3", "accessibility3", "accessibility-extra-large": return .accessibility3
        case "ax4", "accessibility4", "accessibility-extra-extra-large": return .accessibility4
        case "ax5", "accessibility5", "accessibility-extra-extra-extra-large": return .accessibility5
        default: return nil
        }
    }
}

#if DEBUG
extension SampleData {
    static func initialPath(for configuration: LaunchConfiguration) -> [LibraryRoute] {
        switch configuration.page {
        case .detail, .quality:
            return [.movie(movieID(forCase: configuration.caseName))]
        case .series:
            return [.show(showID(forCase: configuration.caseName))]
        case .player:
            return [.player(PlayerContext(title: "雾港", startMs: 4_360_000, qualityLabelKey: "detail.original"))]
        case .library, .sources, .search, .settings:
            return []
        }
    }
}
#endif
