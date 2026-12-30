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

var package = Package(
    name: "VeloxLogic",
    defaultLocalization: "en",
    platforms: [.macOS(.v15), .iOS(.v18)],
    targets: [
        .target(
            name: "Velox",
            path: ".",
            exclude: [
                "Config", "DebugAssets", "README.md", "Sources", "Velox.xcodeproj",
                "Velox/App", "Velox/Assets.xcassets", "Velox/Core", "Velox/Design", "Velox/Features",
                ".core-test", "VeloxCoreTests", "VeloxTests", "VeloxUITests", "scripts",
            ] + catalogs,
            sources: ["Velox/Models", "Velox/Support"],
            resources: [.process("Generated/L10n")],
            swiftSettings: swiftSettings
        ),
        .testTarget(
            name: "VeloxTests",
            dependencies: ["Velox"],
            path: "VeloxTests",
            exclude: ["AmbientToneTests.swift", "CoreAppleTests.swift", "PlayerBehaviorTests.swift", "ViewRuleTests.swift"],
            sources: ["FormattingTests.swift", "ModelLoadingTests.swift"],
            swiftSettings: swiftSettings
        ),
    ],
    swiftLanguageModes: [.v6]
)

// The core layer and its tests link the Rust core as a dynamic library.
// scripts/test-swift-core.sh builds it, generates the bindings and sets this.
if let libraryDirectory = Context.environment["VELOX_CORE_LIB_DIR"] {
    package.targets += [
        .systemLibrary(name: "velox_ffiFFI", path: ".core-test/ffi"),
        .target(
            name: "VeloxCoreBindings",
            dependencies: ["velox_ffiFFI"],
            path: ".core-test/swift",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [.unsafeFlags([
                "-L", libraryDirectory, "-lvelox_ffi",
                "-Xlinker", "-rpath", "-Xlinker", libraryDirectory,
            ])]
        ),
        .target(
            name: "VeloxCore",
            dependencies: ["VeloxCoreBindings"],
            path: "Velox/Core",
            swiftSettings: swiftSettings
        ),
        .testTarget(
            name: "VeloxCoreTests",
            dependencies: ["VeloxCore", "VeloxCoreBindings"],
            path: "VeloxCoreTests",
            swiftSettings: swiftSettings
        ),
    ]
}
