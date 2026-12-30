# Velox

[![CI](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml/badge.svg)](https://github.com/velox-media-studio/velox-app/actions/workflows/ci.yml)

[中文说明](README.zh-CN.md)

Velox is an offline-first, cross-platform media player: a Rust core, a native
UI on each platform, and libmpv for playback.

## Status

**Early development. There is no release to install.** The Apple app can open and play local video files through the Rust core and libmpv; its library screens still show sample data. It has no background playback, lock screen controls or picture in picture, and HDR is not verified. The Android app cannot play video yet. Nothing has been tested with a real NAS or on a real iPhone.

**In the Rust core, with tests:**

- File names of movies, episodes and anime
- NFO files, a TMDB client and an artwork cache
- Media info read from file headers, without decoding
- Scanning folders into a SQLite library, with search, continue watching and watched marks
- A library pipeline: it scans a source, reads file names, NFO files and media info, matches movies and shows to TMDB, and saves them to the library. Files it is not sure about are kept for you to confirm. The apps have no screens for this yet
- Reading from local folders, HTTP, WebDAV and SMB 2/3 (SMB is tested against Samba)
- Source management for local folders, WebDAV and SMB: connecting, saving, changing the password, pinning a server certificate, showing a source as offline, and browsing folders. Passwords are not yet kept in the system keychain, and the apps have no screens for this yet
- Jellyfin and Emby clients (not yet tried against a real Emby server)
- Playback sessions: tracks, seeking, speed, delays, chapters, and external subtitles in UTF-8, GBK, Big5 and other encodings
- A local HTTP proxy that reads ahead and reconnects

**Partly done:**

- Movie and series screens, with sample data
- Local file playback in the Apple app: play, pause, seek, audio and subtitle tracks, and error messages (tested on the iOS Simulator and on a Mac, not on a real iPhone or iPad)
- Swift and Kotlin bindings: playback, the library database and file names only
- HDR, Dolby Vision and audio passthrough: options are generated, nothing is verified on a device

**Not started:** video playback in the Android app, background playback and lock screen controls, Plex, NFS, SFTP, network discovery, keychain storage, picture in picture, and apps for Windows, Linux and TV.

The plan is in [docs/ROADMAP.md](docs/ROADMAP.md) (Chinese).

## Layout

| Path | What it is |
|---|---|
| `crates/velox-model` | Shared data types |
| `crates/velox-player` | libmpv options, playback state machine, mpv bridge trait |
| `crates/velox-session` | One playback session: loading, tracks, subtitles, progress, reconnect |
| `crates/velox-protocol` | Byte sources, file system interface, HTTP and WebDAV, read-ahead, local proxy |
| `crates/velox-smb` | SMB 2 and 3, built on the `smb2` crate |
| `crates/velox-mediaserver` | Jellyfin and Emby client |
| `crates/velox-sources` | Connects and manages sources: addresses, passwords, status, folder browsing |
| `crates/velox-scan` | Lists a source and records videos and their companion files |
| `crates/velox-storage` | SQLite library database |
| `crates/velox-metadata` | File name parser, NFO, TMDB, artwork, matching |
| `crates/velox-probe` | Reads media info from file headers |
| `crates/velox-library` | Runs scanning, naming, NFO, TMDB matching and library writes |
| `crates/velox-test-support` | Fake file system, HTTP and TMDB servers for tests |
| `crates/velox-ffi` | UniFFI bindings for Swift and Kotlin |
| [`androidApp/`](androidApp/README.md) | Jetpack Compose app for Android phones and tablets |
| [`iosApp/`](iosApp/README.md) | SwiftUI app for iPhone, iPad and Mac |

How data is meant to reach the player:

```text
HTTP, WebDAV, SMB source  ->  HTTP proxy on 127.0.0.1  ->  libmpv
local file or file descriptor  ------------------------->  libmpv
```

The core does this. The Apple app plays local files this way; it does not open network sources yet.

## Build and test

### Rust core

You need a recent stable Rust toolchain with `rustfmt` and `clippy`. CI runs the
checks on Linux ARM64. It does not test Windows or macOS.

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
python3 androidApp/build.py test
python3 androidApp/build.py debug
python3 androidApp/build.py release
```

The first build downloads pinned libraries from Google's and Maven Central's
repositories and checks their SHA-256.

`./scripts/build-android.sh` builds the Rust library and Kotlin bindings. It
needs the Android NDK, `cargo-ndk` and the Rust targets
`aarch64-linux-android`, `armv7-linux-androideabi` and `x86_64-linux-android`.
The app does not load them yet.

### Apple

You need Xcode 27.3 or newer and the Rust targets `aarch64-apple-ios`,
`aarch64-apple-ios-sim` and `aarch64-apple-darwin`. GitHub CI runs on Linux ARM
only and does not build the Apple app, so build and test it on your own Mac
before merging a change to it, with one command:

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

- The apps make no network requests of their own today. When you open a file
  kept in iCloud Drive, the Apple app asks the system to download it first.
- The core connects to the sources you give it (HTTP, WebDAV, SMB, Jellyfin,
  Emby). If such a server redirects a request, the core may follow it to another
  host.
- The core can query TMDB (`api.themoviedb.org`, `image.tmdb.org`) only when it
  is given your own TMDB key.
- The playback proxy listens on `127.0.0.1` only.

This product uses the TMDB API but is not endorsed or certified by TMDB.

## Related repositories

- [velox-mpv-builds](https://github.com/velox-media-studio/velox-mpv-builds):
  builds the LGPL-only `libmpv` for Apple platforms and Android.
- [mpv](https://github.com/velox-media-studio/mpv): the fork those builds use.

## License

[Mozilla Public License 2.0](LICENSE). FFmpeg, mpv and libplacebo are meant to
be used as LGPL dynamic libraries, built by `velox-mpv-builds`.
