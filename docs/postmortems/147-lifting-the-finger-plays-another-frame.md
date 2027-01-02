# Lifting the finger from the seek bar played from another frame than its picture

- Pull requests: #147
- Files: `crates/velox-preview/src/planner.rs`, `apps/apple/Sources/VeloxPlayer/ScrubLanding.swift`, `crates/velox-session/src/core/bridge.rs`

## Symptom

The small picture over the seek bar showed one frame, and playback carried on from another after the finger was lifted. The small picture then grew over the video and was replaced by a different one.

## Root cause

Two places did not agree. The picture was often the nearest keyframe: the exact frame was only fetched for local files, after the finger rested. The release ignored the picture and seeked to the finger's position.

In transport streams there was a second cause. An exact seek ended on the next keyframe, because the format has no index and the demuxer lands late.

## Dead ends

Fetching a better picture (#75, #82) narrowed the difference for local files only. It could not remove it while the release seeked to something else than what was shown.

## What we do now

The picture carries its own time. A release starts playback there when it is close to the finger, and otherwise seeks to the finger and fades the small picture out. Network files get the exact frame too, within a time limit. For files mpv reports as `mpegts`, seeks start 2.5 seconds early (`hr-seek-demuxer-offset`).

## What guards it

- `apps/apple/VeloxTests/ScrubLandingTests.swift::aCloseEnoughPictureIsWherePlaybackStarts` (run by hand with `swift test` in `apps/apple`): the release rule. Seen to fail without the fix: not tried.
- `crates/velox-session/tests/real_mpv/scrub.rs::playback_starts_at_the_frame_of_the_seek_bar_picture` (run by hand with `cargo test -p velox-session --test real_mpv` and `VELOX_LIBMPV` set to the apps' library): the seek ends on the picture's frame. Seen to fail without the fix: for transport streams, with the offset at 0.

## Not covered

Transport streams with keyframes more than a few seconds apart can still end late; the bar then shows where the player is. With keyframes ten seconds apart on a slow network, half of the exact frames were given up in a measurement, and the release follows the finger. The Android app still releases to the finger.

## Lesson

A preview is a promise. Use the time of what is on screen, not the time that was asked for.
