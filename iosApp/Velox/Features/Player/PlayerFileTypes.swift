import Foundation
import SwiftUI
import UniformTypeIdentifiers
import VeloxPlayer

enum PlayerFileTypes {
    static let extensions = [
        "mp4", "mov", "m4v", "mkv", "webm", "ts", "m2ts", "mts",
        "avi", "flv", "wmv", "rmvb", "rm", "mpg", "mpeg", "vob",
        "3gp", "ogv", "divx"
    ]

    static var allowedContentTypes: [UTType] {
        var types: [UTType] = [.movie, .video, .audiovisualContent]
        var seen = Set(types.map(\.identifier))
        for ext in extensions {
            if let type = UTType(filenameExtension: ext), seen.insert(type.identifier).inserted {
                types.append(type)
            }
        }
        return types
    }

    static func openDroppedFiles(_ urls: [URL], app: AppModel) {
        guard let first = urls.first(where: \.isFileURL) else { return }
        app.openLocalFile(first)
    }
}

extension Notification.Name {
    static let veloxOpenSettings = Notification.Name("io.github.veloxmediastudio.velox.openSettings")
    static let veloxOpenFile = Notification.Name("io.github.veloxmediastudio.velox.openFile")
}
