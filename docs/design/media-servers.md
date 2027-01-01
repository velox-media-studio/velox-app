# Media server sources (Jellyfin and Emby)

A server is a source. The core shows it as a read-only filesystem, so browsing,
the folder cache, source status, playback and scrub previews work as they do for
other sources.

This document covers signing in, browsing and direct play. Putting server items
into the library and syncing progress both ways come later.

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
  name when there is more than one.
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
cases. `FfiSources.server_failure(source_id)` returns the reason.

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
- No transcoding.

## What the app calls

Existing calls, unchanged: `start_connect`, `open_folder`, `suggest_folders`,
`save`, `summarize`, `update_connection`, `reconnect`, `remove`,
`open_source_file`.

New:

- `FfiConnectAttempt.server_failure()`
- `FfiDraftConnection.kind()`
- `FfiSources.server_failure(source_id)`
- `FfiSources.set_device_name(name)`
- `server_path_is_disc(path)`

Source states are the existing ones: `Online`, `Offline`, `WrongPassword`,
`CertificateUntrusted`, `CertificateChanged`, `KeychainUnavailable`.

## For the library and progress work

- Scanning a server source still returns `UnsupportedSourceKind`. This is where
  library import goes: list items through `velox-mediaserver`, not by walking
  the filesystem.
- Store each file with the locator in the table above. Use
  `velox_sources::media_server::video_path` so that both sides agree.
- Write the poster path to `images.source_path` and the image tag to
  `images.source_etag`.
- Playing a server file already creates a `files` row and saves local progress.
  Its locator is ids, so any list that shows file names must take the title from
  the library instead.
- Browsing a server source records nothing for search. Search has to come from
  the library entries.
- `SourceManager::media_server(source_id)` gives the server of a source. Make
  every API call through `MediaServerFileSystem::request`, which signs in again
  when the token is rejected. Server progress does not go to iCloud.
- Where the core shows or matches a file by name it asks
  `velox_core::names::file_name`. A stored display name plugs in there.
