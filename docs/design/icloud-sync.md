# Sync between devices

Status: implemented in `crates/velox-storage/src/sync/` and
`crates/velox-ffi/src/native_core/sync.rs`.
No app moves the records yet: the part described as "the app" is still to be
written.

Sources, watch progress and playback settings follow the user between their
Apple devices. The work is split:

- **The core** records what changed, builds records, merges them and writes
  the result back into the database.
- **The app** moves records to and from iCloud (`CKSyncEngine`) and keeps
  passwords in the keychain.

The core knows nothing about CloudKit and does not use the network for sync, so
another store can carry the same records later.

## 1. Records

One record is one thing.

| Field | Meaning |
|---|---|
| `name` | ASCII, at most 200 bytes: `<kind>.<first 32 hex digits of SHA-256(key)>` |
| `kind` | `source`, `progress`, `tracks`, `setting`, `device`; `match` is reserved |
| `content` | JSON object with a version number `v` (now 1). It always holds the key, because a name cannot be turned back into one |
| `modified_ms` | When the change was made, milliseconds since 1970 |
| `device_id` | Which installation made it |
| `deleted` | A deletion is a record too. Its content keeps the key |
| `server_tag` | Opaque bytes from the store, kept as given |

A record with an unknown kind is stored and left alone. A known record keeps
every field the core does not understand: a local change is laid over the
stored content, so an older version never drops what a newer one wrote.
`v` never goes down. Content that cannot be read is stored and not applied.

### 1.1 `source`

Key: the source's `uuid`, 32 hex digits, made when the source is added and kept
in a new `sources.uuid` column. Local folder sources are not synced.

```json
{"v":1, "uuid":"…", "type":"smb", "name":"Media", "address":"smb://host/share",
 "options":{"username":"viewer"}, "sort_order":0,
 "folders":[{"path":"", "included":false, "kind":"auto", "t":0},
            {"path":"films", "included":true, "kind":"movie", "t":0}],
 "pinned":[{"path":"films/new", "order":0, "t":0}],
 "password":true, "replaced_by":null}
```

`password` says whether the source signs in with one.

`options` is the stored source options as they are, unknown ones included. It
never holds a password. It does hold trusted certificate fingerprints, so a
certificate trusted on one device is trusted on the others.

`t` is when that one folder entry last changed. It is only used to join two
copies of the same source (§3.4).

A source of a type this version does not know is stored, not created.

Media servers (`jellyfin`, `emby`, `plex`) sync like any source, but nothing
played from them does: the server keeps that progress itself, and it wins.

### 1.2 `progress`

Key, one of:

| Case | Key |
|---|---|
| Movie with a TMDB id | `movie:<tmdb>:<part>` (`part` 0 when there is none) |
| Episode of a show with a TMDB id | `episode:<show tmdb>:<season>:<episode>` |
| Anything else in a synced source | `file:<source uuid>:<path>` |

An unrecognised file in a local folder has no key that means anything elsewhere
and is not synced. Recognised titles in local folders are.

```json
{"v":1, "scope":"episode", "tmdb":1000, "season":1, "episode":2,
 "file":{"source":"…", "path":"show/s01e02.mkv", "name":"s01e02.mkv", "size":1024},
 "position_ms":60000, "duration_ms":1200000, "watched":false,
 "played_at_ms":1700000000000}
```

`span` is added when the played file holds more than one episode: how many.

`file` is the file that was actually played, so a device that has not
recognised it yet can still match it by source and path. `file.source` is null
for a local folder.

A record describes the title, not one file: position and duration come from the
file played last, `watched` is true if any file of the title is watched. One
file holding several episodes produces one record per episode.

### 1.3 `tracks`

One record per scope and selection (audio, subtitle, second subtitle). Key:
`movie:<tmdb>:<slot>`, `show:<tmdb>:<slot>` or `folder:<uuid>:<slot>:<path>`.
Movies and shows without a TMDB id, and folders of local sources, are not
synced. The content holds the stored choice without its local `file_id`.

Audio and subtitle delays of single files are not synced.

### 1.4 `setting`

Key: the setting's name. Content: `{"v":1, "name":"…", "value":"…"}`, the value
being text the app chose. Only settings the app writes through the sync
interface are synced; they live in their own table, apart from device-local
settings.

### 1.5 `device`

Key: the device id. Content: id, name, model, `last_sync_ms`.

A device record is queued only after another record has been sent or applied
since it last went out. Device records do not count, so two idle devices never
keep answering each other.

## 2. Recording changes

Triggers write one row into a queue (`sync_dirty`: kind, local id, time in
milliseconds). They compute no content. The queue holds at most one row per
thing, so it stays small when sync is never used. Records are built when the
app asks what to send, and before anything received is merged.

Building a record compares the new content with the stored one. If they are
equal, nothing is queued to send, the stored time stays and the rows take that
time. Choosing the same track again is the one exception: it counts as a change,
so that it beats an older choice made elsewhere.

A change is stamped with the later of now and one millisecond after the record
it replaces. A device whose clock is behind therefore still wins with a change
it made after seeing another device's.

Files that appeared since the last look are found by their id, which only
grows, so scanning costs nothing extra.

Covered writes:

| Data | Writes |
|---|---|
| Sources | add, revive, rename, change address, login or options, reorder, remove |
| Folders and pins | folder rules (all three ways of writing them), pin, unpin |
| Progress | playback save, mark file, movie, episode, season or show, mark earlier episodes, undo |
| Tracks | save, forget |
| Settings | save, delete |

Changes that are **not** the user's are not sent:

- Rows that vanish with a file or a source (rescan, purge). A delete trigger
  records only while the file or source still exists.
- Progress moved to a renamed file. It is queued under the new key with the
  time the progress already had, not the time of the scan.
- Remembered tracks moved or dropped by a purge or a new match, handled the
  same way.
- Anything written while applying received records. A flag that the triggers
  check is set and cleared inside the same transaction, so a crash cannot leave
  it set.

A file that gains or changes its match gives its progress a new key. It is
queued under that key with the time it already had. The record under the old
key stays; when both reach one file, the later one wins.

## 3. Merging

### 3.1 Which copy wins

Between two copies of one name, the later `modified_ms` wins. Equal times: the
larger `device_id`. Both equal and contents differ: the larger content, byte by
byte. Every device therefore picks the same copy. Deletions follow the same
rule, so "changed then deleted" and "deleted then changed" both go to the later
one. Progress is one unit; its fields are not mixed.

### 3.2 Clocks that run fast

The app passes the time the store recorded for each record. If `modified_ms` is
more than five minutes after it, the store's time is used instead. Every device
reading that record computes the same value, and the sender adopts it when told
the record was saved. A device whose own write comes back with the time limited
this way takes that time too.

### 3.3 Joining for the first time

A device is *joining* until the app says the first fetch has finished. While
joining, a setting from the store beats the local one whatever their times.
Everything else merges as usual, so neither side loses sources or progress.
Settings only this device has are sent.

### 3.4 The same source added twice

Two live `source` records with the same type and canonical address and
different uuids are one source. The smaller uuid stays.

- Name, options and order come from the copy that wins under §3.1.
- Folders and pins are joined by path; where both have a path, the later `t`.
- The other record becomes deleted with `replaced_by` naming the one that
  stays. This is permanent whatever the times: a later change to it from a
  device that has not heard is applied to the one that stays.
- Local rows take the remaining uuid and keep their files, progress and
  password reference. Progress and tracks keyed by the old uuid are queued
  under the new one with the times they had.

The result depends only on the two records, so two devices doing this at once
agree. The joined record is stamped one millisecond after the newer copy, and
the retired one after itself, so that each replaces what the store holds.
Progress and choices already received under either uuid follow the row.

A removed source is not joined with anything. Adding the same address again
revives the local row and its uuid. A device that never had the source gets a
new uuid; progress keyed by source and path under the old one does not follow.

### 3.5 Deletions

A deleted record is kept, so a device that arrives late learns of it. After 180
days it may be removed: the core lists such names, the app deletes them from
the store and then tells the core to forget them. A device away longer than
that can bring a removed item back.

## 4. Applying

### 4.1 Sources

- New and live: a source row is created with the record's uuid, and its folder
  rules and pins. If it needs a password, its reference is `sync-<uuid>`.
- Changed: the row is updated. The connection is dropped only when what it is
  made with changed: the kind, address, account name, domain, login reference or
  method, or the trusted certificate. A new address also drops the cached
  listings, as an edit on this device does. A new name or order, other folders
  or pins and `check_on_open` leave the connection alone.

  Dropping the connection does not close files already open. A film playing at
  that moment goes on with the address and login it was opened with. It stops
  only if those no longer work: the player tries again with the same ones, then
  reports the failure, and Retry opens the film with the new settings. A removal
  is different: reading fails at once.
- Removed: the source manager's ordinary removal runs: scans stop, the
  connection closes, the local password is deleted. Progress stays. A removal
  that did not get done is done at the next fetch. A source that comes back
  after it is usable at once.

Screens are told as for a change made on this device: the library revision
moves and added or changed sources report their status. The app gets the ids of
added, changed and removed sources, and starts scanning new ones as it does
those the user adds, once they have their password.

### 4.2 Progress

The target is the file named by the record if this device has it, otherwise a
file of the title. Position, duration and last-played time are written there. An
unwatched record also clears the watched mark of the title's other files, and a
deleted record removes the progress of all of them. A record only overwrites
local progress that is older than it.

The state remembers which device it came from, until this device plays the file
itself. A single file's progress, folder listings and the continue watching row
carry that device's name and model.

A file being played is not disturbed. The player reads the saved position only
when it opens a file, so nothing received makes it pause or seek. A position
saved on pause is not written again until it moves, so closing a player that
was left paused does not pass an old position off as the newest.

The existing rule for resuming across versions still applies: when two files of
a title differ in length by more than a minute, the other one's position is not
used. A position in a file of several episodes is only useful in a file with
the same episodes; `watched` applies anywhere.

### 4.3 Progress that arrives before its file

This is normal on a new device. The record waits. New files are found when the
write connection is released, as search keys are computed, but only while
something is waiting; triggers on new matches and changed TMDB ids note files
the same way. One set-based statement then joins them to the waiting records,
by title key and by source and path, and keeps the latest per file. It never
replaces newer local progress.

### Matches changed and taken back

Changing what a file is matched as gives its progress, and a choice that moves
with it, another key. The records under the new key are written with the change,
at the times the rows already had. Taking the change back is not a choice made
or dropped: it puts the rows back with their old times, and puts back the
records the change wrote that were not sent yet. What already went out stays,
so a choice sent under the other title also comes back to this device.


## 5. Switches

Sources, progress (with tracks) and playback settings each have one, all on by
default. While one is off, its records are neither sent nor applied, but
received ones are stored and local changes stay queued. Turning it on applies
and sends at once. Device records always sync. Progress still matches by title
while sources are off.

## 6. Resetting what the store knows

Used after an account change, after turning sync off, and after deleting the
data from the store. Local content is not touched.

The core drops server tags, returns to *joining*, drops records it only
received (waiting progress, unknown kinds), keeps deletions, and queues
everything local again. The app must discard its saved sync engine state at the
same time, so that it fetches from the start. When the store's copy is deleted,
the app also turns sync off on every device.

Whether passwords sync is a switch of the app's alone; the core does not know
of it.

## 7. Passwords

Records hold no passwords. The core gives the app, for each synced source, its
id, uuid and credential reference, and says when a password is needed (a
reference that the secret store has nothing for). It announces changes to that
list, including a password changed on this device, which gets a new reference.

Two rules for the app's keychain code:

- Synced passwords must be separate items from the ones the secret store
  lists. The core deletes unreferenced secrets; deleting a synced item would
  delete it everywhere.
- Deleting a local reference (source removal does) must not delete the synced
  item.

## 8. The app's side

Interface: `core.sync()`.

Sending:

1. `on_pending_changes` arrives (or at launch). Call `pending_record_names`.
2. For each name the engine is ready to send, call `record`.
3. Saved: `sent`, returning the record's `revision`, so that a change made
   meanwhile stays queued. Refused because the store has another copy:
   `rejected` with that copy; if the local one still wins it stays queued with
   the new tag. No longer on the store: `missing_on_server`.

Receiving: `received` with batches of at most 400. Then, once the first fetch
is done, `fetch_completed`. The returned outcome lists the ids of the sources
added, changed, removed and needing a password, and counts progress applied and
waiting.

Notification: `on_pending_changes` is sent at once, except while playing, when
progress alone is announced at most once a minute. Pause, closing the file and
reaching the end announce it at once. `flush` does the same, for an app going
to the background. Setting a listener announces once, whether or not anything
waits. Until a listener is set nothing is watched.

The rest of the interface: `set_device`, `switches` / `set_switches`,
`reset_server_state`, `summary`, `source_credentials`, `set_setting` /
`settings`, `expired_deletions` / `forget_records`. The listener also reports
settings changed elsewhere and changes to the credential list.
