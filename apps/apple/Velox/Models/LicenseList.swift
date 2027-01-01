// The components the app is built from and their licenses, from `Licenses.json`
// (written by scripts/generate-licenses.py).
import Foundation

nonisolated struct LicenseList: Decodable, Sendable {
    struct Component: Decodable, Sendable, Identifiable, Hashable {
        /// `playback` (the playback library) or `core` (Rust packages).
        let group: String
        let name: String
        let version: String
        let license: String
        let source: String
        /// Indexes into `texts`.
        let texts: [Int]

        var id: String { "\(group)/\(name)/\(version)" }

        /// The playback library's LGPL parts, which the notice is for.
        var isPlaybackLGPL: Bool { group == "playback" && license.hasPrefix("LGPL") }

        var line: String { version.isEmpty ? license : "\(version) · \(license)" }
    }

    let components: [Component]
    let texts: [String]

    static let empty = LicenseList(components: [], texts: [])

    static func load(from url: URL?) -> LicenseList {
        guard let url, let data = try? Data(contentsOf: url),
              let list = try? JSONDecoder().decode(LicenseList.self, from: data)
        else { return .empty }
        return list
    }

    func group(_ name: String) -> [Component] { components.filter { $0.group == name } }

    /// The license texts in paragraphs: one very long text does not draw.
    func paragraphs(_ component: Component) -> [String] {
        component.texts.flatMap { index in
            texts.indices.contains(index) ? texts[index].components(separatedBy: "\n\n") + ["———"] : []
        }.dropLast().filter { !$0.isEmpty }
    }
}

/// The pages the about rows open.
nonisolated enum AboutLinks {
    static let repository = URL(string: "https://github.com/velox-media-studio/velox-app")!
    static let playbackRepository = URL(string: "https://github.com/velox-media-studio/velox-mpv-builds")!

    static func privacy(_ locale: Locale) -> URL { document("PRIVACY", locale) }
    static func help(_ locale: Locale) -> URL { document("SUPPORT", locale) }

    private static func document(_ name: String, _ locale: Locale) -> URL {
        // Chinese of either script reads the Chinese page, everyone else the English one.
        let suffix = L10n.languageFolder(for: locale).hasPrefix("zh") ? ".zh-CN" : ""
        return repository.appending(path: "blob/main/docs/\(name)\(suffix).md")
    }
}
