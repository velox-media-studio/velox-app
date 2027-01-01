# Media server sources (Jellyfin and Emby)

A server is a source. The core shows it as a read-only filesystem, so browsing,
the folder cache, source status, playback and scrub previews work as they do for
other sources.

This document covers signing in, browsing, direct play, putting server items
into the library and keeping playback state in step.

Server-side transcoding is not supported.

## Paths

Paths are made of server ids. A child path always starts with its parent's path.
Names shown to the user are separate from paths. Never show a path.

| What | Path |
|---|---|
| Library | `<library>` |
| Movie in a movie or mixed library | `<library>/<item>.<version>.<ext>` |
| Series in a show or mixed library | `<library>/<series>` |
| Season | `<library>/<series>/<season>` |
| Episode | `<library>/<series>/<season>/<item>.<version>.<ext>` |
| Episode with no season id | `<library>/<series>/<item>.<version>.<ext>` |
| Home videos and other video libraries | The server's folders: `<library>/<folder>/.../<item>.<version>.<ext>` |
| Disc (ISO, Blu-ray or DVD folder) | `<...>/<item>.<version>.disc.m2ts` |
| External subtitle | `<folder>/<item>.<version>[.<lang>][.forced][.default][.<n>].<ext>` |
| Poster of anything at `<parent>/<id>...` | `<parent>/<id>.primary.jpg` |
| Backdrop | `<parent>/<id>.backdrop.jpg` |

- A mixed library (no type set on the server) uses the same paths as movie and
  show libraries. It does not follow the server's folders.
- `.`, `/`, `\` and `%` inside a server id are written as `%2E`, `%2F`, `%5C`
  and `%25`.
- A folder segment never contains `.`. A file segment always does.
- Every version of an item is its own file. The version name is in the entry
  name when there is more than one. Emby lists only one version unless the
  request's `Fields` also name `AlternateMediaSources`.
- `<ext>` comes from the server's container. An unknown container becomes `mkv`,
  so the file is still listed.
- `<n>` is only added when two subtitles would otherwise share a path.
- Posters and backdrops can be read but are not listed.

Entry names: `Film (2001).mkv`, `Film (2001) - Version.mkv`,
`S01E02 - Title.mkv`, `Series`. A season is named as the server names it.

## Signing in

Start a connect attempt with a draft: `kind` is `Jellyfin` or `Emby`, plus
address, user name and password. The password may be empty.

- If the server is the other kind, the source is saved as what it really is.
  `FfiDraftConnection.kind()` says which.
- Jellyfin is told apart by `ProductName` in `/System/Info/Public`. Emby sends
  no such field: an answer with a server name and no product name is Emby.
- There is no oldest Emby version. It is tested with 4.10.
- The default source name is the server's name.
- `FfiDraftInfo.unencrypted` is true for plain `http`.
- Without a scheme, `https` is tried first. Without a port, the default ports
  and 8096 are tried.

### Errors

`FfiSourceError` gets no new cases, because apps match it exhaustively. Where an
existing case is not precise enough, `FfiConnectAttempt.server_failure()`
returns the reason after `result()` has failed.

| Situation | `FfiSourceError` | `server_failure()` |
|---|---|---|
| Not a media server | `NotAServer` | none |
| Wrong user name or password | `WrongPassword` | none |
| Server too old (Jellyfin before 10.9) | `Unsupported` | `TooOld { version, minimum }` |
| Account disabled | `PermissionDenied` | `AccountDisabled` |
| Moved to another address, or only reachable over plain `http` | `Other` | `AddressChanged { address }` |
| Certificate not trusted | `CertificateUntrusted` | none |
| Certificate changed | `CertificateChanged` | none |
| Cannot connect | `Offline` | none |
| Timed out | `Offline` | `TimedOut` |
| The address now answers as another server (editing a source) | `Other` | `DifferentServer` |

For `AddressChanged`, show the new address, and start a new attempt with it if
the user agrees. No password has been sent to the new address.

For `DifferentServer` nothing is saved: every id of the source would be wrong.
Ask the user to add the server as a new source. No password is sent to it.

The same user of the same server at a second address is the same source:
`existing_source_id` is set and `save` fails with `AlreadyExists`. The source
options keep `server_id` and `server_user_id` for this.

For a saved source, `update_connection` fails with the same `FfiSourceError`
cases. `FfiSources.edit_failure(source_id)` returns the reason. It belongs to
that attempt only: the next `update_connection` clears it, and the saved source
is not affected.

`FfiSources.server_failure(source_id)` says more about why the saved source
itself cannot be used, from its own connection. A form that changes the address
or login uses `edit_failure`; pages use `server_failure`.

### What is stored

In the credential store:

- The password, under `velox.source.*`, like other sources. An empty password
  stores nothing.
- The login session, under `velox.session.<source id>`: token, user id, server
  id, device id, base address and user name. It stays on this device. Sync must
  never copy it.

The device id is derived from a random string made once per install (kept in the
`settings` table) and the address and user name. No hardware id is used. Each
source gets its own id, because a server ends the previous session when the same
device signs in again.

The device name is `Velox`, unless the app calls
`FfiSources.set_device_name` with a generic name such as `iPhone`, `iPad` or
`Mac`. Never pass the computer's name.

When the server rejects the token, the core signs in again with the stored
password, once. If that fails too, the source becomes `WrongPassword`.

A refused password is also remembered across restarts, because a server locks an
account after a few wrong ones: the entry of the login session is replaced by a
mark, and while it is there the source is `WrongPassword` and nothing signs in.
Replacing the password, or asking to reconnect, removes the mark and tries once.
Other kinds of source are not affected.

Removing a source asks the server to end the session (best effort) and deletes
both entries.

## Choosing libraries

`suggest_folders` returns the server's libraries. It does not walk them.

| Library | `kind` | `selected` | `locked` | Count |
|---|---|---|---|---|
| Movies | `Movie` | yes | no | `video_count` = movies |
| Shows | `Show` | yes | no | `subfolder_count` = series |
| Mixed | `Auto` | if it has any | no | both of the above |
| Home videos and other video libraries | `Auto` | no | no | unknown |
| Music, photos, books, live TV, playlists | none | no | yes | unknown |

Home videos and other video libraries can be browsed and played. The first
version does not import them into the media library.

Locked libraries do not show up when browsing.

Counts are valid when `counts_known` is true.

## Playback

Open a file with the same call as any source. The original file is streamed with
byte ranges.

- A disc entry cannot be played. `server_path_is_disc(path)` says so, so the app
  can mark it in the list. Opening one fails with `Unsupported`.
- If the token expires while playing, the core signs in again and continues.
- The title defaults to the entry name.

## Subtitles

External subtitles of the playing version are found and loaded like subtitle
files beside a video. Embedded tracks are read from the video. A folder listing
also contains the external subtitle files of its videos (visible with "show
all").

## Images

Read `<parent>/<id>.primary.jpg` or `.backdrop.jpg` with `read_small`. Posters
are at most 1000 pixels wide, backdrops 1920. `stat` on the same path returns
the server's image tag in `etag`.

## Known limitations

- A film split into several files (`cd1`, `cd2`) plays its first part only.
- On Emby each version is also an item of its own. The watched flag is shared,
  but a position that another client reports under the id of a second version
  stays with that id and is not read here.
- No transcoding.

## What the app calls

Existing calls, unchanged: `start_connect`, `open_folder`, `suggest_folders`,
`save`, `summarize`, `update_connection`, `reconnect`, `remove`,
`open_source_file`.

Progress sync needs no new call. It uses `set_foreground`, which apps already
call when they enter or leave the foreground.

New:

- `FfiConnectAttempt.server_failure()`
- `FfiDraftConnection.kind()`
- `FfiSources.server_failure(source_id)`
- `FfiSources.edit_failure(source_id)`
- `FfiSources.set_device_name(name)`
- `server_path_is_disc(path)`

Source states are the existing ones: `Online`, `Offline`, `WrongPassword`,
`CertificateUntrusted`, `CertificateChanged`, `KeychainUnavailable`.

## Library import

Scanning a Jellyfin or Emby source imports its items. It lists them through the
API, one library at a time, and never walks the filesystem. The app calls the
same scan interface and reads the same scan state as for other sources.

### What is imported

| Library | Imported |
|---|---|
| Movies | movies |
| Shows | series, seasons, episodes (each kind listed for the whole library) |
| Mixed (no type) | both |
| Home videos and other video libraries | nothing |

Discs, episodes without a file and episodes without a number are skipped. A
skipped item's file, if a folder listing already recorded it, is left as it is.

Pages hold 200 items; a page that times out is asked again at half the size.
Each page starts with the last item of the one before, so a list that moved
between two requests is noticed. Lists of ids alone hold 1000 items a page.
People are asked for movies and series, not for episodes.

A series is written with the first of its episodes. A series with no episode is
not added, and is only updated if the library already has it. When an incremental
import meets an episode whose series it does not have, or a series that became
another one, it does a full import of that library right after.

### Storage (schema version 2)

- `files.display_name`: `Title (Year).mkv` for server files, empty otherwise.
  Every file name shown or searched comes from it. Ids are never shown.
- `files.server_file_name`: the name, without folders, of the file on the
  server's own disk, if the server tells it. It is not logged or shown.
- `server_items`: which library item each server item became, with the values
  the entry had before this server wrote to it and the values it wrote.
- `server_play_states`: the playback state last seen on the server.

Server files have `probed = 1`: their media information and tracks come from the
server. Posters and backdrops are `images` rows with `source_path` and
`source_etag`.

Version 2 is not released. It has its own fingerprint, so that a database made
by an earlier development build is carried into a new one.

### Merging

A movie joins, in this order:

1. the entry with the same TMDB or IMDb id;
2. the entry that has the same file from another source;
3. the entry with the same title and year, where a year is missing by the rules
   for files named by hand;
4. an entry of the same year whose title is the item's original title, or the
   other way round.

A show is found by id, then by the episodes of the same files, then by title.
An episode uses the entry its file already has in that show, even where the
server numbers it differently.

#### The same file

One file is a media server's and the other is not, they have the same number of
bytes, and:

- if the server tells its file name, the names are equal, ignoring case and
  Unicode form;
- if it does not, the size is at least 50 MB and no other file that is not a
  server's has it.

This works in either order, whichever source was added first. It never moves a
local file to another entry. A manually matched entry is joined too, and only its
empty fields are filled.

#### Whose details count

The user's manual choice, then a local NFO, then the server, then the file name.
So a server:

- replaces details of an entry only known by its file names;
- otherwise fills empty fields only, and may later update what it wrote itself;
- never changes which item a manually matched file belongs to.

Genres and people are lists: a server replaces one only while it is empty or
still as that server left it. With two servers, the first one to fill a field
keeps it. Server images rank below local images and TMDB images.

#### When the server's answer changes

When an item gets another TMDB or IMDb id, its files move to the entry that has
the new id. If there is none, the entry is updated in place when only this item
uses it, and a new one is made when other files use it. A renumbered episode
moves the same way. An entry an item leaves gets back what the item wrote to it.

Removing a server source restores every value and list it wrote that is still
unchanged, and removes its images.

### Missing items and refreshing

The first scan and a scan the user starts list everything, also while an
automatic scan is running. An automatic scan asks for items saved since the last
import, less 24 hours, then lists ids only to find deletions.

Files are marked missing only after a library was listed to the end: no skipped
entry, every page reporting the same total, and that many different ids. A file
of a listed item that was not imported is not marked. A library that suddenly
lists nothing marks nothing, as for folders.

Cancelling or losing the connection keeps what was imported. The next scan does
it all again and finishes.

### Search

A server file is indexed under its path, so equal names stay apart. A search
result has the path to open in `open_path` and no folder. The app opens
`open_path` when it is set, and `path` otherwise.

### Playback state

The first time a file is imported, the server's watched flag and position are
copied to local progress. If both sides have them, the newer one wins; a local
state without a time loses. A later import changes neither side: that is the
progress sync's work.

## Progress sync

Three copies are compared: the local state, the state last seen on the server
(`server_play_states`) and the state the server has now. Progress of server
files never goes to iCloud.

### Marking local changes

Triggers on `play_states` count every change to a server file (playing,
marking, undoing, marking in bulk) in `server_play_states.dirty`, in the same
transaction, so no way of writing can be missed. What the import or the sync
writes takes its own mark back. The count stays until the server has the
change, also across restarts.

### Reporting playback

While a server file plays, it is reported as direct play with the media source
id: at the start, on pause, resume and seek, every 10 seconds while playing, and
at the stop.
The server's dashboard and plugins see it as usual. The same film played from a
folder or a share is not reported. A failed report never disturbs playback.

After a successful stop report the item is read again, saved as the last seen
state and unmarked, unless it was changed here since the playback ended.
Starting to play can make a server forget that the item was watched. When it is
still watched here and the server says it is not, it is sent again.

### Sending and reading

Both happen when a source comes online, the app opens or returns to the
foreground and a scan finishes; sending also happens right after a change,
and when a playback has ended, for what changed while it was still ending.
When the app opens or returns to the foreground, reading is at most once a
minute, so that what was watched on another device shows up. When a source comes
online or a scan finishes it is at most once every 15 minutes, except after a
full scan, which is what a scan the user starts is. After reading failed it is
not tried unasked for a minute. An item that is playing is left alone.

A position is compared and sent by the rule for what can be resumed here: under
60 seconds, or from 90 % of the length on, it is 0. Sending reads only the files
with a change, and reporting only the one that plays.

Sending, per marked item: read the item; set the watched flag with the played
calls if it differs, with the time it was watched (`datePlayed` on Jellyfin,
`DatePlayed` as `yyyyMMddHHmmss` in UTC on Emby); write the position with the user data call
(`POST /UserItems/{id}/UserData` on Jellyfin,
`POST /Users/{uid}/Items/{id}/UserData` on Emby) if it differs; read the item
again and keep that as the last seen state. Nothing is sent that the server
already has.

Reading lists the watched and the resumable movies and episodes of each imported
library, 1000 a page. An item in neither list that had a state is not taken as
cleared: a server that just started or is scanning, or one that limits what may
be seen at this hour, lists less. Those items are asked for by id, 100 at a
time, and the local state is cleared only when the server says it is not watched
and has no position. An item that is not returned is left alone.

| Server since last seen | Changed here | Result |
|---|---|---|
| same (positions within 1 s) | no | nothing |
| same | yes | send |
| changed | no | follow the server |
| changed | yes | the later one; this device when the server gives no time |

The server may keep something else than it was sent (it drops a position near
the start, and counts one near the end as watched). The value read back is what
it has, not a change, so nothing goes back and forth.

### Versions and episodes

The server keeps one state per item. Of an item with several versions, the one
played last here is sent, and what is read goes to that one, or to the first
version when none was played. An item cleared on the server is cleared on every
version. A file holding several episodes is one item, and its state is theirs.

### A password that no longer works

A changed password also ends the token. The first sign-in that fails, from
sending, reading or reporting, puts the source in the same "wrong password"
state as browsing does. Nothing signs in or reports while it is in that state,
and the changes stay marked. As when browsing, it is not tried again by itself,
also after a restart: only when the password is replaced or the user asks to
reconnect.

### Removing a source

What is unsent is sent first, for at most 3 seconds.

### Testing against a server

The tests in `velox-library` named `a_real_jellyfin_server_...` and
`a_real_emby_server_...` run only when `VELOX_JELLYFIN_URL`, `_USER` and
`_PASSWORD`, or the same with `VELOX_EMBY_`, are set. The progress test changes
the watch state of the longest film: use a server that can be restored.

The tests that sign in, browse and import also need `VELOX_<KIND>_MEDIA`, the
server's media folder on this disk, and its test media and users (see the top of
`real_server.rs`).
