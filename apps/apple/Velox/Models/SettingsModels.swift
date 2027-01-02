// What the settings pages need besides the source clients: the image cache, the
// appearance choice and the rules of the source pages. Foundation only.
import Foundation
#if canImport(Metal)
import Metal
#endif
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
    private var bytes: UInt64
    init(bytes: UInt64 = 1_200_000_000) { self.bytes = bytes }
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

// MARK: - Graphics API

/// What the picture is drawn through, as chosen. Remembered across launches.
enum GraphicsChoice: String, CaseIterable {
    case moltenvk, metal

    /// A product name, the same in every language.
    var name: String { self == .metal ? "Metal" : "MoltenVK" }
}

/// Whether this device can be offered Metal. The Metal renderer needs linear
/// filtering of 32-bit float textures, without which HDR colors come out wrong.
nonisolated enum MetalSupport {
    static func onThisDevice() -> Bool {
        #if canImport(Metal)
        MTLCreateSystemDefaultDevice()?.supports32BitFloatFiltering ?? false
        #else
        false
        #endif
    }
}

@MainActor
@Observable
final class GraphicsPreference {
    static let key = "graphicsAPI"
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored var onChange: ((GraphicsChoice) -> Void)?

    /// Without Metal there is nothing to choose: MoltenVK is used, whatever
    /// was chosen before. Finding out creates the Metal device, which costs
    /// launch time, so it waits until something asks and is then remembered.
    var offersChoice: Bool {
        if let support { return support }
        let found = supportsMetal()
        support = found
        return found
    }
    @ObservationIgnored private var support: Bool?
    @ObservationIgnored private let supportsMetal: () -> Bool

    var choice: GraphicsChoice {
        didSet {
            defaults.set(choice.rawValue, forKey: Self.key)
            onChange?(choice)
        }
    }

    init(defaults: UserDefaults = .standard, supportsMetal: @escaping () -> Bool = MetalSupport.onThisDevice) {
        self.defaults = defaults
        self.supportsMetal = supportsMetal
        // Only a stored Metal choice has to be checked at launch.
        if defaults.string(forKey: Self.key).flatMap(GraphicsChoice.init) == .metal {
            let found = supportsMetal()
            support = found
            choice = found ? .metal : .moltenvk
        } else {
            choice = .moltenvk
        }
    }
}

// MARK: - Seek bar pictures

/// Whether a drag on the progress bar shows pictures. Remembered across launches.
@MainActor
@Observable
final class ScrubPicturePreference {
    static let key = "scrubPictures"
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored var onChange: ((Bool) -> Void)?

    var isOn: Bool {
        didSet {
            defaults.set(isOn, forKey: Self.key)
            onChange?(isOn)
        }
    }

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        isOn = defaults.object(forKey: Self.key) as? Bool ?? true
    }
}

// MARK: - Preferred tracks

/// The audio and subtitle languages a video opens with. Remembered across
/// launches.
@MainActor
@Observable
final class TrackLanguagePreference {
    static let audioKey = "preferredAudioLanguage"
    static let subtitleKey = "preferredSubtitleLanguage"
    /// What can be chosen, each under its own name, the same in every language.
    nonisolated static let languages: [(code: String, name: String)] = [
        ("zh-Hans", "简体中文"), ("zh-Hant", "繁體中文"), ("en", "English"), ("ja", "日本語"),
        ("ko", "한국어"), ("fr", "Français"), ("de", "Deutsch"), ("es", "Español"),
        ("pt", "Português"), ("it", "Italiano"), ("ru", "Русский"), ("th", "ไทย"),
        ("vi", "Tiếng Việt"), ("id", "Bahasa Indonesia"), ("ar", "العربية"), ("hi", "हिन्दी"),
    ]

    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let system: () -> [String]
    @ObservationIgnored var onChange: (() -> Void)?

    /// `nil` leaves the choice to the file.
    var audio: String? {
        didSet { save(audio, Self.audioKey) }
    }

    /// `nil` follows the system.
    var subtitle: String? {
        didSet { save(subtitle, Self.subtitleKey) }
    }

    init(defaults: UserDefaults = .standard, system: @escaping () -> [String] = { Locale.preferredLanguages }) {
        self.defaults = defaults
        self.system = system
        audio = defaults.string(forKey: Self.audioKey)
        subtitle = defaults.string(forKey: Self.subtitleKey)
    }

    /// Empty for the file's own default track.
    var audioList: [String] {
        audio.map { Self.unique([$0] + system()) } ?? []
    }

    var subtitleList: [String] {
        Self.unique((subtitle.map { [$0] } ?? []) + system())
    }

    nonisolated static func name(of code: String) -> String {
        languages.first { $0.code == code }?.name ?? code
    }

    private static func unique(_ codes: [String]) -> [String] {
        var seen: Set<String> = []
        return codes.filter { seen.insert($0).inserted }
    }

    private func save(_ code: String?, _ key: String) {
        defaults.set(code, forKey: key)
        onChange?()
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

/// That the library holds less than the sources do.
nonisolated struct PartialLibrary: Sendable, Equatable {
    /// How many folders the library includes, over all sources.
    var folders: Int
    /// A source that is not included as a whole.
    var source: UInt64
}

nonisolated enum LibraryRules {
    /// Nothing when every source is included as a whole, and when nothing at
    /// all is included.
    static func partial(_ sources: [(source: UInt64, rules: [LibraryFolderRule])]) -> PartialLibrary? {
        func isWhole(_ rules: [LibraryFolderRule]) -> Bool {
            rules.allSatisfy(\.included) && rules.contains { $0.path.isEmpty }
        }
        let folders = sources.reduce(0) { $0 + included($1.rules).count }
        guard folders > 0, let first = sources.first(where: { !isWhole($0.rules) }) else { return nil }
        return PartialLibrary(folders: folders, source: first.source)
    }

    /// The folders the library includes, in the order they are kept.
    static func included(_ rules: [LibraryFolderRule]) -> [LibraryFolderRule] {
        rules.filter(\.included)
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
