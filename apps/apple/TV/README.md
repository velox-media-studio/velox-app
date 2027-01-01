# apps/apple/TV (tvOS SwiftUI Shell)

10-foot Apple TV (`tvOS`) native shell sharing `VeloxCoreBindings`,
`Velox/Core`, `Velox/Models`, and `VeloxPlayer` (`CAMetalLayer` + `moltenvk` +
`libmpv`) with `apps/apple/`.

> **Status: mpv + HDR shell wired.** `TVMetalSurfaceView.swift`,
> `TVPlayerEngine.swift`, `TVDisplayCriteriaBridge.swift`, and `VeloxTVApp.swift`
> are wired to `FfiPlayerSession` (`defaultPlayerConfig(platform: .tvos)`) +
> `libmpv` (`vo=gpu-next`). Target wiring in `Velox.xcodeproj` and full 10-foot
> screens wait for the TV design prototype (`docs/prototype/ui.html`) and the
> `arm64-apple-tvos` `libmpv` slice from `velox-mpv-builds`.

## HDR & TV-Specific Requirements

- **Video surface**: Reuse a delegate-free `CAMetalLayer` + `moltenvk`
  (`vo=gpu-next`, `target-colorspace-hint=yes`, `hdr-compute-peak=yes`);
  MoltenVK owns the HDR PQ / BT.2020 `colorspace` and `pixelFormat` directly on
  tvOS (and `libplacebo` handles Dolby Vision Profile 5/8 RPU reshaping).
- **Match Dynamic Range & Frame Rate**: Set `AVDisplayCriteria` via
  `TVDisplayCriteriaBridge.swift` (`UIWindow.avDisplayManager.preferredDisplayCriteria`)
  so Apple TV switches the TV into HDR10 / HLG / Dolby Vision and 23.976 Hz.
- **Input**: Siri Remote focus engine (`@FocusState`, `.focusSection()`,
  `.onMoveCommand`, `.onPlayPauseCommand`, `.onExitCommand`).
- **Sources**: Network-first (SMB, WebDAV, Jellyfin, Emby, Plex); tvOS does not
  provide a local file picker.
