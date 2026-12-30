# The native core interface

What the Swift and Kotlin apps use to add sources, browse folders, scan and read
the library. Names are given as in Rust; Swift and Kotlin use camel case
(`startConnect`). Generate the bindings with `scripts/generate-bindings.sh`.

## Objects

| Object | What it is for | How you get it |
|---|---|---|
| `FfiCore` | The whole core. Create one per app | `FfiCore.open(config, secretStore, localRoots, listener)` |
| `FfiLibrary` | Library pages, search, watched state | `core.library()` |
| `FfiSources` | Saved sources: list, add, change, remove, browse | `core.sources()` |
| `FfiConnectAttempt` | One connection attempt in progress | `sources.startConnect(draft)` |
| `FfiDraftConnection` | A working connection that is not saved yet | `attempt.result()` |
| `FfiFolderCursor` | One folder listing | `openFolder(...)` on sources or a draft |
| `FfiSummaryCursor` | Counts of what some folders contain | `summarize(...)` on sources or a draft |
| `FfiCancel` | A cancel button for one call | `FfiCancel()` |

`config` holds the database file, a cache folder for listings, and the language
for metadata (for example `en-US`). Both paths must be real locations.

Keep `FfiCore` alive as long as you use anything it gave you. The async calls
run on the core's own threads, so they can be awaited from the main thread.

## What the app provides

**`FfiSecretStore`** (`load`, `save`, `delete`, `list`): back it with the
Keychain or Keystore. Passwords go only here, never into the database. Throw
`Locked` when the device has to be unlocked first.

**`FfiLocalRoots`** (`resolve`, `release`): turns a local source's address into
a readable path. The address is a string you choose, such as `documents:` or
`bookmark:7`. Do not use paths as addresses: on iOS the container path changes
with every app update. `resolve` returns `{token, path}` with an absolute path;
start security-scoped access there and end it when `release(token)` arrives.

Both may be called on any thread, several at a time. Keep them quick and do not
call the core from inside them. Any exception they throw becomes an ordinary
error.

## Callbacks

`FfiCoreListener` is called on one dedicated thread, one call at a time, in
order, with no lock held. You may call the core from inside a callback.

**Never wait synchronously for the main thread inside a callback.** Post to it
and return. A slow callback delays all later ones.

| Callback | Meaning | How often |
|---|---|---|
| `onLibraryChanged(revision)` | Read the library again | At most every 300 ms |
| `onSourceChanged(status)` | A source's connection state | Latest state only |
| `onScanChanged(state)` | A scan moved on | Progress at most 4 times a second per source |

Callbacks report the current state; they are not a log. A short-lived step can
be skipped. The final state of every scan is always delivered.

## Adding a source

1. `startConnect(draft)`, then `await attempt.result()`.
2. `draft.info()` gives the normalized address, whether the connection is
   unencrypted, the id of an identical saved source, and a suggested name.
3. Browse, `summarize` or `suggestFolders` on the draft.
4. `save(name, checkOnOpen, selections)`. Each selection is a folder and what to
   treat it as; an empty path means everything. A scan starts if any folder was
   chosen. With none, the source can be browsed but nothing is scanned.

Releasing a draft that was not saved leaves nothing behind.

For an untrusted certificate the attempt fails with `CertificateUntrusted`.
Show it, and if the user agrees, connect again with `trustedCertificate` set to
its `sha256`. For a saved source call `trustCertificate`, then `check`.

## Browsing

Call `next()` until it returns nothing; only that means the listing is over.
Every snapshot replaces the previous one. There are three cases to show
differently:

| Snapshot | Meaning |
|---|---|
| `complete` false | Still reading. The first snapshot may be empty, so do not show "empty folder" yet |
| `stale` true, no `refreshProblem` | What was read last time, while the folder is read again. **Not** a sign of being offline |
| `stale` true, with `refreshProblem` | Reading again failed; this is still the last listing |

Offline sources show what was read last. `showAll` also returns files that are
not video, audio or subtitles.

## Playing a file

```swift
let openId = try await session.openSourceFile(
    core: core, sourceId: sourceId, path: entry.path, fileId: entry.fileId,
    title: entry.title, startAt: .resume, paused: false)
```

One call plays a file of any source. Create the session with
`FfiPlayerSession.withLibrary(..., library: core.library())`, or progress is not
saved. `path` is the path browsing gave: relative to the source, `/` separated,
with no leading `/`. `openId` is the same number the other `open` methods return
and every state and position carries.

| Source | What the player gets |
|---|---|
| Local folder | The file's real path. Subtitles next to it are found. |
| Anything else | A `http://127.0.0.1` address served by the session's proxy |

Connecting runs on the core's threads; the caller only waits. What was playing
carries on until the new file is loaded, and the listener hears nothing about
the new one before that, so show your own loading indicator.

**The later operation wins.** While the call is connecting, any other `open`,
`stop` or `shutdown` on the session makes it fail with `Cancelled` (or `Closed`),
and it never loads anything. Cancelling the Swift task is not the way to stop
it; call `stop()`.

**Folder grants.** Playing a local file asks `FfiLocalRoots.resolve` for a grant
of its own. It is released once: when other media is opened, on `stop` or
`shutdown`, or when the open fails or is cancelled. Removing the source or going
to the background leaves the playing file readable. `release` can arrive during
a call into the session, so do not call the session or the core from it.

Removing a remote source is different: its stream can no longer be read.

**Progress.** Pass `fileId` when the listing has one. Without it the core looks
the file up by source and path, and records a new one with its size and
modification time. A recorded file is not in the media library; its progress
shows in folder listings, and a later scan of the same path adds it under the
same record. If recording fails the file still plays, without saved progress.

**Errors** are `FfiSourceError`: `Offline`, `WrongPassword`, `PermissionDenied`,
`NotFound`, the certificate cases, `SourceRemoved`, `InvalidAddress`,
`Cancelled` and `Closed`, among the others below. In all of these nothing was
loaded. A failure of the player itself while loading is `Other`. Once the file
is open, playback problems arrive on the player's listener.

Keep the core open while playing something remote.

## Scanning

`core.startScan(sourceId, path)` scans a source, or one folder of it.
`core.scanStates()` returns the latest state per source.

| Phase | Meaning |
|---|---|
| `Queued` | Waiting; two sources are scanned at a time |
| `Listing` | Reading folders |
| `Identifying` | `recognized` titles, `filesDone` of `filesTotal` |
| `Completed` | `added` new movies and shows, `unmatched` files needing review, and whether the metadata service worked |
| `Failed` | With the reason |
| `Cancelled` | Stopped by the app |

One source never has two scans running. A scan can also start by itself when a
source is online, `checkOnOpen` is on, the app is in the foreground and the last
full scan is more than 30 minutes old. This is not repeated for 5 minutes after
a failure, or 30 minutes after a cancel. Call `setForeground` when the app moves
to or from the background, and `onNetworkChanged` when the network changes.

Without a metadata key (`setMetadataKey`) scanning still works, but only titles
described by an NFO file enter the library. Other files are counted as
`unmatched` and are matched by a later scan once a key is set. The core does not
store the key: set it after every `open`.

## Cancelling

**Cancelling a Swift `Task` or a Kotlin coroutine does not stop the work.** Use:

| Work | Stop it with | The pending call then |
|---|---|---|
| Connecting | `attempt.cancel()`, or release the attempt | fails with `Cancelled` |
| Listing, counting | `cursor.cancel()` | returns nothing |
| `suggestFolders`, `check`, `reconnect`, `updateConnection` | the `FfiCancel` you passed | fails with `Cancelled` |
| A scan | `core.cancelScan(sourceId)` | ends in `Cancelled` |
| Opening a file | any other `open`, `stop` or `shutdown` on the session | fails with `Cancelled` or `Closed` |

Cancelling `check` or `reconnect` only stops waiting. Cancelling
`updateConnection` while it is connecting changes nothing; later than that it
may still save. The other calls only write the database and cannot be cancelled.

## Closing

`core.shutdown()`, or releasing `FfiCore` (which is what Kotlin's own `close()`
does), cancels all work and stops callbacks. It
returns at once, is safe on any thread including inside a callback, and may be
called twice. Running scans get a few seconds in the background to record that
they stopped. Afterwards calls fail with `Closed`; do not use the library object
either.

Shut down only when the app is done with the core. Going to the background is not a
reason: use `setForeground(false)`.

## Errors

`open` and `setMetadataKey` throw `FfiCoreError`: `Storage` (the database could
not be used), `InvalidArgument(field)` or `Closed`.

Everything about sources throws `FfiSourceError`. It never contains a password
or a full address.

| Case | Meaning | Usual response |
|---|---|---|
| `Offline` | Cannot reach the server | Retry later |
| `TemporarilyUnavailable` | The server asked to try later | Retry later |
| `WrongPassword` | Login rejected | Ask for the password |
| `PermissionDenied(account)` | This account may not do that | Name the account |
| `NotFound` | No such folder, file or source | Refresh |
| `CertificateUntrusted(certificate)` | Unknown certificate | Ask whether to trust it |
| `CertificateChanged(expected, presented)` | The trusted certificate was replaced | Warn before trusting |
| `ShareListingDenied` | SMB server will not list shares | Ask for the share name |
| `NotAServer` | The address does not speak this protocol | Check address and type |
| `Unsupported` | Server or source type cannot do this | Explain |
| `KeychainLocked` | Credential store is locked | Ask to unlock |
| `KeychainUnavailable` | Credential store failed | Report |
| `InvalidAddress(problem)` | The address could not be understood | Point at the field |
| `AlreadyExists(sourceId)` | Same address and account already saved | Open that source |
| `SourceRemoved` | The source was removed meanwhile | Leave its screens |
| `Cancelled` | The app cancelled it | Nothing |
| `Storage` | Database failure | Report |
| `Closed` | The core was closed | Nothing |
| `Other` | Anything else | Report |

`FfiSources.list()` also gives each source a `state` for showing next to its
name, the time of the last connection and scan, and how many titles it has in
the library. `check` asks the server again. `remove` deletes the source and its
password; files are never touched.
