# apps/apple (SwiftUI + libmpv)

The native SwiftUI app for iPhone, iPad and Mac, sharing one codebase. Through
the Rust core it has the media library, local folder, WebDAV, SMB, Jellyfin and
Emby sources, search, settings, and a libmpv player. Sample data appears only in
Debug builds (see the launch arguments below). The `TV/` folder is an Apple TV
shell.

## Requirements

- Xcode 27.3 or newer with iOS 18.0+ and macOS 15.0+ SDKs.
- A stable Rust toolchain with the targets `aarch64-apple-ios`,
  `aarch64-apple-ios-sim` and `aarch64-apple-darwin`.
- Optional `apps/apple/Config/Local.xcconfig` for device signing
  (`DEVELOPMENT_TEAM = ...`). It is not committed, and Simulator and Mac builds
  work without it.

## Build

On a Mac with Xcode 27.3 or newer, one command from a clean checkout:

```bash
./scripts/check-apple.sh build
```

The first run fetches the pinned libmpv and MoltenVK xcframeworks (cached,
SHA256 verified), builds the Rust core and generates the Swift bindings. Steps
that are already done are skipped. The script builds the app for the iOS
Simulator, a device and the Mac, in Debug and Release.

`./scripts/build-apple.sh --slice sim` is the fast inner loop while working on
the Swift interface (`--slice mac|sim|device|all`, `--profile debug|release`).
The release build uses `--profile release`; run
`./scripts/test-apple-player.sh mac` or `sim` for the generated-media acceptance
suite (results and screenshots go to `/private/tmp/velox-apple-player/`).

A Release build of the app starts with an empty library and has no sample assets. After
`./scripts/build-apple.sh --slice all --profile release`:

```sh
xcodebuild -project apps/apple/Velox.xcodeproj -scheme Velox -configuration Release \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath apps/apple/build/DerivedData \
  CODE_SIGNING_ALLOWED=NO build
```

## Targets and structure

- `VeloxCoreBindings`: UniFFI-generated Swift bindings (Swift 5 mode, nonisolated
  default) over `Frameworks/VeloxCore.xcframework` (Rust core static library).
- `VeloxPlayer`: Swift 6 strict-concurrency playback module in
  `Sources/VeloxPlayer/`: `MpvSwiftBridge` (`Libmpv` symbol anchor and debug
  screenshot wrapper; the C-ABI bridge and event loop live in Rust's
  `velox-player`), `PlayerEngine` (single session + serial control queue),
  `PlayerModel` (`@MainActor @Observable` UI model with separate
  `PlayerPosition`), and `PlayerSurface` (one shared `CAMetalLayer` sublayer).
- `Velox`: SwiftUI app. `Libmpv.xcframework` and
  `MoltenVK.xcframework` are embedded and signed.
- Debug builds accept `-playFile <path>` (or a resource filename) to open the
  player page directly; this entry point is compiled out of Release.

`Frameworks/` and `Generated/` are ignored except for `Generated/.gitkeep`; both
are produced by the scripts above. Building before running them stops with a
message telling you which commands to run.

## Tests

CI does not run the Xcode tests or build the app, so run the app's checks on your own Mac before merging.
From the repository root:

```sh
scripts/check-apple.sh all          # or: build, test, ui
scripts/check-apple.sh ui --ios 18.5
```

It creates its own `velox-check-*` simulators, deletes them when it ends, and
keeps logs and result bundles in `build/check-apple/`.

## Logic tests without Xcode

`Package.swift` builds `Velox/Models` and `Velox/Support` with their tests, so anything placed in those folders must not need UIKit or SwiftUI. It needs Swift 6.2 or newer. CI runs it on Linux. Strings may be split over several `.xcstrings` catalogs under `Velox/`, each with its own file name. From the repository root:

```sh
python3 apps/apple/scripts/generate-strings.py
swift test --package-path apps/apple
```

## Core layer tests

`Velox/Core` connects the app to the Rust core: opening it, the keychain,
granted folders, change streams and network changes. Its tests in
`VeloxCoreTests/` run against the real core, on Linux or a Mac, and in CI on
Linux ARM. From the repository root:

```sh
scripts/test-swift-core.sh
```

It builds `velox-ffi` as a debug dynamic library, generates Swift bindings into
`apps/apple/.core-test/` and runs `swift test` there. The leak test opens and closes
the core 5 times, counts this process's threads and open files (`/proc/self` on
Linux, the Mach thread list and `/dev/fd` on a Mac), does it 50 more times and
allows at most 8 more of each.

`Velox/Live` puts the file source and add source screens on top of the core
(`CoreSourcesClient`, `CoreSourceSetupClient`). The `Live…Tests` drive it
through the screens' own models against a local folder, and, on Linux, against
real Samba and Apache WebDAV servers:

```sh
scripts/start-live-servers.sh /tmp/velox-live   # prints the settings to export
scripts/test-swift-core.sh
```

Without those settings the server tests are left out. CI sets
`VELOX_LIVE_REQUIRED=1`, which makes a missing server a failure.

The keychain, system bookmarks and the network monitor exist only on Apple
systems; `VeloxTests/CoreAppleTests.swift` covers them with
`scripts/check-apple.sh test`. An unsigned build may not use the data
protection keychain, and that test then reports itself as cancelled.

## Debug launch arguments

A normal launch opens the core and keeps source passwords in the keychain.
Launches with `-ui…`, `-velox…`, `-snapshot` or `-playFile` arguments, and unit
test hosts, show sample data and open no core. A Debug build started with
`-memorySecrets` opens the core but keeps passwords in memory.

The Debug build supports direct navigation for screenshots:

- `-uiPage detail|quality|series|library|sources|search|player`
- `-uiCase default|noBackdrop|noArtwork|noOverview|noCast|singleVersion|originalOnly|unwatched|watched|sourceOffline|mixedOffline|longTitle|englishLongTitle|colorTitle|singleSeason|multiSeason|sixtyEpisodes|thousandEpisodes|twelveSeasons|allWatched|showOffline|loading|failure`
- `-uiCase pictures|pictures-none` (iOS: scroll a wall of 600 slow-loading posters, or of none, to its end and back; the measurements go to the file named by `VELOX_STRESS_OUT`)
- `-uiAppearance light|dark`
- `-uiLang zh-Hans|en`
- `-playFile <path>` (open the player page with this file)
- `-uiSize accessibility5` (or any Dynamic Type size name)
- `-snapshot <path>` (macOS Debug window snapshot with `-snapshotSize 1280x800`)

## Sample assets and screenshots

- `node scripts/generate-artwork.mjs` regenerates the Debug-only 1600×1000 artwork and title logos from `design/ui.html` into `DebugAssets/SampleAssets.xcassets`.
- `scripts/screenshots.sh` builds and captures all requested screenshots into `/private/tmp/velox-apple-ui-2`, including side-by-side prototype comparisons, UI-test screenshot attachments exported with `xcrun xcresulttool export attachments`, and macOS Debug window snapshots. It creates temporary `velox-ui-*` simulators, rotates devices with real interface orientation in UI tests, and deletes the simulators afterwards.
- Both scripts above live in `apps/apple/`.

## Releasing

`apps/apple/scripts/release-ios.sh archive` builds the App Store archive (team from
`VELOX_TEAM`), `check` inspects it
offline, and `upload --conf asc.conf --yes` sends it: signed by hand with the
Apple Distribution identity of this Mac and sent with the API key, with no Xcode
account. The build number is the time of the archive. The app declares that it uses no non-exempt encryption,
which holds only while it is not offered in France.

After `Cargo.lock` changes, run `python3 apps/apple/scripts/generate-licenses.py`.
After `mpv.lock` changes, import the playback library's licenses again with its
`--import-native` option.
