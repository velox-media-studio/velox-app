# apps/android/tv (Android TV / Google TV Compose Shell)

10-foot Android TV / Google TV shell sharing the Rust core, Kotlin UniFFI
bindings, and `libmpv` `SurfaceView` playback engine with `apps/android/`.

> **Status: Shell only.** Stored under `apps/android/tv/` so the current phone/
> tablet build (`apps/android/build.py`) does not require `androidx.tv`
> artifacts yet. Once the TV design prototype (`docs/prototype/ui.html`) is
> merged, add `androidx.tv:tv-material` / `tv-foundation` to `build.py` and
> wire `TvMainActivity` + `LEANBACK_LAUNCHER` into `apps/android/src/main/`.

## HDR & TV-Specific Requirements

- **Video surface**: Always use `SurfaceView` (never `TextureView`) with
  `vo=gpu-next`, `gpu-context=android`, and `target-colorspace-hint=yes` so
  HDR10 / HLG / Dolby Vision RPU output stays zero-copy on the hardware
  composer plane.
- **Window HDR & Frame Rate**: Enable `ActivityInfo.COLOR_MODE_HDR` on the
  window and call `Surface.setFrameRate` / `Display.Mode` switching for 23.976 Hz
  cinema playback, plus `AAudio` / `spdif` passthrough for AC3 / DTS-HD / TrueHD.
- **Input**: D-Pad focus navigation via Compose for TV (`androidx.tv:tv-material`,
  avoiding legacy Leanback XML).
