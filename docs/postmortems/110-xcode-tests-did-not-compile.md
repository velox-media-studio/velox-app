# The Xcode tests did not compile on main while every check was green

- Pull requests: #104 (introduced it), #110 (fixed it)
- Files: `apps/apple/Package.swift`, `apps/apple/VeloxTests/GoldenVectorsTests.swift`, `apps/apple/VeloxTests/PlayerBehaviorTests.swift`, `scripts/check-apple.sh`

## Symptom

On `main`, the Xcode test targets failed to compile for both macOS and iOS. All checks on #104, which had just been merged, had passed.

## Root cause

The app's code is built two ways, and GitHub builds only one of them.

- The Swift package splits the player into its own module, `VeloxPlayerLogic`. The Xcode project has no such module. `GoldenVectorsTests.swift` imported it, which works only in the package.
- `PlayerBehaviorTests.swift` used the core's bindings without importing them. The package leaves that file out, so only Xcode compiles it.

GitHub runs `swift test` on the package. It does not build the Xcode project, its test targets or a Release configuration, because it uses no Mac runners. A green result says nothing about them.

## Dead ends

None recorded. The failure was found while checking the Apple side after the merge.

## What we do now

Before merging a change to the app, run on a Mac:

```
scripts/check-apple.sh
```

With no argument it runs `all`: Debug and Release builds, the unit tests on macOS and a simulator, and the UI tests. `build` or `test` runs one part. It does not rebuild a core that is already there, so after changing the Rust core run `scripts/build-apple.sh` first.

Read the whole output, and check the summary lines: the script exits non-zero if a step failed.

## What guards it

No automated check. Nothing on GitHub fails if the Xcode project stops compiling.

- `scripts/check-apple.sh`: run by hand on a Mac, as above.

## Not covered

- A merge made without running the script can break `main` again in the same way, and nothing will report it.
- A test file that the package leaves out is compiled only by Xcode.

## Lesson

A green check covers only what it builds. Know which targets no check builds, and build those by hand before merging.
