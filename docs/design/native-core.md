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

### Remembered tracks

The core keeps what the user picks with no work from the app. A choice of audio
or subtitle applies to the whole show, movie or folder, delays to the file.
`open_source_file` and `play_target` give what they play its memory;
`open_local` and `open_fd` have none. `FfiPlayerConfig.remember_tracks` (on by
default) switches both use and saving, and
`FfiPlayerSession.forget_track_choices` drops the choices for the item playing.
The app is not told whether a track was remembered. The rules are in
[playback-session.md](playback-session.md#17-remembered-tracks).

## The library wall

The wall is `get_library_page` plus two calls around it. Each answers from one
read transaction and carries the library revision it saw.

**Filter.** `category` is `Movie`, `Show` or `Animation`; the three do not
overlap and add up to everything. Anything with an animation genre, film or
series, is only animation. Genre names arrive in the language of the metadata,
so the name is recognized when the genres are written and stored on the title.
`long_unwatched_days` keeps titles added at least that long ago and never
opened, and `any_hdr` titles with a file in any HDR format. Both combine with
every other field. `source_id`, `resolution` and the HDR fields have to be met
by the same file.

**Sections.** `get_library_sections(filter, sort, direction,
utc_offset_minutes)` returns each section's label and the offset of its first
title, in the order of the pages:

| Sort | Sections |
|---|---|
| Title | `A` to `Z`, then `#` for everything else, in both directions |
| Year | one per year, then one without a year |
| Added | one per month at the given UTC offset |
| Rating | one per tenth, as shown on a card, then one without a rating |
| Last played | none; rejected as an invalid argument |

One offset is applied to every date, so a title added within an hour of a month
boundary can fall in the neighbouring month across a daylight-saving change.
A page with another revision than the sections means both have to be read
again.

**Overview.** `get_library_overview` returns the counts per category, year and
genre, whether there is a source, and for each offline source how many titles
it takes away: those with a file on it and none that can be played. A series
counts only when none of its episodes can be played. A title with files on
two offline sources is counted under both. When there are sources but not a
single title, `unrecognized` names the finished scan with the most videos and
its folder; show scan progress instead while a scan is running.

**Availability** is not stored on titles. It follows the state of their
sources at the time of the query, and a source going offline or coming back
raises the library revision, so `on_library_changed` is the signal to read
again. Offline is noticed when the source is used or checked, or the network
changes; an offline source is then retried on its own.

**Continue watching.** For a series whose next episode has not been started,
`previous_season_number` and `previous_episode_number` name the episode just
finished. They are empty while an episode is partly watched.

## Pictures

Pages give an `imageId` with each poster, backdrop, logo or still. Ask the core
for the file; do not read `localPath` or `remoteUrl`.

```swift
let request = core.imageRequest(imageId: art.imageId, minWidthPx: 342)
let image = try await withTaskCancellationHandler {
    try await request.load()
} onCancel: {
    request.cancel()
}
```

`minWidthPx` is the width on screen in pixels. The answer is an absolute path
and the size of the picture, which may be larger than asked for, or smaller
when nothing larger can be had. Decode the file straight away and do not keep
the path: the cache may drop it, and asking again brings it back.

A picture lying beside the video files (`poster.jpg`, `<video>-thumb.jpg` and
so on) comes before one from the metadata service. It is read from its source
when first asked for. When it cannot be had, the next picture of the same title
is returned instead, so the file may not be the one the `imageId` named.

| Error | Meaning |
|---|---|
| `NotAvailable` | There is no such picture; show the placeholder |
| `Unreachable` | The server or source cannot be reached; try again later |
| `Broken` | Damaged, too large or in an unsupported format |
| `Cancelled` | `cancel()` was called, the request was released, or the cache was cleared |
| `Closed` | The core is closed |
| `Storage` | The cache or database could not be used |

Failures are remembered for a while, so asking again at once costs nothing.
`onNetworkChanged` forgets the short ones: a server or source that could not be
reached, and a server that answered 429 or 5xx.

At most four pictures are fetched at a time, in the order asked for. While a file
opened with `openSourceFile` streams from a source, that source gives one picture
at a time. The core tracks this itself, until playback stops, fails or ends, or
other media takes over.

The cache is in `images` under the cache directory and is kept under 500 MB.
`imageCacheSize()` and `clearImageCache()` are for the settings page. Fetching a
picture does not raise the library revision.

### Storage page

`storage_usage(places)` is a free function, so it works without a core. The app
passes the database path, the core and player cache directories, the app bundle
and the folders it owns, and gets every file there once, by kind: the app,
the database, pictures, offline folder listings, seek bar pictures, subtitles,
files the user put in the app's folder, and other. The deepest matching folder
decides the kind, and a file under two roots is counted once.

For the database it gives the main file, the write-ahead log, the other files
beside it, the free pages inside, and the size of each table with its indexes,
from SQLite's `dbstat`. It opens the database read-only, so it never
checkpoints or removes the log. When the file cannot be read, the sizes on disk
are still given and `unreadable` is set. The call walks the disk, so the apps
run it off the main thread. The page is shown in `design/ui.html` under
Settings → Storage.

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

## Media information

The core reads resolution, HDR, codecs, channels, duration and tracks from the
headers of every movie and episode file, newest first, and then of the files
that were not recognized. Results arrive as `onLibraryChanged`, saved in batches
of up to 50 files or 5 seconds.

It reads only while the app is in the foreground, the source is online and the
source is not queued or listing: one file at a time while titles are being
identified, otherwise two per source and four in all. A source that a file is
streaming from is left alone until playback ends. Nothing is polled, and nothing
is asked of a server when there is nothing to read.

`core.readMediaInfo(fileIds)` is for a page that is being shown. It returns at
once; those files are read first and saved one by one. The latest request goes
ahead of earlier ones and 200 files are remembered. These are still read during
playback from the same source and on a metered network, one at a time. Files
already read are ignored.

`core.setNetworkMetered(true)` limits reading from servers to what pages ask
for. Local folders are not affected.

A network error or timeout is not held against a file; after three in a row the
source is left until it comes online again or five minutes pass. A file that
cannot be understood is not tried again until its size or modification time
changes.

A file outside the media library is read only after it has been played, so
that its badges stop going by its name. It waits until nothing is playing from
its source and the network is not metered. A server's file is asked for when
playback lets go of it; a local one at once.

A file that meets such errors three times is set aside, so that it is not tried
over and over. It gets another chance after the next scan, when its source comes
online again, or when a page asks for it.

## Quality badges

The core makes one ordered list of badges; an app only draws it: resolution,
dynamic range, sound, channels, then frame rate from 48 fps up. Lists carry it
as `badges` on movie versions, file details, episodes, show details and folder
videos. It comes from the file's header once that has been read, and from its
name until then or when it cannot be read.

`LibraryQuery.posterBadges` is off by default. When on, each card carries only
8K or 4K and the dynamic range: the best available file of a movie, or of all
episodes of a show.

`playbackDetails().badges` describes what is playing, so its sound is the
current audio track, not the best one in the file.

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

## Seek bar pictures: the decoder

`velox-preview` calls the frame functions of the playback library
(`velox_frames.h`, version 1) from Rust, so the apps implement nothing but a
listener. The functions are looked up at run time: `RTLD_DEFAULT` on Apple
platforms, the already loaded `libmpv.so` on Android and Linux. A library
without them, or with another version, answers `Unsupported` and nothing else
changes. On Apple platforms the symbols have to be exported by the app or a
framework it links; an archive member nobody references is not linked in.

The apps get `set_preview_listener`, `preview_at`, `preview_end` and
`set_preview_policy` on the player, and `preview_cache_size(cache_dir)` and
`clear_preview_cache(cache_dir)` without one, so a settings page can use them.

## Fixing matches

`core.matching()` returns `FfiMatching`: the list of files that were not
recognized, searching, and every manual change to what a title was matched as.

| Call | What it does |
|---|---|
| `review_list()` | Groups of unrecognized files with their candidates, muted ones included and flagged |
| `search(text, year, kind)` | A title, a TMDB id (`#123` or five or more digits) or a `themoviedb.org` link |
| `poster_request(path, width)` | A candidate's poster, through the image cache |
| `current_match(target)` | What a movie or show is matched as, and its files |
| `episode_table(files, show)` and `edit_episodes(table, edit)` | Which episode each file is |
| `apply_movie`, `apply_show`, `apply_custom`, `split`, `restore_auto`, `set_muted` | The changes; each returns an undo token |
| `undo(token)` | Takes back the latest change |
| `check_metadata_key(key)` | Valid, rejected or unreachable; the key in use is left alone |
| `retry_unrecognized()` | Looks the unmuted unrecognized files up again |

**Rules**

- Every change is one transaction. Metadata is fetched first; if that fails
  nothing is written.
- Changed files are marked `manual`, so later scans leave them alone. Watched
  state belongs to files and is never touched. User files are never touched.
- Only the latest change can be undone, and only until the app is restarted. It
  expires when the same files, or the titles they moved between, were changed
  again.
- Episode numbers are computed in the core. The table is a plain value: the app
  keeps the previous one to go back.
- Files on media servers cannot be changed.
- A title filled in by hand is a movie without a TMDB id. Its cover is stored in
  the image cache and is never evicted.
- For a later sync, `VeloxDatabase::list_manual_matches` gives each manual
  decision with its source, path, target and time
  (`files.match_changed_at_ms`, kept by a trigger).

**Specials.** A row keeps its regular `season` and `episode` while `special`
is set, so unmarking it gives the row back. `special_number` is its number in
season 0, and is known only when the name says so (`S00E03`, `SP2`), the file
is already linked in season 0, or it was set with season 0. The app need not show
it. A special without one is numbered after everything known: the metadata's
season 0, the specials the library already has for other files, and the numbers
given in the same change. A special the metadata does not describe is titled
with the label in its name, else the tidied name, else the file name; an episode
that has a title keeps it, and a refresh with no title does not clear it.

**Waiting.** A show search looks up season counts together and waits two seconds
at most for them. Applying a show fetches up to four seasons at once; one
failure writes nothing.

**How undo works.** The change is first run inside a savepoint to learn which
movies and shows it touches, then rolled back. Their rows are copied, and the
change is run again for real.
