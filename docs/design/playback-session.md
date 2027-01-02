# Playback session

How one file or a queue of files is opened, played, and saved. A pure core
(`crates/velox-session/src/core/`) makes the decisions; the shell around it
(`src/shell/`) carries them out behind the public API of `PlayerSession`
(`session.rs`). This document is the contract between them.

## 1. Idea

All decisions live in one pure state machine, `SessionCore`. It has no threads,
locks, I/O, or clock:

```rust
fn handle(&mut self, now_ms: u64, input: Input<R>) -> Vec<Effect<R>>
fn command(&mut self, now_ms: u64, command: Command<R>) -> Result<Vec<Effect<R>>, CommandError>
fn state(&self) -> PlayerState
```

`command` validates first. An error means nothing changed. `R` is an opaque,
cheaply cloned handle to whatever resolves a media item (`Arc<dyn MediaResolver>`
in production). `now_ms` is a monotonic clock.

The shell turns the outside world into inputs and carries out effects. It decides
nothing. If the shell needs an `if` about playback, that `if` belongs in the core.

Terms:

- **Attempt**: one try at opening one file, with an id that is never reused. A
  reload, a retry, and opening the same item twice are all new attempts.
- **Content**: resolved media with everything chosen for it (tracks, delays,
  subtitles). A reload moves the content to the next attempt; opening anything
  else retires it.
- **Wanted and sent**: pause, speed, mute, and video each store what the user
  wants and what was last sent to the player. After every input the difference is
  sent. The volume is always `user volume × fade factor`, computed in one place.

| File | Contents |
| --- | --- |
| `types.rs` | Inputs, effects, ids |
| `mod.rs` | `SessionCore`, `handle`, `settle` (runs after every input) |
| `commands.rs` | Validation and user or platform commands |
| `attempt.rs` | Attempts from resolving to load, resource ownership |
| `player.rs` | Player commands, replies, signals, seeks |
| `waiting.rs` | When waiting for data shows, and when a lost source ends the attempt |
| `end.rs` | End of file, next item, early resolving |
| `progress.rs`, `sleep.rs`, `view.rs` | Saving, timer and fade, published state |
| `subtitles.rs`, `subtitle_rules.rs` | Subtitle work; ranking and limits (pure) |
| `order.rs` | Queue order (pure) |
| `props.rs`, `bridge.rs` | Property parsing; commands to native calls |


## 2. Inputs

| Input | When the shell sends it |
| --- | --- |
| `Command` | A public function was called, or a platform event: `Foreground`, `Background`, `NetworkChanged` |
| `PlayerReply{id, result}` | A player command finished. **Exactly one per command, in order, before the next command runs** |
| `Player(signal)` | The player's event thread: `Event`, `Prop` (parsed with `Prop::parse`), or `Fence` |
| `JobDone{job, result}` | Background work finished. **Exactly one per job, also when cancelled or panicked** |
| `ProgressSaved{file_id, seq, ok}` | The store answered |
| `SourceHealth{registration, health}` | A registered source changed health |
| `ProxyRebound` | The proxy listens on a new port |
| `Timer` | The time from `SetTimer` was reached. Early or late is fine |

## 3. Effects

| Effect | Meaning | Order |
| --- | --- | --- |
| `Player{id, command}` | Run on the player thread | Strictly in order |
| `Start{job, work}` | Run in the background | Parallel |
| `Cancel(job)` | Stop early if possible; still send `JobDone` | Any |
| `Save{seq, sample}` | Write progress | Per file in order; may skip positions, never a completed record |
| `SetTimer(at)` | Replaces the only timer | In order |
| `Publish`, `PublishPosition` | Tell listeners | In order, outside the lock |
| `Release(resource)` | Let go of it, exactly once | After effects before it |
| `RetrySource(registration)` | Skip the backoff, then announce the health again | Any |
| `HoldSubtitles(held)` | Make network subtitle reads wait, or let them go on | Any |
| `Discard(handles)` | Drop `R` handles outside the lock | Any |
| `Reply{request, result}` | Answer a waiting caller | Any |
| `Closed` | Everything is done. Last effect ever | Last |

Player commands become native calls with `PlayerCommand::bridge_calls()`.

Background work:

| Work | Result | Must |
| --- | --- | --- |
| `Resolve{source}` | `Resolved{media, filename, companions}` | Create the `MediaId` |
| `Prepare{media, registration, resume}` | `Prepared{url, route, resume}` | Register the source, or reuse `registration` with a fresh URL; or duplicate a descriptor **on every call**; read the saved position of `resume` (`None` if completed) |
| `CheckEnd{registration}` | `End{healthy, delivered_to_end}` | Ask the proxy at this moment |
| `MeasureFile{media}` | `Measured(length)` | Read how long a local file is now; the player keeps reporting the length it had when opened |
| `ProbeProxy` | `Probed{rebound}` | Check the listener, bind again if dead |
| `ScanLocalSubtitles`, `ListCompanions`, `DownloadCompanion`, `PrepareSubtitle` | `Scanned`, `Listed`, `Subtitle` | Protect the file(s) from cache pruning until `Release` |

A job takes hold of what it needs when it starts. Media or a registration may be
released while a cancelled job still runs; that job must finish normally and must
not register the source again.

## 4. Phases of an attempt

```
Resolving → Preparing → Loading → Loaded → Ended
     └──────────┴─────────┴→ OpenFailed / PlayFailed
```

| Phase | Input | Next |
| --- | --- | --- |
| none | `Open`, `OpenQueue`, `Jump`, `Next`, `Previous` | `Resolving` (`Preparing` if resolved early) |
| `Resolving` | `Resolved` | `Preparing` |
| `Preparing` | `Prepared` | `Loading`, or `Preparing` again if the proxy moved meanwhile |
| `Resolving`, `Preparing` | `Failed`, `Cancelled` | `OpenFailed`; the media is released |
| `Loading` | reply with an error | `OpenFailed`; the previous file is stopped |
| `Loading` | `FileLoaded` of our entry | `Loaded`; settings are sent again, everything is queried once |
| `Loading` | `EndFile` of our entry | `PlayFailed` (a redirect waits for the next entry) |
| `Loaded` | end confirmed (section 5) | `Ended` |
| `Loaded` | end refuted, or `EndFile` with an error | `PlayFailed` at the last real position |
| `Loaded` | proxy moved | new attempt at the same position |
| `Ended` | seek, play, repeat | `Loaded`; a failed seek returns to `Ended` |
| `OpenFailed` | `Play`, `Retry` | new attempt, resolves with `resolve_again`, same requested start |
| `PlayFailed` | `Play`, `Retry` | from a network source: new attempt, resolves with `resolve_again`, at the last position. A local file: the same media at the last position; resolves again if the source changed |
| `Loading`, `Loaded` with the source failed | `Retry` | from a network source: as for `PlayFailed`. Otherwise `RetrySource` |
| any | `Stop`, `Close`, another open | none; saved, silenced, retired |

Shown status: `Resolving` and `Preparing` are `Opening` (`Loading` in a reload),
`Loading` is `Loading`, `Loaded` is `Playing`, `Paused`, or `Buffering`, the
failures are `Error`.

## 5. How the difficult parts work

**Which file does a signal belong to?** Signals carry no attempt. While any load
has no reply yet, signals are buffered. Afterwards they belong to the entry of the
last `StartFile`, and count only if that is the current attempt's entry. Property
changes count only from `FileLoaded` until the player closes the file, so the late
clearing of an old duration has no effect.

**Is this the end?** The player keeps the last frame open and reports
`eof-reached`; a broken connection looks the same. The core first *queries*
end-of-file and position, which is ordered with its own commands. For a proxied
source it then starts `CheckEnd`. The file has ended only if the source is healthy
now, the last byte was delivered, and the position is not far from a known
duration. The distance is not checked for a file of this device (a path, a
`file:` URL or a descriptor): no network can cut it short, and a header may claim
more than the file holds. For a local file what counts is how much of it was
read, against its length now (`MeasureFile`); a file that got shorter since it was
opened was cut off, wherever the player is in what is left. Everything else is an
interrupted playback. "Completed" is only ever
saved here. The store may still treat 90 percent as watched, because every sample
carries the duration of its own file or none.

The player announces `eof-reached` only when playback stops there. A file that
was paused, or had not started playing, gets no notification. So when a seek
(including the start position) settles within a second of the end and the query
says the end is not reached yet, the core asks again, five times 200 ms apart.

A finished file is shown at its full duration, because the last position the
player reported may be a little short of it. What is saved stays where the player
was.

**Waiting for data.** A buffering player shows `Buffering`, and so does a seek
that has not settled after 500 ms (`SLOW_SEEK_MS`); a quick one does not flash.
The player is *starved* while it loads a file, or while it is loaded, not paused,
and buffering or in a slow seek. Once the source has reported a failure and has
not been healthy since, 2 seconds (`GIVE_UP_MS`) of being starved without the
position or the buffer moving end the attempt in `PlayFailed`, with the reason the
source gave. A later try at another read does not take that verdict back; only a
healthy source does. A paused file waits until playback is wanted again. Loading
is covered because the player would go on connecting for minutes, and the failed
attempt stops it. The player's own reconnecting stays on: it is what reaches the
local proxy again after the system has cut the connections, for example while the
app was in the background.

**When is a seek done?** The target is shown at once. The seek is done when the
player reported `Seek` and then `PlaybackRestart`, and a query says it is not
seeking. If nothing arrives for a second, the core asks. The start position is
handled as a seek too, so no position is saved before playback really started.

**Pausing while opening.** `pause` is a file option of the load and overrides what
was written before the file started. After `FileLoaded` the wanted value is sent
again if it was touched. Playing on is not sent before `FileLoaded`: if the load
failed, the old file would be heard.

**Who closes a descriptor?** The player owns it once the entry starts. A load that
is replaced or stopped earlier never starts. The core releases the descriptor when
the load fails, when a later entry starts, or when a *fence* comes back. A fence
writes `user-data/velox-fence` right after the replacing command. If a replaced
entry ever started, its `StartFile` is delivered before that fence; if the fence
arrives without it, the entry will never start. `EndFile` from the stop or
replacement is asynchronous and may arrive later; the core does not depend on it.

**Other resources.** Media, registrations, and subtitles of a retired attempt are
released after the player finished the load or stop that replaces the file.

**Queue edits** change only the order. The current item is the attempt's item;
if it is no longer in the queue, no current key is shown. When it ends, the
nearest later surviving item follows; if only earlier items survive, it ends
like the last item of the queue (wrapping in `RepeatAll`). If the whole queue
was replaced with no surviving old items, the first new item follows. A removed
item keeps its neighbours when the mode changes afterwards. Shuffle plays the
unplayed items that remain, and `Previous` in shuffle never stays on the current
item.

**The end state** (`finished`, `close_requested`) is cleared whenever the end is
left. End handling runs again after a replay. Emptying the queue does not take
back a pending close request: the state still carries it.

**Next item early.** With at most 60 seconds left the next item is resolved. The
result is used if that item is opened, and released if the order changes.

**Subtitles.** After the first full query, at most one listing or download runs,
and while playing only with 5 seconds buffered. Files are added in one place, user
files first. The user's choice ends automatic selection. A reload adds the same
files again and restores the choice; it does not scan or list again.

**Saving.** Every 10 seconds while playing, on pause, after a seek, on failure, at
the end, and when leaving. A seek that settles is saved whether paused or not.
Samples the store refused are kept in memory, are used for resuming, and are
written again, in order and before anything newer, on `Background`, `Flush`, and
`Close`. `Flush` is answered when a sample of each file it waits for was really
written or refused.

**A start position that fails or is refused.** If the player refuses a seek while
the start position is not confirmed, the core goes back to waiting for the start
position. A position the user dragged to during the start counts as their seek.

**Where to pick up.** One rule serves retries and reloads
(`Attempt::resume_rule`): the position the user asked for, else the last real
position, else the requested start. A retry therefore starts where the user
dragged to, even if nothing there was ever shown, while the saved progress stays
at what was really seen.

**Retrying a network file** connects again, because the connection or the
password it was opened with may be out of date. `MediaResolver::resolve_again`
does that with the password saved now, so a retry after the user updated it
works. It makes one attempt: while the source is still down or the password is
still wrong, the status is `Error` again at once, `open_error.category` says why
(`Unauthorized` for a password), and another retry can follow. A second retry
while the first is under way does nothing; `stop`, `close` and another open end
it. A retry keeps the list and its order, the queue mode, the sleep timer, what
happens after playback, the chosen audio track and subtitles, both delays and
the speed. It goes back to the last position, or to where the user last asked to
be. Seeking is refused while the status is `Error`, as before. A retry of a local
file is unchanged.

**Seeking while the player cannot.** After the player closed the file at its end,
or while a reload is on its way, a seek loads the media again from the target
(resolving again if the source changed). `open_id` and the pause wish stay.

**Automatic starts.** An automatic replay or advance comes at least 1 second after
the previous automatic start. A replay also waits 0.3 seconds, because the last
sound is still playing when the end is reported. Meanwhile the status is
`Playing` (or `Paused`), and end handling runs again when the time is up, so
later changes of the queue or modes count. Seek, play, stop, and another open
call it off.

**A retry after a failed reload** keeps the chosen tracks, both subtitles, the
delays, and added subtitles. Tracks are used by number if the media is the same
(no source change, same duration within a second, same embedded tracks);
otherwise they are matched by language, falling back to automatic choice, and
found subtitles are looked for again.

**Subtitle choices are numbered.** A user add or download selects its file only
if no later choice was made meanwhile; otherwise it is only listed. Failed
downloads and listings are tried again after a retry, a reload, or a healthy
source, and are selected only if the user has not chosen.

**Ranges.** Non-finite numbers are refused. Audio delay is held to ±60 seconds,
subtitle delay to ±1 hour, speed and volume to their limits.

## 6. Invariants

The model test checks these after every step:

1. A file is audible only if it belongs to the current attempt and the user has
   not paused. Otherwise something that silences it is already on its way.
2. A saved position is one the file really had or the user asked for. A saved
   duration belongs to the same file. Completed means the last frame was shown
   and all data was delivered.
3. `Opening`, `Loading`, `Buffering`, and a pending seek always have outstanding
   work. When all work is finished none of them remains.
4. Every resource is released once, or taken by the player once, and is never used
   after its release.
5. Without a fade the player gets exactly the user's volume.
6. The last published state equals `state()`.
7. `finished` is only true at the end with no next item.
8. The current queue key is the item being opened or played, unless removed.
9. A refused command changes nothing. A queue edit never opens anything.
10. Every request is answered once. After `Close` everything is released, the last
    position is stored, and nothing is emitted after `Closed`.

## 7. Shell rules

**Lock.** One mutex guards the core. Under it: `handle` or `command`, then append
all effects to their channels, then unlock. Never call the player, a listener, a
resolver, the store, or a destructor of `R` under the lock. Parse properties
before taking it.

**Threads.**

| Thread | Does |
| --- | --- |
| Player thread (one) | Takes `Player` effects in order, runs `bridge_calls`, sends `PlayerReply` before taking the next |
| Player event thread (from the bridge) | Parses, sends `Player` inputs in arrival order. Nothing else |
| Notifier (one) | Calls listeners for `Publish` and `PublishPosition` |
| Store writer (one) | `Save`; a newer position replaces a waiting one of the same file, a completed record is still written first; answers the newest `seq` |
| Workers (bounded pool) | `Start`, `Release`, `RetrySource`, `Discard` |
| Timer | `SetTimer`. May be the wait timeout of another thread |

`Release` may run on any thread, but only after earlier effects were *queued*. The
core already waits for player replies before it releases anything the player uses.
Do not let releases fill the worker pool: a slow release must not delay `Prepare`.

**Descriptors** handed in are checked (`fd >= 0` and `F_GETFD`) before they are
taken over. A bad number is `InvalidArgument` and is never closed.

**Public functions** call `command`, queue the effects, and return. They never wait
for the network or the player. `state()` locks and derives. Position getters may
use the last `PublishPosition`. Only these wait:

- `flush`: sends `Flush(request)`, waits for its `Reply`, at most 2 seconds.
- `shutdown`: section 8.
- `add_subtitle` and `download_companion_subtitle`, if their API keeps returning a
  result: wait for the `Reply`. Never call them from a listener.
- `get_property_string`: a direct blocking read, outside the core.

**Listeners** run on the notifier without any lock, so they may call every public
function, including `stop` and `close`. `close` from a listener must not wait for
the notifier.

**Proxy.** The registry has to provide, per registration:

- whether the source is healthy and whether the last byte of the file was sent to
  the player since the last seek, in one consistent read (`CheckEnd`);
- a health subscription, created in `Prepare` together with the registration and
  ended by its release. One per registration, never one per retry;
- after `RetrySource`, one health notification even if nothing changed.

`NetworkChanged` must keep the behaviour of the old `on_network_changed`: the
registry is told as before, and the core sends `RetrySource` for its own source.

**Player.** Before creating the core apply `config.to_mpv_options()`. Observe the
properties in `QueryKind::Full` except `seeking`, plus `user-data/velox-fence`.
A missing property in a query is left out of the reply; the query itself does not
fail. Do not merge or reorder commands.

**Cache.** An index/bitmap subtitle pair is one `FileId`. Protect and release both
files together.

## 8. Closing

1. `command(Close)`. From now on every other command is refused. The core saves,
   cancels jobs, stops the player, and writes refused samples again. The shell
   waits at most 1 second for a listener callback that is running; after that it
   goes on, that thread ends when the callback returns, and no new callback is
   made. A callback must not wait synchronously for the main thread.
2. Keep running all threads as usual. Results still come in as inputs.
3. Wait for `Closed`, at most 5 seconds. It comes when all jobs, player commands,
   and saves were answered and every resource is released.
4. Stop the threads. Destroy the player **last among the users of its resources**.
   After a timeout the shell closes the descriptors it never passed to a load.
   One that was passed may belong to the player already, even without its
   `StartFile`, so it is left open: a leak, never a double close.
5. Dropping the last public handle does the same on a background thread.

If the player reports `Shutdown` by itself, the core drops the attempt and releases
everything.

## 9. Tests for the shell

The shell has its own tests with a fake bridge: order of commands, a reply before
the next command, one `JobDone` per job including panics, `Closed` after a
hanging job is given up, and:

| Defect | Test |
| --- | --- |
| Threads pile up on retry | Retry a stalled source 50 times. The thread count of the process and the number of health subscriptions stay the same |
| Pruning removes half of a subtitle pair | Fill the cache beyond its limit while a pair is active. Both files remain. After `Release` both may go |
| A listener that calls `stop` deadlocks | Call `stop`, `retry`, and `close` from every listener callback, also while opening and when the sleep timer fires, each with a 2 second limit |
| Waiting on the caller | With a resolver that blocks for 10 seconds, every public function except `flush` and `close` returns within 50 ms |
| Late writes | After `close` returned, the store, the player, and listeners see nothing more |
| Descriptor leaks | 200 random next/stop with descriptor sources; the number of open descriptors returns to its start |

## 10. Behaviour that differs from the old session

- Opens return before anything is resolved, probed, or loaded. Their failures and
  cancellation show in the state, never in the return value.
- `volume` in the state stays the user's volume during a fade.
- Nothing the player reported about one file carries over to the next load.
- Pause, volume, mute, speed, and delay values the player reports on its own are
  ignored. They are the user's; the player only echoes them.
- Public functions do not report player failures. A refused speed, mute, or track
  goes back in the state; a refused option is logged and sent with the next update.
- `play` after a failure retries. `retry` at the end plays from the start.
- Retrying a file from a network source opens it from the source again, under a
  new media handle and URL, instead of reusing the old ones.
- The speed becomes 1x with every explicit open, and stays within a queue.
- An unknown duration never counts as nearly watched.
- An end reported before the file was loaded is an error.
- The player closing the file on its own is an error, not idle.
- `add_subtitle` during a reload succeeds instead of being cancelled.
- Player commands run one at a time on one thread. A slow one, such as adding a
  large subtitle file, delays the next load instead of being overtaken by it.
- A reload does not scan or list subtitles again.
- A reload restores a file's tracks and delays through the options of `loadfile`,
  not by writing properties after it.
- The proxy moving while a file loads reloads it, not only while it plays.
- A bitmap subtitle in a folder like `Subs` finds its index file regardless of case.

## 11. Old functions

| Old | New |
| --- | --- |
| `open_local`, `open_url`, `open_fd`, `open_source`, `open_with_resolver[_async]` | `Command::Open` with an `OpenTarget`; all are asynchronous |
| `open_queue`, `next`, `previous`, `jump`, `replace_queue`, `move_item` | commands of the same name; order in `order.rs` |
| `set_queue_mode`, `set_after_playback`, `set_queue_after_playback`, `set_shuffle_seed`, `set_random_seed` | `SetQueueMode`, `SetAfterPlayback`, `SetShuffleSeed` |
| `play`, `pause`, `toggle_play_pause`, `retry`, `stop`, `close` | `commands.rs` |
| `seek_to`, `seek_relative`, `seek_to_chapter` | `player.rs` `seek` |
| `set_speed`, `set_volume`, `set_muted`, `set_video_enabled` | wanted values, `sync_player` |
| track and delay setters | `commands.rs`, `subtitles.rs` `select_subtitle` |
| `set_sleep_timer`, `refresh_sleep_timer`, ticker thread | `sleep.rs`, the single timer |
| `add_subtitle`, `download_companion_subtitle`, `skipped_companion_subtitles` | `AddSubtitle`, `DownloadCompanion`, `skipped_subtitles()` |
| `on_event`, `on_property_changed`, `controller.rs` derivation, `RawPlayerState` | `player.rs`, `props.rs`, `view.rs` |
| `on_foreground`, `on_background`, `on_network_changed` | platform commands |
| `reload_*` | `attempt.rs` `reload` (same media), `reopen` (resolve again) |
| generation counters, `cancel_active_open`, probe tokens | attempt and job ids |
| progress writer | `progress.rs`; the writer thread stays in the shell |
| `reload_audio_output`, `update_config`, `flush` | `ReloadAudioOutput`, `UpdateConfig`, `Flush` |
| `get_property_string` | stays in the shell |

## 12. Where behaviour is tested

| Where | What |
| --- | --- |
| `src/core/tests/` | Decisions: random histories against a fake world (section 13), hand-written input sequences (`fixes.rs` has one per rule of waiting, retrying, the queue, and the end), and the cost of queue operations |
| `src/tests/` | The public API over the shell, with a fake bridge and fake sources |
| `tests/real_mpv.rs`, `tests/real_fence.rs` | A real player: the session end to end, and the fence rule the core relies on |
| `src/tests/real_reconnect.rs` | A real player: cut connections and a proxy on a new port go unnoticed |
| `tests/user/` | A real player and a server that can stop, stall, and refuse: what a viewer sees, and how long an error takes |
| `tests/user_queue.rs` | Queue use as a viewer does it, without a player |
| `velox-player` `src/tests.rs` | Parsing of what the player reports |

## 13. Model tests

`core/tests/` runs random histories against a fake player and a fake world and
checks section 6 after every step. The fake player copies the habits that caused
defects: signals before the load reply, properties read late and merged, an old
file that lingers, refused commands, a cut connection that looks like the end.

```
cargo test -p velox-session --lib core::                       # 500 histories
cargo test --release -p velox-session --lib long_run -- --ignored --nocapture
VELOX_MODEL_SEED=7 VELOX_MODEL_RUNS=1 …                        # repeat one seed
```

A failure prints the seed, the shortest history that fails the same way, and the
log. When real use shows a new habit of the player, add it to `tests/player.rs`
first and see the test fail.

## 14. Playing a list

For users of the FFI. `play_target` opens a movie, an episode or a file and
builds the list around it.

| Target | The list |
| --- | --- |
| Movie | Its parts in order, then the other movies and videos in its folder |
| Episode | Every episode of the show that has a file, across seasons. A special lists the specials only |
| File | The videos of its folder, in name order |

A movie or an episode list is complete when the call returns. A file list starts
with that file alone and grows once the folder has been read; if the folder
cannot be read it stays as it is. A movie nobody has started, opened without a
`file_id`, starts at its first part.

**What plays by itself.** `plays_on_its_own` on each queue item says whether
the list moves on to it without the user picking it. Picking, `next` and
`previous` reach every item, except that shuffle skips `Never`.

| Value | Which items | In order and repeat off | Repeat all, shuffle |
| --- | --- | --- | --- |
| `Always` | A movie's parts, episodes, the videos of a folder list | Played | Played |
| `WhenRepeatingOrShuffling` | Other movies and videos in a movie's folder, after its parts | Stops before them | Played |
| `Never` | Trailers, featurettes, samples and other extras | Stops before them | Skipped |

So when the last part ends in order, `finished` is true although `has_next`
still is. A video beside a movie counts as an extra by its name; anything else
may be another movie. The queue mode, `set_after_playback` and the sleep timer
change what happens at the end of an item.

**Which file an item plays** is decided when it is loaded, not when the list is
built. The started item plays `file_id`, or without one the usual choice. A later item takes
the version closest to the started one among the sources that are online: same
source, folder and resolution; then same source and resolution; then same source;
otherwise the usual choice. `start_at` applies to the started item only; later
items resume where they were left, whichever version that was.

**Reading the list.** The state carries `queue`: the current key, the index, the
total and `revision`. Call `queue_contents` when `revision` changes, and again
when showing the list, because watch marks, resume positions, availability and
the file each item would play are worked out at the call. The current key and the
contents are read separately, so a key may briefly be missing. A sleep timer
counting down sends no states; ask `refresh_sleep_remaining`.

**Saving after a seek.** The target is saved once playback gets 100 ms past it,
or 500 ms pass without an end showing up, since a broken source can look like
one. Leaving (stop, another open, background) saves it at once.

## 15. Picture, sound, subtitle style, steps, and the A-B loop

For whoever builds the player page. Each settings call takes the whole group;
the core sends only what changed. The current values are in the player state
(`picture`, `sound`, `subtitle_style`, `loop_start_ms`, `loop_end_ms`), so
draw the panels from the state. Values out of range are refused and nothing
changes. Settings last as long as the session, over file changes, retries, and
reloads. They are not saved: the app stores them and sets them again for a new
session. `default_picture_settings`, `default_sound_settings`,
`default_subtitle_style`, and `equalizer_band_hz` give the starting values.

| Call | What it controls |
|---|---|
| `set_picture` | fit / fill / stretch, aspect, rotation on top of the file's own, brightness, contrast, saturation, gamma, hue (-50 to 50), HDR passthrough, deinterlace, hardware decoding |
| `set_sound` | boost 100-200 %, night mode, ten equalizer bands (-12 to 12 dB) |
| `set_subtitle_style` | font, size 60-180 %, lift 0-100, colour, outline 0-6, background |
| `set_subtitle_placement` | the picture at the top, text subtitles below it, an extra size of 50-400 %, and a least lift of 0-100 |
| `step_frame_forward` / `backward` | one frame; pauses first |
| `next_subtitle_line` / `previous_subtitle_line` | jumps between lines; does nothing without a subtitle |
| `set_loop_start` / `set_loop_end` / `clear_loop` | loops once both ends are set; cleared with the file, kept over a retry |
| `playback_details` | codec, size, bit rate, HDR type, whether the screen gets HDR, decoder, dropped frames, file size, and the quality badges of the picture and the current audio track; read it once a second; what the player does not report is empty |

`video.hdr` is the format of the file. `video.output_is_hdr` is what is handed
to the screen now: true for PQ or HLG, false for anything else (tone mapped or an
SDR file), empty before the first frame is drawn and with software drawing. It
does not say whether the screen can show HDR; the app asks the system. The player
announces a new picture setup before the output format may be settled, so poll
`playback_details` rather than wait for a change notice, and not on the main
thread.

`hdr_passthrough` and `hardware_decoding` are the same settings as in the
player config, so changing the config changes them too.

Sliders can call `set_sound` for every value they pass. The core sends at most
one round of changes each 100 ms, and changes gains by filter commands, without
rebuilding the filters. Turning a part on or off (first boost, night mode)
rebuilds them; the sound continues. The limiter sits at the end of the filters,
so use the boost, not a volume above 100, which is applied after it and can
clip.

Text subtitles always stay inside the picture, not in the black bars around it,
and their size follows the height of the picture. When the picture fills the
window and is cropped, they are placed and sized by the window instead.
With the black bars cut (below), text without styles of its own is sized up to
make up for the shorter picture.

`set_subtitle_placement` is for a layout with room below the picture, such as
an upright phone. With `below_picture` the picture sits at the top of the
window and text subtitles, SRT and ASS, may use the black bar below it; make
the window as tall as the picture plus one subtitle. ASS lines with their own
position (`\pos`, `\move`) stay on the picture, as do graphic subtitles and
the second subtitle. `scale_percent` multiplies the size the user chose; it
leaves graphic subtitles alone. `picture_on_top` keeps the picture at the top
of the window while `below_picture` is off, so a layout can bring the
subtitles back onto the picture without moving it. A filled window has no bar,
so filling decides. The setting changes at once, also while paused, without
loading the file again. `default_subtitle_placement` gives the starting value.

`min_lift` keeps subtitles clear of controls drawn over the picture: the
subtitles sit as high as the larger of it and the style's `lift`. It is a share
of the area text subtitles use, which is the picture, or the window when the
picture fills it or subtitles go below it.

Where something does not work:

- **ASS subtitles** keep their own font and colours; only size and lift apply.
- **Graphic subtitles** (PGS, VobSub) take size and lift, but not font,
  colour, outline, or background.
- **The second subtitle** is shown at the top. Plain text has the same font,
  colour and size as a first one: it follows `size_percent`, `scale_percent`
  and the cut. ASS and SSA keep their styles and effects, and are sized like a
  first one of that format; lines the file positions stay where it puts them,
  even over the first subtitle. With styles overridden they are drawn as plain
  text. The second subtitle lies over the top of the picture and covers that part of it, more so the larger
  the text: with an upright phone, where the picture is small, three lines can
  cover over a third of its height.
  Lift does not apply to it.
- **Passthrough output** ignores the sound settings.
- **Deinterlacing** is `auto` unless set: only frames marked as interlaced are
  filtered, and progressive video gets no filter.
- **Deinterlacing with hardware decoding** copies each frame back and filters
  it on the CPU. On macOS, interlaced H.264 and MPEG-2 are decoded in software
  anyway. Not measured on Android.
- **Next line in an embedded subtitle** reaches as far as the player has read:
  about 30 seconds, less for very high bit rates. External subtitle files have
  no such limit.
- **The A-B loop** turns back when playback runs into B. A seek past B by the
  user plays on. Setting B at or behind the current position jumps to A.

### Very large videos

A video with more pixels a second than the platform renders well is drawn with
cheap scalers and without peak detection. The limit is 4096×2160 at 60 fps on
iOS, tvOS, Android and HarmonyOS, and at 120 fps on macOS, Windows and Linux;
an unknown frame rate counts as 60.

- The core writes `file-local-options/*` once per load, when the full query has
  answered with the tracks. The player puts the values back when the file ends.
- A change to `hdr-compute-peak` made meanwhile waits for the next file, or the
  restore would undo it.
- **Limit:** the write lands around the first frame, sometimes after it. What
  the renderer has allocated by then stays, so memory does not go down. Writing
  before the first frame needs the `on_preloaded` hook of mpv.

### Cutting black bars

`crop_bars` (off by default) applies to every file. The bars are found by
the session, not by the player: `velox_preview::bars` looks at the pictures
of the seek bar frame grabber.

- A row or column is content when more than 0.5% of its pixels are brighter
  than 24 of 255. A picture with no content line, or whose content is under
  20% of its area, is not counted.
- Pictures from the first and last 3% of the file are left out altogether:
  openings and credits often fill a frame the film does not.
- A side is cut only when at least 3 counted pictures, and at least 40% of
  them, have the thinnest bar seen on that side (within 1 pixel), and the bar
  is at least 1.5% of the picture. When the thinnest bars of two opposite
  sides differ by 2 pixels or less, one agreed side speaks for the other, so
  a dark film is not cut on one side only. One full picture among those the
  result is first made from keeps the whole frame.
- A published result only gets smaller, and only when two pictures at least
  30 seconds apart both show content in the bar; it shrinks as far as both do.
  So subtitles burnt into a bar, and passages that fill the whole frame, are
  not cut away once two have been seen.
- 8 pictures are taken at 8% to 90% of the file, up to 24 when fewer than 5
  count, or when some side has a bar in every picture but too few agree on
  it. Pictures taken for the seek bar count too. With the seek bar pictures
  switched off, the grabber is opened for the search and closed after it.
  Network files wait for the buffer, except when the setting is turned on
  during playback.
- The player gets `video-crop` in source pixels, translated back from the
  file's own rotation. It is also a per-file load option, so it does not
  carry to the next file.
- The player sizes plain text (SRT and so on) by the height of the picture, so
  its scale is multiplied by the whole height over the height kept (the widths
  when the picture is turned on its side, by the file or by the user). Text
  stays the same size beside the people, below the picture too. A layout works
  out `scale_percent` from the height of the whole picture in every mode and
  leaves the cut to the session. The playback library lays ASS and SSA, also
  when overridden, out over the whole picture, so their scale is not
  multiplied. Picture subtitles are not scaled, nor is a filled window, whose
  text is sized by the window.
- This holds for `sub-scale` and `secondary-sub-scale`, each by the format of
  its own track. With styles overridden a second ASS or SSA subtitle is drawn
  as plain text, so it is multiplied too.
- Results from 5 or more counted pictures are kept per file (`file_bars`,
  dropped when the file changes) and cut from the first frame. Files outside
  the library are remembered for the session. A result found before the
  picture's size is known is kept again, with its rectangle, once it is.

`PlayerState.bars` is `Unknown`, `Finding`, `NotFound` or `Found` with the
part of each side that is black, standing as the file says. Audio-only,
unseekable, transcoded and unknown-length media are `NotFound`.

`video.display_width` and `display_height` are `video-out-params` `dw` and
`dh`: with pixel shape and cut, before rotation. `width` and `height` stay
the coded size.

Limits: an aspect override chosen by the user applies to the whole frame, so
with a cut the picture keeps the chosen shape; a file whose keyframes are too
sparse to give 3 different pictures is not cut; a result of a video under
about 32 seconds never shrinks.

ASS and SSA subtitles with a cut picture. The playback library (from
v0.42.0-velox.6) lays them out over the picture before the cut: lines placed by
`\pos` and drawings keep their place and size on the picture, and dialogue
stays inside the window. A player library without that patch, such as the one
the Linux tests use, draws positioned lines smaller and moved towards the
middle.

Two things still differ with a cut picture, measured on a Mac with the
playback library:

- Graphic subtitles (PGS, VobSub) shrink and move towards the middle when the
  bars above and below are cut: to about 74% for 2.39:1 in a 1920x1080 frame.
  With the bars at the sides cut they keep their place and size in a 16:9
  window.
- With the bars at the sides cut and the phone upright, the picture gets
  larger. SRT grows with it; ASS and SSA dialogue keeps the size it had before
  the cut.

### External audio files

`add_audio_file` and `add_audio_fd` work like external subtitles: the file is
selected, marked external, added again after a reload or retry, and let go
with the item. A file that cannot be opened or holds no audio returns an
error and leaves the sound as it was. Adding one writes no remembered track
choice.

## 16. Subtitles beside a video on a network source

For users of the FFI. A video from an SMB or WebDAV source gets the subtitle
files beside it as a local one does: the same names, languages, subfolders and
limits (`subtitles.rs`). Nothing has to be called for that. The video starts
first and the subtitles are added when they arrive; a subtitle the user has
chosen, or turned off, is left alone. The next item of a list does the same.

- The names come from the kept folder listing if it has the video, otherwise the
  folder is listed once. A subtitle added since the listing was kept is found
  only after the folder has been read again.
- A text file is read up to 10 MB (a local one up to 20 MB).
- A picture subtitle (PGS, VobSub) is fetched on its own only in a preferred
  language, or when the local rules would show it for want of anything better,
  and only up to 150 MB in all for one video.
- Reads wait while playback needs the source: while loading or buffering, just
  after a seek, and while little is buffered ahead.
- A source that fails or a broken file is passed over without an error.
- Closing, opening something else and removing the source stop the reads, and
  nothing is added afterwards.

**Offering the rest.** `companion_subtitles()` lists the files that were found
but are not among the tracks, each with `name`, `title`, `language`, `kind`
(`Text`, `Pgs`, `VobSub`), `size_bytes` and `reason`
(`LanguageNotPreferred`, `OverDownloadLimit`, `TooLarge`, `Failed`). It is empty
for a local file and until the folder has been listed, so read it when showing
the subtitle menu. `size_bytes` is `None` when the source does not tell.

`download_companion_subtitle(path)` fetches one and selects it. It blocks until
the track is shown, so call it off the main thread. Unlike the automatic reads it
returns the reason when it fails. While it runs, the entry's `downloaded_bytes`
is set; ask `companion_subtitles()` again to follow it.
`cancel_companion_download(path)` ends it, and the blocked call returns
`Cancelled`. Asking for another file cancels the one under way.

## 17. Remembered tracks

What the user picks for audio, subtitle or second subtitle is kept for the
whole show, movie or folder, and delays are kept per file.

**Scope.** An episode belongs to its show, every version and part of a movie to
the movie, and any other file to its folder (source and folder path). Extras are
not linked to a movie or show, so they go by folder. A file opened without a
source has no memory.

**When it is saved.** Only the three select commands save, at the moment they
are given; "subtitles off" is a choice too. Automatic selection, the restore of
a reload and the choices carried between items save nothing. The write happens
on its own thread and a failure is only logged. A delay set back to zero removes
its record. `forget_track_choices` drops the choices of what is playing and
leaves delays. With `remember_tracks` off nothing is read or saved, and what is
stored stays.

**How it is used.** The resolver gives the media a `TrackMemory`, read right
before the load. The load names the track numbers when the file is the one the
choice was made in, and otherwise the languages. Once the tracks are known each
candidate is scored (`core/track_match.rs`); the fields count in this order:

1. the very track of the very file,
2. language (no match at all when it differs, Simplified and Traditional
   included),
3. commentary, forced and hearing-impaired marks,
4. title,
5. external or embedded, and the tag in an external file's name,
6. codec family and channels,
7. place among its kind.

Tracks without a language match only by the same title or tag, or the same place
among the same number of tracks. Without a match the usual automatic selection
applies. A remembered external subtitle also goes first in the ranking of
subtitle files, within the usual download limits. When both subtitles come to
the same one, only the main one is shown. A reload keeps what is selected.

## Seek bar pictures

With a preview set, the session opens a decoder for the current media once its
first frame is out; a streaming file also waits for 10 seconds of buffer unless
the finger is already down. It reads the file through
`MediaResolver::resolve_beside`, which must not record anything or change which
file the item plays; a file descriptor is duplicated instead. The decoder is
released on item change, stop, close and on going to the background. After
returning, the same item opens one again only when asked.

Pictures are fetched ahead only while the player has 20 seconds buffered (or
the rest of the file), and stop below 15; local files ignore the buffer. They
are kept as JPEG under `<cache>/previews/<source>/<key>/`, 200 MB at most.

Under the finger the keyframe nearest to it is fetched first. The exact frame
follows, for network files too, once the finger has rested 130 ms or has moved
no more than 2 s of film in the last 150 ms, when the picture shown is more than
50 ms off. One place is tried once. A frame on its way is given up when the
finger needs another keyframe, already sees a picture as close, or lifts, and
after 2 s; that is no failure. The planner remembers how much film per second
the file decoded last and does not ask for a frame expected to take over 1.5 s.

When the finger lifts, the app starts playback at the picture's frame (seeking
to its time plus 1 ms) if that is within the least of 3 points of finger
movement, 5 s and a quarter of the distance dragged; otherwise it seeks to the
finger. A slip of 4 points in the last 120 ms after a rest of 250 ms is taken
back. The first and last places go by the finger. Only a picture that
playback starts at grows to fill the screen; any other fades where it is.

A transport stream has no index, and mpv's exact seek in one ends on the
keyframe after the target. Once a file reports the `mpegts` format the session
sets `hr-seek-demuxer-offset` to 2.5 s (each load sets it to 0 as a file
option, so mpv restores it). Keyframes further apart can still land late; the
bar then shows where the player says it is. A saved position is applied by the
load itself, before the format is known, and is as before.

Events carry the `open_id`. The items of one list share it, so the guarantee
is one of order: nothing of an item is delivered after the switch away from it.
Audio only, not seekable, unknown duration and server transcoding answer
`Unavailable`. Nothing marks media as transcoded yet.

The same grabber feeds the black bar search (section 15). Its pictures rank
below those a finger asks for and above those fetched ahead.

## Hiding subtitles for a while

`set_subtitles_hidden` turns `sub-visibility` and `secondary-sub-visibility`
off, for a seek bar drag or a notice that would cover them. The selected tracks
stay and nothing is saved. A load (change of item, reconnect) and a stop show
them again.
