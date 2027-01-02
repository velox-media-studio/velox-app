# apps/android

Jetpack Compose app for Android phones and tablets, aligned with the Apple app
(`apps/apple`). It connects to the Rust core via pure JNI UniFFI Kotlin bindings
(`velox-ffi`, no JNA) and plays media with `libmpv` over JNI, covering Library, Sources & Folder
browsing, Add Source (with NSD nearby discovery, SMB, WebDAV, and SAF local
folders), Unified Search, Settings, Source Detail, First Run, Movie/Series
Detail, and the gesture/panel video player. It does not yet offer adding a
Jellyfin or Emby server, which the Apple app does. Debug builds retain sample
fixtures when launched with scenario extras or when native `.so` libraries are
not bundled.

## Build and check

The app is built directly with the Android SDK; there is no wrapper or
project-generator dependency. Use JDK 21, Android SDK platform 37
(`platforms;android-37.0`), and Build-Tools 37.0.0. Python 3 standard library is
the only build-script dependency.

First generate the Kotlin JNI UniFFI bindings (gitignored under `shared/kotlin/uniffi/`):

```bash
./scripts/generate-bindings.sh               # host-built bindings for JVM tests / APK builds
./scripts/build-android.sh                   # full build: fetches libmpv-android, cross-compiles libvelox_ffi.so, generates bindings, builds debug APK
```

Then run the direct SDK builder:

```bash
python3 apps/android/build.py debug            # debug APK (sample fallback + artwork)
python3 apps/android/build.py debug --install -s emulator-5554
python3 apps/android/build.py release          # R8 release APK
python3 apps/android/build.py trial            # release build, arm64 only, debug-signed
python3 apps/android/build.py test             # JVM unit tests
python3 apps/android/build.py check-tv         # compile-check tv/ against shared/ only
python3 apps/android/build.py lock             # re-resolve and rewrite dependencies.json
```

Common flags: `--offline` (only use already cached verified artifacts) and
`--jobs N` (clamped to 4).

- Layout:
  - `shared/`: core, data, live, player, DI, shared UI theme/components, resources, native libs, debug/release variant bindings (`shared/debug`, `shared/release`), and JVM unit tests (`shared/test`).
  - `mobile/`: phone/tablet `AndroidManifest.xml`, `MainActivity`, `VeloxApp`, and mobile screens.
  - `tv/`: Android TV / Google TV `AndroidManifest.xml` and `TvMainActivity` (depends on `shared/` only).
- Debug uses `shared/`, `shared/debug/`, and `mobile/`; release uses `shared/`,
  `shared/release/`, and `mobile/` only, so sample code and artwork never enter a release APK.
- Outputs go to `apps/android/build/outputs/apk/debug/androidApp-debug.apk` and
  `apps/android/build/outputs/apk/release/androidApp-release.apk` (or
  `androidApp-release-unsigned.apk` when signing is not configured). Release
  mapping is written to `apps/android/build/outputs/mapping/release/mapping.txt`.
- Dependency versions and hashes live in `apps/android/dependencies.json`. Only
  `build.py lock` resolves versions; builds download only the pinned files from
  `dl.google.com` and `repo1.maven.org`, verifying SHA-256 while streaming.
- Downloads, extracted libraries, and stage caches share the user cache
  (`~/Library/Caches/velox-android-build` on macOS,
  `$XDG_CACHE_HOME/velox-android-build` or `~/.cache/velox-android-build` on
  Linux). Override it with `--cache-dir DIR` or `VELOX_ANDROID_CACHE`.
- Incremental builds are keyed by input content hashes. A failed stage leaves
  no partial output; the APK is published atomically.

Useful environment variables:

- `JAVA_HOME`: JDK 21 installation.
- `ANDROID_HOME` / `ANDROID_SDK_ROOT`: Android SDK location.
- `VELOX_RELEASE_STORE_FILE`, `VELOX_RELEASE_STORE_PASSWORD`,
  `VELOX_RELEASE_KEY_ALIAS`, `VELOX_RELEASE_KEY_PASSWORD`: release signing.
  Without them `build.py release` writes an unsigned APK and prints why.
- Debug signing uses `~/.android/debug.keystore` when present; otherwise a
  debug keystore is generated under `apps/android/build/keystore/`.

## Native libraries and bindings

`release` and `trial` fail when a packaged ABI lacks `libmpv.so` or
`libvelox_ffi.so`. `release --without-core-libraries` skips that check, to see
that the release build compiles and shrinks where there are no native libraries.
The APK it writes cannot play and must not be shipped.

Run `./scripts/build-android.sh` to fetch `libmpv-android` (`libmpv.so` +
`fonts.conf`), cross-compile `libvelox_ffi.so` for `arm64-v8a`, `armeabi-v7a`,
and `x86_64`, generate Kotlin JNI UniFFI bindings, and invoke the debug APK build:

- `shared/jniLibs/<abi>/libvelox_ffi.so`
- `shared/jniLibs/<abi>/libmpv.so`
- `shared/assets/fonts.conf`
- `shared/kotlin/uniffi/Uniffi.kt` & `shared/kotlin/uniffi/velox_ffi/Uniffi.kt`

## Screenshots

With a debug build installed on a running emulator whose serial starts with
`emulator-` (auto-selected only when it is the sole online emulator; set
`SERIAL` explicitly for a physical device, a loopback adb device, or multiple
emulators):

```bash
SERIAL=emulator-5554 ./scripts/android-ui-screenshots.sh
SKIP_BUILD=1 SERIAL=emulator-5554 ./scripts/android-ui-screenshots.sh
```

The script rebuilds/installs with `apps/android/build.py debug --install` unless
`SKIP_BUILD=1`. It writes screenshots to `${TMPDIR:-/tmp}/velox-android-ui/`
(or `OUT_DIR`). It captures movie and series normal, poster-only, no-artwork,
offline (voff/off), and 200% font-scale states across phone, tablet landscape,
and tablet portrait in dark and light themes. It also renders the matching
states from `design/ui.html` with headless Chrome and writes
side-by-side `compare_*.png` images when Node and Python Pillow are
available.

Debug launch extras:

```bash
adb -s emulator-5554 shell am start -S -n io.github.veloxmediastudio.velox/.MainActivity \
  --es screen detail --es scenario default --es theme dark
```

`screen`: `library`, `files`, `search`, `detail`, `quality`, `series`.
`scenario`: `default`, `poster`, `noart`, `noArtwork`, `noBackdrop`,
`noOverview`, `noCast`, `singleVersion`, `multiVersion`, `mixedOffline`,
`voff`, `offline`, `off`, `unwatched`, `watching`, `watched`, `longTitle`,
`singleSeason`, `multiSeason`, `manyEpisodes`, `seriesPoster`, `seriesNoart`,
`showOffline`, `seriesOff`, `loading`, `error`. `title_zh_1` … `title_zh_12`
and `title_en_1` … `title_en_12` render title-length pixel-test fixtures.
`theme`: `light` or `dark`; `fontScale`: float (for example `2.0`).
The screenshot script sets the device system locale to `zh-CN` so captures
match the Chinese prototype; UI strings also include English in
`values/strings.xml` and Chinese in `values-zh-rCN/strings.xml`.

## Versions

- Kotlin 2.5.0 with Compose and kotlinx.serialization compiler plugins
- Compose 1.12.1, Material3 1.4.0, Material icons 1.7.8
- Navigation 3 1.2.2
- compileSdk/targetSdk 37, minSdk 26, Build-Tools 37.0.0, JVM target 17
- Android manifest merger 32.5.3, R8 9.6.3

The versions are written in `build.py` (`COMPOSE_VERSION`,
`MATERIAL3_VERSION`, `MATERIAL_ICONS_VERSION`). Each Compose artifact is pinned
directly, with no BOM. To upgrade, change the number there and run
`build.py lock`.

Compose stays at 1.12.1 rather than a newer release because newer Compose
artifacts declare `minCompileMinorSdk=1` (compileSdk 37.1) while this machine
has the Android 37.0 platform installed.
