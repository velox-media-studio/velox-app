# Velox Native Apps

Each directory under `apps/` is a thin native UI shell over the shared Rust core
(`crates/velox-core`, linked directly in Rust or exposed via UniFFI / N-API in
`crates/velox-ffi`).

| Path | Platforms | Native UI Stack | `libmpv` HDR Surface (`vo=gpu-next`) | Status |
|---|---|---|---|---|
| [`apple/`](apple/README.md) (+ [`apple/TV/`](apple/TV/README.md)) | iPhone, iPad, Mac, Apple TV | SwiftUI + AppKit/UIKit bridge | `CAMetalLayer` + `moltenvk` + EDR (`AVDisplayCriteria` on tvOS) | iOS/Mac active; tvOS shell ready |
| [`android/`](android/README.md) (+ [`android/tv/`](android/tv/README.md)) | Android phones, tablets, Android TV / Google TV | Kotlin + Jetpack Compose (+ `androidx.tv`) | `SurfaceView` + `gpu-context=android` + `COLOR_MODE_HDR` | Mobile active; TV shell ready |
| [`windows/`](windows/README.md) | Windows 10/11 (`x64`, `ARM64`) | WinUI 3 (Windows App SDK / C#) | `SwapChainPanel` + `d3d11-output-mode=composition` | Shell ready |
| [`linux/`](linux/README.md) | Linux (`x86_64`, `aarch64`) | GTK4 + Libadwaita (`gtk4-rs`) | Wayland `waylandvk` + `wp_color_management_v1` (`wl_subsurface`), X11 `x11vk` fallback | Shell ready |
| [`harmonyos/`](harmonyos/README.md) | HarmonyOS NEXT (`arm64-v8a`) | ArkUI / ArkTS (Stage Model) | `XComponent(SURFACE)` -> `OHNativeWindow*` + BT.2020 PQ/HLG | Shell ready |
| [`cli/`](cli/README.md) | macOS, Linux, Windows (terminal) | Rust CLI (`velox`) directly over `velox-core` + `velox-session` | Direct `libmpv` (`MpvCBridge`) | Active (parse, probe, sources, scan, library, play) |

## Design & Architecture Principles

- **Group by OS ecosystem, not form factor**: Apple TV lives under `apps/apple/TV/`
  and Android TV lives under `apps/android/tv/` so they share core bindings,
  models, and the `libmpv` player engine with their mobile/desktop counterparts.
- **Keep `vo=gpu-next` everywhere**: Every shell mounts `libmpv` on a native
  hardware composition surface so HDR10, HLG, and Dolby Vision RPU processing
  work without falling back to the legacy `vo=libmpv` render API.
- **Wait for design prototype before full screens**: Desktop, TV, and HarmonyOS
  screens follow `design/ui.html`; these shells provide the platform
  entry points, manifests, and HDR video hosts ready to wire up once the design
  HTML PR lands.
