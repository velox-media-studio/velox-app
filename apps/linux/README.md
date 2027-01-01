# apps/linux (GTK4 + Libadwaita + libmpv)

Native Linux shell written in Rust with GTK4 + Libadwaita (`gtk4-rs`), calling
`crates/velox-core` directly without an FFI layer and rendering 4K HDR video
with `libmpv` (`vo=gpu-next`).

> **Status: Shell only.** Application bootstrap, Libadwaita window shell,
> Wayland/X11 HDR surface abstraction, desktop entry, and Flatpak manifest
> skeleton are in place. Full screens will be implemented after the desktop
> design prototype (`design/ui.html`) is merged.

## Architecture

- **UI**: Pure Rust GTK4 + Libadwaita (`gtk4-rs`, LGPL-2.1, compatible with
  MPL-2.0 and Velox's no-GPL rule) with generated CSS theme tokens under
  `data/style/`. Widgets are constructed directly in Rust (no Blueprint `.blp`
  or GtkBuilder XML layer, and no Meson wrapper).
- **Core integration**: Links `crates/velox-core`, `crates/velox-player`, and
  `crates/velox-session` directly in Rust — no UniFFI or C ABI bridge needed.
- **System integration**: VA-API / Vulkan hardware decoding, PipeWire audio via
  `libmpv`, MPRIS media controls over D-Bus (`zbus`), and Flatpak packaging.
- **HDR video pipeline (`vo=gpu-next`, never `vo=libmpv` / `GtkGLArea`)**:
  - **Wayland (HDR10 / HLG / Dolby Vision RPU)**: Uses `vo=gpu-next` +
    `gpu-context=waylandvk` + `target-colorspace-hint=yes` with
    `wp_color_management_v1` (GNOME 48+, KDE Plasma 6+, Hyprland). Because
    upstream `libmpv` neither supports `gpu-next` in `vo=libmpv` nor `--wid` on
    Wayland, the `velox-mpv-builds` mpv fork carries a small Wayland subsurface
    patch so `libmpv` renders PQ/BT.2020 HDR frames onto a dedicated
    `wl_subsurface` while GTK4 composites SDR playback controls above it at
    normal SDR white.
  - **X11 fallback**: Uses `vo=gpu-next` + `gpu-context=x11vk` + `--wid` with
    `libplacebo` HDR-to-SDR tone mapping and Dolby Vision RPU processing.

## Requirements (Linux)

- Rust stable toolchain
- GTK 4.14+ (`libgtk-4-dev`), Libadwaita 1.5+ (`libadwaita-1-dev`), `pkg-config`
- LGPL `libmpv` built with `libplacebo` + Wayland Vulkan (`waylandvk`)

## Build

`apps/linux` is currently excluded from the root Cargo workspace so headless CI
runners without GTK4 headers stay unaffected until Linux desktop CI is enabled.

```bash
cargo check --manifest-path apps/linux/Cargo.toml
```
