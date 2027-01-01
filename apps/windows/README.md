# apps/windows (WinUI 3 + libmpv)

Native Windows 10/11 shell built with WinUI 3 (Windows App SDK, C#), connecting
to the Rust core via `crates/velox-ffi` and rendering 4K HDR video with `libmpv`
(`vo=gpu-next`).

> **Status: Shell only.** Window chrome, Mica backdrop, and the HDR
> `SwapChainPanel` host skeleton are in place. Full library/player screens will
> be implemented after the desktop design prototype (`design/ui.html`)
> is merged.

## Architecture

- **UI**: WinUI 3 (MIT), Fluent controls, Mica backdrop, native SMTC media
  controls, file associations, and PerMonitorV2 DPI scaling. Keep only the
  minimal `App.xaml` + generated `Themes/VeloxTheme.generated.xaml` resource
  dictionaries; build windows and views in pure C# (no `.sln` file and no
  per-page `.xaml` + `.xaml.cs` split).
- **Core bindings**: `velox-ffi` compiled as a Windows DLL (`x86_64-pc-windows-msvc`,
  `aarch64-pc-windows-msvc`) consumed via C# UniFFI bindings (`uniffi-bindgen-cs`)
  or thin C ABI interop.
- **HDR video pipeline (`mpv 0.41+`, no mpv fork patch needed)**:
  1. Start `libmpv` with `--vo=gpu-next --gpu-context=d3d11 --d3d11-output-mode=composition --target-colorspace-hint=yes`.
  2. Read the DXGI swapchain pointer from mpv's `display-swapchain` property.
  3. Bind `IDXGISwapChain*` directly to WinUI 3 `SwapChainPanel` via
     `ISwapChainPanelNative::SetSwapChain` (see `Player/MpvSwapChainHost.cs`).
  4. On resize, update `d3d11-composition-size` in physical pixels; on display
     change, read `DisplayInformation.GetAdvancedColorInfo()` to track HDR
     capability.
  5. Layer translucent WinUI 3 playback controls above the `SwapChainPanel` so DWM
     composites SDR UI cleanly over the 10-bit PQ HDR video surface.

## Requirements (Windows)

- Windows 10 22H2+ or Windows 11 (`x64` or `ARM64`)
- .NET 9 SDK (`net9.0-windows10.0.22621.0`)
- Windows App SDK 1.6+
- `velox_ffi.dll` and LGPL `libmpv-2.dll` (from `velox-mpv-builds`)

## Build

```powershell
dotnet build apps/windows/Velox.Windows.csproj -p:Platform=x64
```
