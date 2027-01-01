# apps/apple/TV (tvOS SwiftUI Shell)

10-foot Apple TV (`tvOS`) native shell sharing `VeloxCoreBindings`,
`Velox/Core`, `Velox/Models`, and `VeloxPlayer` (`CAMetalLayer` + `moltenvk` +
`libmpv`) with `apps/apple/`.

> **Status: Shell only.** Target wiring in `Velox.xcodeproj` and full 10-foot
> screens wait for the TV design prototype (`docs/prototype/ui.html`) and the
> `arm64-apple-tvos` `libmpv` slice from `velox-mpv-builds`.

## HDR & TV-Specific Requirements

- **Video surface**: Reuse `CAMetalLayer` + `moltenvk` (`vo=gpu-next`,
  `target-colorspace-hint=yes`) with `wantsExtendedDynamicRangeContent = true`
  on the main thread.
- **Match Dynamic Range & Frame Rate**: Set `AVDisplayCriteria` via
  `TVDisplayCriteriaBridge.swift` (`UIWindow.avDisplayManager.preferredDisplayCriteria`)
  so Apple TV switches the TV into HDR10 / HLG / Dolby Vision and 23.976 Hz.
- **Input**: Siri Remote focus engine (`@FocusState`, `.focusSection()`,
  `.onMoveCommand`, `.onPlayPauseCommand`, `.onExitCommand`).
- **Sources**: Network-first (SMB, WebDAV, Jellyfin, Emby, Plex); tvOS does not
  provide a local file picker.
