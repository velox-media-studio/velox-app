// What the settings pages need besides the source clients: the image cache, the
// appearance choice and the rules of the source pages. Foundation only.
import Foundation
import Observation

// MARK: - Image cache

/// Posters and stills kept on this device.
nonisolated protocol ImageCacheClient: Sendable {
    func size() async throws -> UInt64
    func clear() async throws
}

nonisolated struct EmptyImageCacheClient: ImageCacheClient {
    func size() async throws -> UInt64 { 0 }
    func clear() async throws {}
}

#if DEBUG
actor SampleImageCacheClient: ImageCacheClient {
    private var bytes: UInt64 = 1_200_000_000
    func size() async throws -> UInt64 { bytes }
    func clear() async throws { bytes = 0 }
}
#endif

// MARK: - Appearance

nonisolated enum AppearanceChoice: String, Sendable, CaseIterable {
    case system, light, dark
}

/// Remembered across launches.
@MainActor
@Observable
final class AppearancePreference {
    static let key = "appearance"
    @ObservationIgnored private let defaults: UserDefaults

    var choice: AppearanceChoice {
        didSet { defaults.set(choice.rawValue, forKey: Self.key) }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        choice = defaults.string(forKey: Self.key).flatMap(AppearanceChoice.init) ?? .system
    }
}

// MARK: - Source problems

/// What is wrong with a source, and so which button fixes it.
nonisolated enum SourceProblem: Sendable, Equatable {
    case offline
    case wrongPassword
    case certificateUntrusted(Certificate)
    case certificateChanged(Certificate)
    case keychain
    case folderGone

    init?(_ source: SourceItem) {
        switch source.state {
        case .unknown, .connecting, .online: return nil
        case .offline: self = .offline
        case .wrongPassword: self = .wrongPassword
        case .certificateUntrusted(let certificate): self = .certificateUntrusted(certificate)
        case .certificateChanged(_, let presented): self = .certificateChanged(presented)
        case .keychainUnavailable: self = .keychain
        // A missing folder can only be picked again for a local source.
        case .notFound: self = source.kind == .local ? .folderGone : .offline
        }
    }
}

// MARK: - Library folders

nonisolated enum LibraryRules {
    /// The folders the library includes, in path order.
    static func included(_ rules: [LibraryFolderRule]) -> [LibraryFolderRule] {
        rules.filter(\.included).sorted { $0.path < $1.path }
    }

    /// The rules after picking folders again. Exclusions stay as long as a
    /// picked folder is still above them; an exclusion of a picked folder goes.
    static func merged(old: [LibraryFolderRule], picked: [FolderSelection]) -> [LibraryFolderRule] {
        var result = picked.map { LibraryFolderRule(path: $0.path, included: true, kind: $0.kind) }
        result += old.filter { rule in
            !rule.included
                && !picked.contains { $0.path == rule.path }
                && picked.contains { FolderPicks.isParent($0.path, of: rule.path) }
        }
        return result.sorted { $0.path < $1.path }
    }

    /// Included folders that the new picks no longer cover.
    static func removed(old: [LibraryFolderRule], picked: Set<String>) -> [String] {
        included(old).map(\.path).filter { path in
            !picked.contains(path) && !picked.contains { FolderPicks.isParent($0, of: path) }
        }
    }
}
