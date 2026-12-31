// swift-tools-version: 6.2
// Runs the UI-independent logic and its unit tests with SwiftPM, including on Linux.
// The app itself is built by Velox.xcodeproj; both compile the same files.
// Run scripts/generate-strings.py first: it writes the Generated/L10n folder.
import Foundation
import PackageDescription

// The app's string catalogs. SwiftPM uses the generated .strings files instead.
let catalogs = (FileManager.default.enumerator(atPath: Context.packageDirectory + "/Velox")?
    .allObjects as? [String] ?? [])
    .filter { $0.hasSuffix(".xcstrings") }
    .map { "Velox/" + $0 }

// Matches the Swift settings in Config/Base.xcconfig.
let swiftSettings: [SwiftSetting] = [.defaultIsolation(MainActor.self)]

// With the Rust core the module also holds the core layer and what connects it
// to the screens. scripts/test-swift-core.sh builds the core, generates the
// bindings and sets this.
let coreLibrary = Context.environment["VELOX_CORE_LIB_DIR"]
let coreSources = ["Velox/Core", "Velox/Live"]

var package = Package(
    name: "VeloxLogic",
    defaultLocalization: "en",
    platforms: [.macOS(.v15), .iOS(.v18)],
    targets: [
        // The parts of the player that need neither mpv nor the core.
        .target(
            name: "VeloxPlayerLogic",
            path: "Sources/VeloxPlayer",
            sources: ["Scrub.swift", "SourceOpenTracker.swift", "PlayerGestures.swift", "PlayerRules.swift",
                      "QueueListing.swift", "SystemPauseRules.swift", "PlayerErrors.swift",
                      "PlayerLifecycle.swift", "LoopRules.swift"],
            swiftSettings: swiftSettings
        ),
        .target(
            name: "Velox",
            dependencies: coreLibrary == nil ? [] : ["VeloxCoreBindings"],
            path: ".",
            exclude: [
                "Config", "DebugAssets", "README.md", "Sources", "Velox.xcodeproj",
                "Velox/App", "Velox/Assets.xcassets", "Velox/Design", "Velox/Features",
                ".core-test", "VeloxCoreTests", "VeloxTests", "VeloxUITests", "scripts",
            ] + catalogs + (coreLibrary == nil ? coreSources : []),
            sources: ["Velox/Models", "Velox/Support"] + (coreLibrary == nil ? [] : coreSources),
            resources: [.process("Generated/L10n")],
            swiftSettings: swiftSettings
        ),
        .testTarget(
            name: "VeloxTests",
            dependencies: ["Velox", "VeloxPlayerLogic"],
            path: "VeloxTests",
            exclude: ["AmbientToneTests.swift", "AppFolderAppleTests.swift", "CoreAppleTests.swift",
                      "PlayerBehaviorTests.swift", "SourcePlayAppleTests.swift", "LiveShareAppleTests.swift",
                      "ViewRuleTests.swift", "PlayQueueAppleTests.swift",
                      "SystemPlaybackTests.swift", "PlayerAdjustAppleTests.swift"],
            sources: ["AppFolderTests.swift", "NearbyTests.swift", "ArtworkDecodingTests.swift",
                      "ArtworkPipelineTests.swift", "FormattingTests.swift",
                      "LibraryDataRuleTests.swift", "LibraryPlaybackTests.swift",
                      "ModelLoadingTests.swift", "SourcePlaybackTests.swift",
                      "ScrubTests.swift", "SettingsTests.swift",
                      "SearchTests.swift", "SourceSetupTests.swift", "StatusBarClaimsTests.swift",

                      "PlayerGestureTests.swift", "PlayerRuleTests.swift", "PlayerTrackNameTests.swift",
                      "WallRestTests.swift", "SystemPauseTests.swift", "PlayerLifecycleTests.swift", "LoopRuleTests.swift"],
            swiftSettings: swiftSettings
        ),
    ],
    swiftLanguageModes: [.v6]
)

// The core layer links the Rust core as a dynamic library.
if let coreLibrary {
    package.targets += [
        .systemLibrary(name: "velox_ffiFFI", path: ".core-test/ffi"),
        .target(
            name: "VeloxCoreBindings",
            dependencies: ["velox_ffiFFI"],
            path: ".core-test/swift",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [.unsafeFlags([
                "-L", coreLibrary, "-lvelox_ffi",
                "-Xlinker", "-rpath", "-Xlinker", coreLibrary,
            ])]
        ),
        .testTarget(
            name: "VeloxCoreTests",
            dependencies: ["Velox", "VeloxCoreBindings"],
            path: "VeloxCoreTests",
            swiftSettings: swiftSettings
        ),
    ]
}
