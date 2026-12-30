# Velox Apple App (SwiftUI)

This directory contains the native SwiftUI app for iPhone, iPad and Mac. It shares one SwiftUI codebase and currently uses Debug-only sample data; it does not link Rust or libmpv yet.

## Requirements

- Xcode 27.3 or newer with iOS 18.0+ and macOS 15.0+ SDKs.
- Optional `iosApp/Config/Local.xcconfig` for device signing (`DEVELOPMENT_TEAM = ...`). It is not committed and simulator/Mac builds work without it.

## Build from the terminal

All build products go to `/private/tmp/velox-apple-build` (delete it when finished).

```sh
cd iosApp

# iPhone Simulator (generic device)
xcodebuild -project Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath /private/tmp/velox-apple-build \
  -jobs 4 CODE_SIGNING_ALLOWED=NO build

# iPad Simulator (same universal app, explicitly targeting iPad)
xcodebuild -project Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath /private/tmp/velox-apple-build \
  -jobs 4 CODE_SIGNING_ALLOWED=NO build

# Native Mac (not Catalyst)
xcodebuild -project Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'platform=macOS' -derivedDataPath /private/tmp/velox-apple-build \
  -jobs 4 CODE_SIGNING_ALLOWED=NO build

# Release build (empty library, no sample assets)
xcodebuild -project Velox.xcodeproj -scheme Velox -configuration Release \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath /private/tmp/velox-apple-build \
  -jobs 4 CODE_SIGNING_ALLOWED=NO build
```

## Unit tests

Run on an already-booted iOS simulator that was created for this purpose (see `scripts/screenshots.sh` for creating throwaway `velox-ui-*` simulators):

```sh
xcodebuild -project Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'platform=iOS Simulator,id=<UDID>' \
  -derivedDataPath /private/tmp/velox-apple-build -jobs 4 \
  CODE_SIGNING_ALLOWED=NO test
```

## Logic tests without Xcode

`Package.swift` builds `Velox/Models` and `Velox/Support` with their tests, so anything placed in those folders must not need UIKit or SwiftUI. It needs Swift 6.2 or newer and also runs on Linux. From the repository root:

```sh
python3 iosApp/scripts/generate-strings.py
swift test --package-path iosApp
```

## Debug launch arguments

The Debug build supports direct navigation for screenshots:

- `-uiPage detail|quality|series|library|sources|search|player`
- `-uiCase default|noBackdrop|noArtwork|noOverview|noCast|singleVersion|originalOnly|unwatched|watched|sourceOffline|mixedOffline|longTitle|englishLongTitle|colorTitle|singleSeason|multiSeason|sixtyEpisodes|thousandEpisodes|twelveSeasons|allWatched|showOffline|loading|failure`
- `-uiAppearance light|dark`
- `-uiLang zh-Hans|en`
- `-uiSize accessibility5` (or any Dynamic Type size name)
- `-snapshot <path>` (macOS Debug window snapshot with `-snapshotSize 1280x800`)

## Sample assets and screenshots

- `node scripts/generate-artwork.mjs` regenerates the Debug-only 1600×1000 artwork and title logos from `docs/prototype/ui.html` into `DebugAssets/SampleAssets.xcassets`.
- `scripts/screenshots.sh` builds and captures all requested screenshots into `/private/tmp/velox-apple-ui-2`, including side-by-side prototype comparisons, UI-test screenshot attachments exported with `xcrun xcresulttool export attachments`, and macOS Debug window snapshots. It creates temporary `velox-ui-*` simulators, rotates devices with real interface orientation in UI tests, and deletes the simulators afterwards.
