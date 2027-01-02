# Velox

[![CI](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml/badge.svg)](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml)

[中文说明](README.zh-CN.md)

Velox is an offline-first, cross-platform media player: a Rust core, a native
UI on each platform, and libmpv for playback.

## Status

**Early development. There is no release to install.**

| Platform | State |
|---|---|
| iPhone, iPad, Mac | Works when built from source: library, local, WebDAV, SMB, Jellyfin and Emby sources, search, settings and player |
| Android | In progress: the same main screens, but no way to add a Jellyfin or Emby server yet |
| Apple TV, Android TV, Windows, Linux, HarmonyOS | Shells only |

## Architecture

```mermaid
flowchart TD
  A["iPhone, iPad, Mac (SwiftUI)<br>Android (Compose)"] --> F[velox-ffi]
  F --> C[velox-core]
  C --> S[sources and network]
  C --> L[media library]
  C --> P[playback]
  P --> M["libmpv (velox-mpv-builds)"]
  M --> O[screen and speakers]
```

[docs/architecture.html](docs/architecture.html) explains the modules and the
main flows, in English and Chinese. GitHub does not render HTML: download the
file and open it in a browser.

**In the Rust core, with tests:**

- File names of movies, episodes and anime (`velox-naming`)
- NFO files, TMDB client, matching and artwork cache (`velox-metadata`, `velox-library`)
- Media info read from file headers, without decoding (`velox-probe`)
- SQLite library database with WAL multi-connection read/write isolation, versioned migrations, search, continue watching and watched marks (`velox-storage`)
- Local folders, HTTP, WebDAV and SMB 2/3, with shared `rustls` SHA-256 certificate pinning (`velox-protocol`, `velox-smb`)
- Source management and folder browsing (`velox-sources`)
- Jellyfin and Emby clients sharing `velox-protocol` TLS pinning (`velox-mediaserver`)
- Change records and merging for sync between devices (`velox-storage`; no app connects it to iCloud yet)
- Playback sessions with functional-core state machine, tracks, seeking, speed, delays, chapters, companion subtitles (UTF-8/GBK/Big5), seek-bar previews and black-bar cropping (`velox-player`, `velox-session`, `velox-preview`)
- Pure-Rust application orchestration layer (`velox-core`) and thin UniFFI bindings (`velox-ffi`)

**Not done yet:** background audio and lock screen controls, picture in picture,
matching by hand in the apps, server transcoding, Plex, NFS, SFTP, iCloud sync
in the apps, and full screens for TV, Windows, Linux and HarmonyOS. HDR output
and NAS playback have not been widely checked on real hardware.

The plan is in [docs/ROADMAP.md](docs/ROADMAP.md) (Chinese).

## Layout

| Path | What it is |
|---|---|
| `crates/velox-model` | Shared data types |
| `crates/velox-naming` | Movie, episode and anime filename parser |
| `crates/velox-player` | libmpv options, playback state machine, mpv bridge trait |
| `crates/velox-preview` | Seek-bar frame grabber, preview cache and black-bar detection |
| `crates/velox-session` | One playback session: loading, tracks, subtitles, progress, reconnect |
| `crates/velox-protocol` | Byte sources, file system interface, shared TLS pinning, HTTP/WebDAV, read-ahead, local proxy |
| `crates/velox-smb` | SMB 2 and 3, built on the `smb2` crate |
| `crates/velox-mediaserver` | Jellyfin and Emby client |
| `crates/velox-sources` | Connects and manages sources: addresses, passwords, status, folder browsing |
| `crates/velox-scan` | Lists a source and records videos and their companion files |
| `crates/velox-storage` | SQLite library database |
| `crates/velox-metadata` | NFO, TMDB, artwork and matching |
| `crates/velox-probe` | Reads media info from file headers |
| `crates/velox-library` | Runs scanning, naming, NFO, TMDB matching and library writes |
| `crates/velox-core` | Pure-Rust application orchestration (runtime, scan queue, artwork/probe scheduling, playback/queue resolution) |
| `crates/velox-ffi` | Thin UniFFI bindings for Swift and Kotlin over `velox-core` |
| `crates/uniffi-bindgen` | Command line tool that generates the bindings |
| `crates/velox-test-support` | Fake file system, HTTP and TMDB servers for tests |
| [`apps/apple/`](apps/apple/README.md) | SwiftUI app for iPhone, iPad, Mac, and Apple TV shell ([`apps/apple/TV/`](apps/apple/TV/README.md)) |
| [`apps/android/`](apps/android/README.md) | Jetpack Compose app for Android phones, tablets, and Android TV shell ([`apps/android/tv/`](apps/android/tv/README.md)) (no Gradle; built with `apps/android/build.py`) |
| [`apps/windows/`](apps/windows/README.md) | WinUI 3 native shell for Windows (D3D11 `SwapChainPanel` HDR composition) |
| [`apps/linux/`](apps/linux/README.md) | GTK4 + Libadwaita (`gtk4-rs`) native shell for Linux (Wayland HDR subsurface / X11 fallback) |
| [`apps/harmonyos/`](apps/harmonyos/README.md) | ArkUI / ArkTS native shell for HarmonyOS NEXT (`XComponent` `OHNativeWindow` HDR) |
| [`apps/cli/`](apps/cli/README.md) | Rust CLI (`velox`) directly over `velox-core`, `velox-session` and `libmpv` for parsing, probing, source management, scanning, library queries and playback |
| [`design/`](design/README.md) | Single source of truth for cross-platform design tokens (`tokens.json`), UI prototype (`ui.html`), and theme sync script |
| [`i18n/`](i18n/README.md) | Single source of truth for cross-platform UI translations |

How data reaches the player:

```text
HTTP, WebDAV, SMB, Jellyfin, Emby  ->  HTTP proxy on 127.0.0.1  ->  libmpv
local file or file descriptor      ------------------------->  libmpv
```

## Build and test

### Rust core

You need a recent stable Rust toolchain with `rustfmt` and `clippy`. CI runs the
main Rust checks on Linux ARM64. On Windows it only tests `velox-player` and
checks that `velox-ffi` compiles.

```bash
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo deny check licenses      # needs cargo-deny
```

The SMB tests that need a server are skipped unless one is set up; see
[`crates/velox-smb/tests/samba/setup.sh`](crates/velox-smb/tests/samba/setup.sh).
On macOS, `./scripts/test-webdav.sh` checks WebDAV against the built-in Apache.

### Android

No Gradle and no Android Studio. You need JDK 21, Android SDK platform
`android-37.0`, Build-Tools 37.0.0 and Python 3.

```bash
python3 apps/android/build.py test
python3 apps/android/build.py debug
python3 apps/android/build.py release
```

The first build downloads pinned libraries from Google's and Maven Central's
repositories and checks their SHA-256.

`./scripts/build-android.sh` builds the Rust library and Kotlin bindings. It
needs the Android NDK, `cargo-ndk` and the Rust targets
`aarch64-linux-android`, `armv7-linux-androideabi` and `x86_64-linux-android`.
It also fetches the playback library and builds a debug APK.

### Apple

You need Xcode 27.3 or newer and the Rust targets `aarch64-apple-ios`,
`aarch64-apple-ios-sim` and `aarch64-apple-darwin`. GitHub does not run the
Xcode tests or build the app (it only type-checks the Apple TV files), so build
and test it on your own Mac before merging a change to it, with one command:

```bash
./scripts/check-apple.sh all
```

The first run fetches libmpv and builds the Rust core and the Swift bindings;
steps that are already done are skipped. Use `build`, `test` or `ui` instead of
`all` to run one part. Add `--ios 18.5` to use iOS 18.5 instead of 27.0. The
script creates its own simulators, deletes them when it ends, and writes to
`build/check-apple/`.

## Network access

Velox has no server of its own, no accounts and no analytics.

- The Apple app looks nothing up online: posters and summaries come only from
  files kept next to your videos. When you open a file kept in iCloud Drive, it
  asks the system to download it first.
- The core connects to the sources you give it (HTTP, WebDAV, SMB, Jellyfin,
  Emby). If such a server redirects a request, the core may follow it to another
  host.
- The core still has an optional TMDB client (`api.themoviedb.org`,
  `image.tmdb.org`). It is used only when the core is given your own TMDB key:
  the Android app can take one, the Apple app cannot.
- The playback proxy listens on `127.0.0.1` only.

This product uses the TMDB API but is not endorsed or certified by TMDB.

## Related repositories

- [velox-mpv-builds](https://github.com/velox-media-studio/velox-mpv-builds):
  builds the LGPL-only `libmpv` from the official mpv source with patches. It has
  build scripts for Apple platforms, Android, Linux and Windows. The release
  pinned in [`mpv.lock`](mpv.lock) is used for Apple platforms and Android.

## License

[Mozilla Public License 2.0](LICENSE). FFmpeg, mpv and libplacebo are meant to
be used as LGPL dynamic libraries, built by `velox-mpv-builds`.
