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

let package = Package(
    name: "VeloxLogic",
    defaultLocalization: "en",
    platforms: [.macOS(.v15), .iOS(.v18)],
    targets: [
        .target(
            name: "Velox",
            path: ".",
            exclude: [
                "Config", "DebugAssets", "README.md", "Sources", "Velox.xcodeproj",
                "Velox/App", "Velox/Assets.xcassets", "Velox/Design", "Velox/Features",
                "VeloxTests", "VeloxUITests", "scripts",
            ] + catalogs,
            sources: ["Velox/Models", "Velox/Support"],
            resources: [.process("Generated/L10n")],
            swiftSettings: swiftSettings
        ),
        .testTarget(
            name: "VeloxTests",
            dependencies: ["Velox"],
            path: "VeloxTests",
            exclude: ["AmbientToneTests.swift", "ViewRuleTests.swift"],
            sources: ["FormattingTests.swift", "ModelLoadingTests.swift", "SettingsTests.swift"],
            swiftSettings: swiftSettings
        ),
    ],
    swiftLanguageModes: [.v6]
)
