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
            sources: [
                "FilePositions.swift",
                "LoopRules.swift",
                "PictureBars.swift",
                "PictureRules.swift",
                "PlaybackLibrary.swift",
                "PlaybackPacing.swift",
                "PlayerErrors.swift",
                "PlayerGestures.swift",
                "PlayerInfoRules.swift",
                "PlayerLifecycle.swift",
                "PlayerRules.swift",
                "PlayerTurning.swift",
                "PlaylistRules.swift",
                "PreviewFrames.swift",
                "PreviewPlacement.swift",
                "QueueListing.swift",
                "Scrub.swift",
                "ScrubDrag.swift",
                "ScrubLanding.swift",
                "SoundRules.swift",
                "SourceOpenTracker.swift",
                "SubtitleRules.swift",
                "SystemPauseRules.swift",
                "UprightLayout.swift",
            ],
            swiftSettings: swiftSettings
        ),
        .target(
            name: "Velox",
            dependencies: coreLibrary == nil ? [] : ["VeloxCoreBindings"],
            path: ".",
            exclude: [
                "Config", "DebugAssets", "Frameworks", "README.md", "Sources", "Velox.xcodeproj",
                "Velox/App", "Velox/AppIcon.icon", "Velox/Assets.xcassets", "Velox/Design", "Velox/Features",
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
            exclude: [
                "AmbientToneTests.swift",
                "AppFolderAppleTests.swift",
                "CoreAppleTests.swift",
                "FilePositionPlayTests.swift",
                "LiveShareAppleTests.swift",
                "PlayerAdjustAppleTests.swift",
                "PlayerHdrOutputTests.swift",
                "PlayerMessageTests.swift",
                "PlayerNetworkLineTests.swift",
                "PlayerPictureAppleTests.swift",
                "PlayerSoundSubtitleAppleTests.swift",
                "PlayQueueAppleTests.swift",
                "PreviewModelAppleTests.swift",
                "PlayerBehaviorTests.swift",
                "SourcePlayAppleTests.swift",
                "SystemPlaybackTests.swift",
                "ViewRuleTests.swift",
            ],
            sources: [
                "AppFolderTests.swift",
                "ArtworkDecodingTests.swift",
                "ArtworkPipelineTests.swift",
                "FileNameTests.swift",
                "FilePositionTests.swift",
                "FormattingTests.swift",
                "GoldenVectorsTests.swift",
                "LaunchCoverTests.swift",
                "LibraryDataRuleTests.swift",
                "LibraryPlaybackTests.swift",
                "LoopRuleTests.swift",
                "ModelLoadingTests.swift",
                "NavigationLayoutTests.swift",
                "NearbyTests.swift",
                "PictureBarsTests.swift",
                "PictureRuleTests.swift",
                "PlaybackLibraryTests.swift",
                "PlaybackPacingTests.swift",
                "PlayerGestureTests.swift",
                "PlayerInfoRuleTests.swift",
                "PlayerLifecycleTests.swift",
                "PlayerRuleTests.swift",
                "PlayerTrackNameTests.swift",
                "PlayerTurningTests.swift",
                "PlaylistRuleTests.swift",
                "PreviewLogicTests.swift",
                "ScrubDragTests.swift",
                "ScrubLandingTests.swift",
                "QualityBadgeTests.swift",
                "ScrubTests.swift",
                "SearchTests.swift",
                "ServerSourceTests.swift",
                "KeptPlacesTests.swift",
                "SettingsTests.swift",
                "SoundRuleTests.swift",
                "SourcePlaybackTests.swift",
                "SourceSetupTests.swift",
                "StatusBarClaimsTests.swift",
                "SubtitleRuleTests.swift",
                "SystemPauseTests.swift",
                "ToastTests.swift",
                "UprightLayoutTests.swift",
                "WallRestTests.swift",
            ],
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
