# apps/cli (Rust CLI over `velox-core`, `velox-session`, and `libmpv`)

Command-line client for Velox, linking `crates/velox-core`, `crates/velox-session`,
and `crates/velox-player` directly in Rust without an FFI layer or GUI toolkit.

## Commands

```bash
# Parse a movie, episode, or anime filename with velox-naming
cargo run -p velox-cli -- parse "Dune.Part.Two.2024.2160p.WEB-DL.HDR.HEVC.mkv"

# Probe media tracks, HDR format, and chapters from file headers (local or HTTP/HTTPS)
cargo run -p velox-cli -- probe /path/to/video.mkv

# Add and manage local, SMB, WebDAV, Jellyfin, and Emby sources
cargo run -p velox-cli -- sources add smb smb://nas.local/media --user alice --pass secret
cargo run -p velox-cli -- sources list
cargo run -p velox-cli -- sources check 1
cargo run -p velox-cli -- sources browse 1
cargo run -p velox-cli -- sources remove 1

# Scan a saved source by ID or a local folder into the SQLite library
cargo run -p velox-cli -- scan 1
cargo run -p velox-cli -- scan /path/to/media

# List or search items in the library database
cargo run -p velox-cli -- library
cargo run -p velox-cli -- library --search "Dune"

# Play via velox-core, LocalRangeProxy, PlayerSession, and libmpv (with progress persistence)
cargo run -p velox-cli -- play /path/to/video.mkv
cargo run -p velox-cli -- play --movie 1
cargo run -p velox-cli -- play --episode 42 --beginning
cargo run -p velox-cli -- play --source 1 "Movies/Dune.mkv"
```

Pass `--json` to `parse`, `probe`, `scan`, `library`, or `sources` for
machine-readable JSON output. Stateful commands store `library.db`, `cache/`,
and `secrets.json` (mode `0600` on Unix) under `$XDG_DATA_HOME/velox` (or
`~/.local/share/velox`), overridable via `--db <PATH>` and `--cache <DIR>`.

## Build and test

`apps/cli` is a member of the root Cargo workspace:

```bash
cargo test -p velox-cli
cargo run -p velox-cli -- --help
```
