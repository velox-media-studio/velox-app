# apps/harmonyos (HarmonyOS NEXT ArkUI / ArkTS + libmpv)

Native HarmonyOS NEXT shell built with ArkUI / ArkTS (Stage Model), connecting
to the Rust core (`crates/velox-ffi` compiled for `aarch64-unknown-linux-ohos`)
via N-API and rendering 4K HDR video through an `XComponent` surface backed by
`OHNativeWindow*` + `libmpv` (`vo=gpu-next`).

> **Status: Shell only.** Stage Model project configuration, `EntryAbility`,
> `XComponent(SURFACE)` page host, and the C++ `OH_NativeXComponent` HDR surface
> bridge skeleton are in place. Full screens wait for the design prototype
> (`design/ui.html`) and OHOS `libmpv` artifacts from `velox-mpv-builds`.

## Architecture

- **UI**: ArkUI / ArkTS (Stage Model, HarmonyOS NEXT API 12+), supporting
  phones, tablets, 2-in-1 PCs, and HarmonyOS TV via responsive breakpoints.
- **Core bindings**: Compile `crates/velox-ffi` for `aarch64-unknown-linux-ohos`
  (`libvelox_ffi.so`) and expose async operations to ArkTS over N-API (via
  `ohos-rs` / thin C++ N-API glue).
- **HDR video pipeline (`vo=gpu-next`)**:
  1. Mount an `XComponent` with `type: XComponentType.SURFACE` underneath an
     ArkUI `Stack` overlay (see `entry/src/main/ets/pages/Index.ets`).
  2. Receive `OHNativeWindow*` in C++ via `OH_NativeXComponent_Callback`
     (`entry/src/main/cpp/mpv_ohos_surface.cpp`).
  3. Configure HDR color space (`OH_COLORSPACE_BT2020_PQ_LIMIT` /
     `OH_COLORSPACE_BT2020_HLG_LIMIT`) on `OHNativeWindow` and hand the native
     window to `libmpv` (`vo=gpu-next`, Vulkan/OpenGL ES + `target-colorspace-hint=yes`).
  4. Keep ArkUI playback controls in the upper `Stack` layer so the system
     compositor renders SDR controls cleanly over HDR video.

## Requirements

- HarmonyOS Command Line Tools (`ohpm`, `hvigorw`, OHOS NDK `llvm` — no DevEco Studio required)
- Rust target `aarch64-unknown-linux-ohos`
- LGPL `libmpv.so` built for OHOS `arm64-v8a` (from `velox-mpv-builds`)

## Build

The native `XComponent` bridge is compiled directly with the OHOS NDK `clang++`
(no CMake/Ninja layer) into `entry/libs/arm64-v8a/`, and headless `hvigorw`
packages ArkTS and the staged `.so` libraries into a `.hap`:

```bash
cd apps/harmonyos
ohpm install --all
./build-native.sh --mode debug
hvigorw assembleHap --mode module -p product=default -p buildMode=debug --no-daemon
```
