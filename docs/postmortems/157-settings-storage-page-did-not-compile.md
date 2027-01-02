# The Xcode builds failed on main again

- Pull requests: #153 and #152 (introduced it), #157 (fixed it)
- Files: `apps/apple/Velox/Features/Settings/StorageSection.swift`, `apps/apple/Velox/Features/Library/LibraryView.swift`

## Symptom

With #153 merged in, all five Xcode builds (Debug and Release) failed:
`value of type '[StorageItem]??' has no member 'count'`. The same symptom as
[110](110-xcode-tests-did-not-compile.md).

With #152 merged in as well, the same five failed again:
`cannot find 'range' in scope` in `LibraryView.swift`.

## Root cause

#152 moved the visible range into the scroll state and left two uses of the
old name behind.

`usage.map { usage in usage.items.filter { ... } } ?? []` reuses the name of
the optional inside the closure, and the compiler took the result for a double
optional. GitHub type checks and tests the Swift package, and does not build
the Xcode app, so nothing there reported it.

## Dead ends

None. It showed on a branch that had not touched the file.

## What we do now

The list is read with optional chaining, `usage?.items ?? []`. Run
`scripts/check-apple.sh` after merging `main` into a branch too, not only
after changing `apps/apple`.

## What guards it

Nothing automated, as in 110: `scripts/check-apple.sh`, run by hand on a Mac.

## Not covered

A merge made without running the script can break `main` again.

## Lesson

A green check covers only what it builds.
