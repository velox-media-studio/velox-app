# iosApp (SwiftUI + libmpv)

The native SwiftUI app for iPhone, iPad and Mac, sharing one codebase. It plays
local video files through the Rust core and libmpv. The library screens still
show Debug-only sample data.

## Requirements

- Xcode 27.3 or newer with iOS 18.0+ and macOS 15.0+ SDKs.
- A stable Rust toolchain with the targets `aarch64-apple-ios`,
  `aarch64-apple-ios-sim` and `aarch64-apple-darwin`.
- Optional `iosApp/Config/Local.xcconfig` for device signing
  (`DEVELOPMENT_TEAM = ...`). It is not committed, and Simulator and Mac builds
  work without it.

## Build

Three commands from a clean checkout (macOS, Xcode with iOS simulator runtimes):

```bash
# 1. Fetch the pinned Libmpv + MoltenVK xcframeworks (cached, SHA256 verified)
./scripts/fetch-mpv.sh apple

# 2. Build the Rust core, generate Swift bindings, and link VeloxCore.xcframework
./scripts/build-apple.sh --slice all --profile debug

# 3. Build the app for Mac (or use the same scheme with an iOS Simulator destination)
xcodebuild -project iosApp/Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'platform=macOS' -derivedDataPath iosApp/build/DerivedData build
open iosApp/build/DerivedData/Build/Products/Debug/Velox.app
```

`./scripts/build-apple.sh --slice sim` is the fast inner loop while working on
the Swift interface (`--slice mac|sim|device|all`, `--profile debug|release`).
The release build uses `--profile release`; run
`./scripts/test-apple-player.sh mac` or `sim` for the generated-media acceptance
suite (results and screenshots go to `/private/tmp/velox-apple-player/`).

A Release build of the app has an empty library and no sample assets. After
`./scripts/build-apple.sh --slice all --profile release`:

```sh
xcodebuild -project iosApp/Velox.xcodeproj -scheme Velox -configuration Release \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath iosApp/build/DerivedData \
  CODE_SIGNING_ALLOWED=NO build
```

## Targets and structure

- `VeloxCoreBindings`: UniFFI-generated Swift bindings (Swift 5 mode, nonisolated
  default) over `Frameworks/VeloxCore.xcframework` (Rust core static library).
- `VeloxPlayer`: Swift 6 strict-concurrency playback module in
  `Sources/VeloxPlayer/`: `MpvSwiftBridge` (native libmpv callback interface),
  `PlayerEngine` (single session + serial control queue), `PlayerModel`
  (`@MainActor @Observable` UI model with separate `PlayerPosition`), and
  `PlayerSurface` (one shared `CAMetalLayer` sublayer).
- `Velox`: SwiftUI app and temporary player page. `Libmpv.xcframework` and
  `MoltenVK.xcframework` are embedded and signed.
- Debug builds accept `-playFile <path>` (or a resource filename) to open the
  player page directly; this entry point is compiled out of Release.

`Frameworks/` and `Generated/` are ignored except for `Generated/.gitkeep`; both
are produced by the scripts above. Building before running them stops with a
message telling you which commands to run.

## Unit and UI tests

Run steps 1 and 2 above, then run on an iOS Simulator created for this purpose:

```sh
xcodebuild -project iosApp/Velox.xcodeproj -scheme Velox -configuration Debug \
  -destination 'platform=iOS Simulator,id=<UDID>' \
  -derivedDataPath iosApp/build/DerivedData CODE_SIGNING_ALLOWED=NO test
```

## Debug launch arguments

The Debug build supports direct navigation for screenshots:

- `-uiPage detail|quality|series|library|sources|search|player`
- `-uiCase default|noBackdrop|noArtwork|noOverview|noCast|singleVersion|originalOnly|unwatched|watched|sourceOffline|mixedOffline|longTitle|englishLongTitle|colorTitle|singleSeason|multiSeason|sixtyEpisodes|thousandEpisodes|twelveSeasons|allWatched|showOffline|loading|failure`
- `-uiAppearance light|dark`
- `-uiLang zh-Hans|en`
- `-playFile <path>` (open the player page with this file)
- `-uiSize accessibility5` (or any Dynamic Type size name)
- `-snapshot <path>` (macOS Debug window snapshot with `-snapshotSize 1280x800`)

## Sample assets and screenshots

- `node scripts/generate-artwork.mjs` regenerates the Debug-only 1600×1000 artwork and title logos from `docs/prototype/ui.html` into `DebugAssets/SampleAssets.xcassets`.
- `scripts/screenshots.sh` builds and captures all requested screenshots into `/private/tmp/velox-apple-ui-2`, including side-by-side prototype comparisons, UI-test screenshot attachments exported with `xcrun xcresulttool export attachments`, and macOS Debug window snapshots. It creates temporary `velox-ui-*` simulators, rotates devices with real interface orientation in UI tests, and deletes the simulators afterwards.
- Both scripts above live in `iosApp/`.
