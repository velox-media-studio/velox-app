//! Keeps playback state and a media server in step.
//!
//! Three copies are compared: the one here, the one last seen on the server and
//! the one the server has now. A change made here is marked by the database and
//! stays marked until the server has it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::runtime::Handle;
use tokio::sync::mpsc;
use velox_mediaserver::{
    ItemQuery, MediaKind, PlayMethod, PlaybackReport, QueryDetail, UserItemData,
};
use velox_model::library::SourceKind;
use velox_protocol::ProtocolError;
use velox_sources::media_server::{library_id, video_ids, MediaServerFileSystem};
use velox_sources::SourceManager;
use velox_storage::{
    ServerPlayed, ServerProgressRow, ServerStateWrite, StorageError, VeloxDatabase,
};

/// How often the server's lists are read without being asked.
const PULL_EVERY: Duration = Duration::from_secs(15 * 60);
const PAGE: u32 = 1000;
/// Positions this close are the same.
const SAME_POSITION_MS: u64 = 1000;
const REPORT_EVERY: Duration = Duration::from_secs(10);
/// A position this far from where playing would have taken it was sought to.
const JUMP_MS: u64 = 3000;
/// The last save of a playback follows its end closely; waited for so that it
/// is not taken for a newer change.
const SETTLE: Duration = Duration::from_millis(300);

/// Whether to read the server's lists after sending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pull {
    Never,
    /// At most once every 15 minutes.
    IfDue,
    Now,
}

#[derive(Debug, thiserror::Error)]
pub enum ProgressSyncError {
    #[error("the server could not be used")]
    Server(#[from] ProtocolError),
    #[error(transparent)]
    Storage(#[from] StorageError),
}

#[derive(Default)]
struct State {
    pulled: HashMap<u64, Instant>,
    /// Items playing here, which are left alone, with how many play each.
    playing: HashMap<(u64, String), u32>,
    locks: HashMap<u64, Arc<tokio::sync::Mutex<()>>>,
}

/// The progress sync of all media server sources.
pub struct ServerProgress {
    db: Arc<VeloxDatabase>,
    state: Mutex<State>,
}

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

const NOTHING: ServerPlayed = ServerPlayed {
    position_ms: 0,
    watched: false,
    last_played_at_epoch_sec: None,
};

fn same(a: ServerPlayed, b: ServerPlayed) -> bool {
    a.watched == b.watched && a.position_ms.abs_diff(b.position_ms) <= SAME_POSITION_MS
}

fn played_of(data: &UserItemData) -> ServerPlayed {
    ServerPlayed {
        position_ms: data.playback_position_ms,
        watched: data.played,
        last_played_at_epoch_sec: data.last_played_at_epoch_sec,
    }
}

/// The version played last, which speaks for the item.
fn latest(rows: &[ServerProgressRow]) -> Option<&ServerProgressRow> {
    rows.iter()
        .filter(|row| row.local.is_some())
        .max_by_key(|row| {
            let local = row.local.as_ref();
            (
                local.and_then(|l| l.last_played_at_epoch_sec),
                local.map(|l| l.updated_at_epoch_sec),
                std::cmp::Reverse(row.file_id),
            )
        })
}

fn local_of(rows: &[ServerProgressRow]) -> ServerPlayed {
    latest(rows)
        .and_then(|row| row.local)
        .map_or(NOTHING, |local| ServerPlayed {
            position_ms: local.position_ms,
            watched: local.watched,
            last_played_at_epoch_sec: Some(
                local
                    .last_played_at_epoch_sec
                    .unwrap_or(local.updated_at_epoch_sec),
            ),
        })
}

fn seen_of(rows: &[ServerProgressRow]) -> ServerPlayed {
    rows.iter().find_map(|row| row.seen).unwrap_or(NOTHING)
}

/// The version that takes the server's state: the one played last, else the
/// first.
fn target_of(rows: &[ServerProgressRow]) -> Option<u64> {
    latest(rows)
        .map(|row| row.file_id)
        .or_else(|| rows.iter().map(|row| row.file_id).min())
}

fn write_of(rows: &[ServerProgressRow], server: ServerPlayed, follow: bool) -> ServerStateWrite {
    ServerStateWrite {
        files: rows.iter().map(|row| (row.file_id, row.dirty)).collect(),
        server,
        apply_to: target_of(rows).filter(|_| follow),
    }
}

fn by_item(rows: Vec<ServerProgressRow>) -> BTreeMap<String, Vec<ServerProgressRow>> {
    let mut items: BTreeMap<String, Vec<ServerProgressRow>> = BTreeMap::new();
    for row in rows {
        if let Some((item, _)) = video_ids(&row.locator) {
            items.entry(item).or_default().push(row);
        }
    }
    items
}

/// Whether nothing else can be done with this server for now.
fn lost(error: &ProtocolError) -> bool {
    matches!(
        error,
        ProtocolError::Unreachable(_) | ProtocolError::Timeout(_) | ProtocolError::Unauthorized
    )
}

async fn item_state(
    server: &MediaServerFileSystem,
    item: &str,
) -> Result<ServerPlayed, ProtocolError> {
    let id = item.to_string();
    let found = server
        .request(move |server| {
            let id = id.clone();
            async move { server.get_item(&id).await }
        })
        .await?;
    Ok(played_of(&found.user_data))
}

impl ServerProgress {
    pub fn new(db: Arc<VeloxDatabase>) -> Arc<Self> {
        Arc::new(Self {
            db,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn on_database<T: Send + 'static>(
        &self,
        run: impl FnOnce(&VeloxDatabase) -> Result<T, StorageError> + Send + 'static,
    ) -> Result<T, StorageError> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || run(&db))
            .await
            .map_err(|_| StorageError::InvalidState("database task failed".into()))?
    }

    async fn write(&self, writes: Vec<ServerStateWrite>) -> Result<(), StorageError> {
        if writes.is_empty() {
            return Ok(());
        }
        self.on_database(move |db| db.write_server_states(&writes, now_epoch_sec()))
            .await
    }

    fn is_playing(&self, source_id: u64, item: &str) -> bool {
        self.state()
            .playing
            .contains_key(&(source_id, item.to_string()))
    }

    /// Sends what is unsent and, as `pull` says, reads what changed on the
    /// server. Does not connect when there is nothing to do.
    pub async fn sync_source(
        &self,
        manager: &SourceManager,
        source_id: u64,
        pull: Pull,
    ) -> Result<(), ProgressSyncError> {
        let lock = Arc::clone(self.state().locks.entry(source_id).or_default());
        let _only = lock.lock().await;
        let pull = match pull {
            Pull::Never => false,
            Pull::Now => true,
            Pull::IfDue => self
                .state()
                .pulled
                .get(&source_id)
                .is_none_or(|at| at.elapsed() >= PULL_EVERY),
        };
        let unsent = self
            .on_database(move |db| db.has_unsent_progress(source_id))
            .await?;
        if !unsent && !pull {
            return Ok(());
        }
        // Removed or not a server: nothing to do.
        let source = self.on_database(move |db| db.get_source(source_id)).await?;
        if !source.is_some_and(|s| matches!(s.kind, SourceKind::Jellyfin | SourceKind::Emby)) {
            return Ok(());
        }
        let Ok(Some(server)) = manager.media_server(source_id).await else {
            return Ok(());
        };
        if unsent {
            self.push(source_id, &server).await?;
        }
        if pull {
            self.pull(source_id, &server).await?;
            self.state().pulled.insert(source_id, Instant::now());
        }
        Ok(())
    }

    async fn push(
        &self,
        source_id: u64,
        server: &MediaServerFileSystem,
    ) -> Result<(), ProgressSyncError> {
        let rows = self
            .on_database(move |db| db.server_progress(source_id))
            .await?;
        for (item, rows) in by_item(rows) {
            if rows.iter().all(|row| row.dirty == 0) || self.is_playing(source_id, &item) {
                continue;
            }
            match self.push_item(server, &item, &rows).await {
                Ok(()) => {}
                Err(ProgressSyncError::Server(ProtocolError::NotFound(_))) => {
                    // The item is gone: there is nothing left to tell.
                    self.write(vec![write_of(&rows, seen_of(&rows), false)])
                        .await?;
                }
                Err(ProgressSyncError::Server(error)) if !lost(&error) => {
                    tracing::warn!(source_id, "progress of an item was not sent");
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    async fn push_item(
        &self,
        server: &MediaServerFileSystem,
        item: &str,
        rows: &[ServerProgressRow],
    ) -> Result<(), ProgressSyncError> {
        let now_there = item_state(server, item).await?;
        let here = local_of(rows);
        if same(here, now_there) {
            return Ok(self.write(vec![write_of(rows, now_there, false)]).await?);
        }
        let changed_here = rows
            .iter()
            .filter(|row| row.dirty > 0)
            .map(|row| row.changed_at_epoch_sec)
            .max()
            .unwrap_or(0);
        // Changed on both sides: the later one wins, and this one when the
        // server gives no time.
        let newer_there = !same(seen_of(rows), now_there)
            && now_there
                .last_played_at_epoch_sec
                .is_some_and(|at| at > changed_here);
        if newer_there {
            return Ok(self.write(vec![write_of(rows, now_there, true)]).await?);
        }
        let mut position_there = now_there.position_ms;
        if here.watched != now_there.watched {
            let id = item.to_string();
            let watched = here.watched;
            server
                .request(move |server| {
                    let id = id.clone();
                    async move { server.set_played(&id, watched).await }
                })
                .await?;
            // Both calls clear the position.
            position_there = 0;
        }
        if here.position_ms.abs_diff(position_there) > SAME_POSITION_MS {
            let id = item.to_string();
            server
                .request(move |server| {
                    let id = id.clone();
                    async move {
                        server
                            .set_user_data(
                                &id,
                                here.position_ms,
                                here.watched,
                                here.last_played_at_epoch_sec,
                            )
                            .await
                    }
                })
                .await?;
        }
        // The server may keep something else than it was sent; that is what it
        // has now, not a change to follow.
        let kept = item_state(server, item).await?;
        Ok(self.write(vec![write_of(rows, kept, false)]).await?)
    }

    /// The items of one library a filter matches, and whether the list is
    /// whole.
    async fn list(
        server: &MediaServerFileSystem,
        library: &str,
        watched: bool,
        into: &mut HashMap<String, ServerPlayed>,
    ) -> Result<bool, ProtocolError> {
        let mut start = 0u32;
        let mut ids = HashSet::new();
        loop {
            let query = ItemQuery {
                parent_id: Some(library.to_string()),
                start_index: start,
                limit: Some(PAGE),
                kinds: vec![MediaKind::Movie, MediaKind::Episode],
                watched: watched.then_some(true),
                resumable: !watched,
                detail: QueryDetail::UserData,
                ..ItemQuery::default()
            };
            let page = server
                .request(move |server| {
                    let query = query.clone();
                    async move { server.list_items(&query).await }
                })
                .await?;
            let count = page.items.len() as u32 + page.skipped;
            for item in page.items {
                ids.insert(item.id.clone());
                into.insert(item.id, played_of(&item.user_data));
            }
            start += count;
            let total = page.total.unwrap_or(0);
            if count == 0 || start >= total {
                return Ok(page.total.is_some() && ids.len() as u32 == total);
            }
        }
    }

    async fn pull(
        &self,
        source_id: u64,
        server: &MediaServerFileSystem,
    ) -> Result<(), ProgressSyncError> {
        let rows = self
            .on_database(move |db| db.server_progress(source_id))
            .await?;
        if rows.is_empty() {
            return Ok(());
        }
        let there: HashSet<String> = server
            .request(|server| async move { server.list_libraries().await })
            .await?
            .libraries
            .into_iter()
            .map(|library| library.id)
            .collect();
        let imported: HashSet<String> = rows
            .iter()
            .map(|row| library_id(&row.locator))
            .filter(|id| there.contains(id))
            .collect();
        let mut listed = HashMap::new();
        let mut whole = HashSet::new();
        for library in &imported {
            let watched = Self::list(server, library, true, &mut listed).await?;
            let resumable = Self::list(server, library, false, &mut listed).await?;
            if watched && resumable {
                whole.insert(library.clone());
            }
        }
        // Read again: playing and marking went on while listing.
        let rows = self
            .on_database(move |db| db.server_progress(source_id))
            .await?;
        let mut writes = Vec::new();
        for (item, rows) in by_item(rows) {
            if rows.iter().any(|row| row.dirty > 0)
                || rows.iter().all(|row| row.missing)
                || self.is_playing(source_id, &item)
            {
                continue;
            }
            let seen = seen_of(&rows);
            let now_there = match listed.get(&item) {
                Some(state) => *state,
                // In neither list: cleared on the server.
                None if rows.iter().any(|r| whole.contains(&library_id(&r.locator))) => NOTHING,
                None => continue,
            };
            if !same(seen, now_there) {
                let follow = !same(local_of(&rows), now_there);
                writes.push(write_of(&rows, now_there, follow));
            }
        }
        Ok(self.write(writes).await?)
    }

    /// Reports one playback of a file to its server, if it is a server's. Dropping
    /// the reporter ends the playback.
    pub fn report(
        self: &Arc<Self>,
        handle: &Handle,
        manager: Arc<SourceManager>,
        source_id: u64,
        file_id: u64,
    ) -> PlaybackReporter {
        let (sender, events) = mpsc::unbounded_channel();
        handle.spawn(Arc::clone(self).reporting(manager, source_id, file_id, events));
        PlaybackReporter {
            events: sender,
            last: None,
            sent: Instant::now(),
        }
    }

    async fn reporting(
        self: Arc<Self>,
        manager: Arc<SourceManager>,
        source_id: u64,
        file_id: u64,
        mut events: mpsc::UnboundedReceiver<Event>,
    ) {
        let Ok(source) = self.on_database(move |db| db.get_source(source_id)).await else {
            return;
        };
        if !source.is_some_and(|s| matches!(s.kind, SourceKind::Jellyfin | SourceKind::Emby)) {
            return;
        }
        let Ok(rows) = self
            .on_database(move |db| db.server_progress(source_id))
            .await
        else {
            return;
        };
        let Some((item, version)) = rows
            .iter()
            .find(|row| row.file_id == file_id)
            .and_then(|row| video_ids(&row.locator))
        else {
            return;
        };
        let key = (source_id, item.clone());
        *self.state().playing.entry(key.clone()).or_insert(0) += 1;
        let session = format!("velox-{file_id}-{}", now_epoch_sec());
        let mut server = None;
        let mut stopped = false;
        while let Some(event) = events.recv().await {
            if server.is_none() {
                server = manager.media_server(source_id).await.ok().flatten();
            }
            let Some(server) = server.as_ref() else {
                continue;
            };
            let report = PlaybackReport {
                item_id: item.clone(),
                media_source_id: Some(version.clone()),
                play_session_id: Some(session.clone()),
                position_ms: event.position_ms,
                is_paused: event.paused,
                play_method: PlayMethod::DirectPlay,
                audio_stream_index: None,
                subtitle_stream_index: None,
            };
            let kind = event.kind;
            let sent = server
                .request(move |server| {
                    let report = report.clone();
                    async move {
                        match kind {
                            Kind::Start => server.report_playback_start(&report).await,
                            Kind::Progress => server.report_playback_progress(&report).await,
                            Kind::Stop => server.report_playback_stopped(&report).await,
                        }
                    }
                })
                .await;
            if sent.is_err() {
                tracing::debug!(source_id, "playback was not reported");
            }
            stopped = kind == Kind::Stop && sent.is_ok();
        }
        if let (true, Some(server)) = (stopped, server) {
            let ended = now_epoch_sec();
            tokio::time::sleep(SETTLE).await;
            if self
                .read_back(source_id, &server, &item, ended)
                .await
                .is_err()
            {
                tracing::debug!(source_id, "progress was not read back");
            }
        }
        let mut state = self.state();
        if let Some(count) = state.playing.get_mut(&key) {
            *count -= 1;
            if *count == 0 {
                state.playing.remove(&key);
            }
        }
    }

    async fn read_back(
        &self,
        source_id: u64,
        server: &MediaServerFileSystem,
        item: &str,
        ended: i64,
    ) -> Result<(), ProgressSyncError> {
        let kept = item_state(server, item).await?;
        let rows = self
            .on_database(move |db| db.server_progress(source_id))
            .await?;
        if let Some(rows) = by_item(rows).remove(item) {
            let mut write = write_of(&rows, kept, false);
            // A change made since the playback ended still has to be sent.
            for (file, row) in write.files.iter_mut().zip(&rows) {
                if row.changed_at_epoch_sec > ended + SETTLE.as_secs() as i64 + 1 {
                    file.1 = 0;
                }
            }
            self.write(vec![write]).await?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Start,
    Progress,
    Stop,
}

struct Event {
    kind: Kind,
    position_ms: u64,
    paused: bool,
}

/// One playback being reported. Never blocks.
pub struct PlaybackReporter {
    events: mpsc::UnboundedSender<Event>,
    last: Option<(u64, bool, Instant)>,
    sent: Instant,
}

impl PlaybackReporter {
    fn send(&mut self, kind: Kind, position_ms: u64, paused: bool) {
        self.sent = Instant::now();
        let _ = self.events.send(Event {
            kind,
            position_ms,
            paused,
        });
    }

    /// Takes note of where playback is. Reports the start, pauses, resumes,
    /// seeks and every 10 seconds.
    pub fn at(&mut self, position_ms: u64, paused: bool) {
        let now = Instant::now();
        let kind = match self.last {
            None => Some(Kind::Start),
            Some((from, was_paused, at)) => {
                let played = if was_paused {
                    0
                } else {
                    now.duration_since(at).as_millis() as u64
                };
                let jumped = position_ms.abs_diff(from.saturating_add(played)) > JUMP_MS;
                (paused != was_paused || jumped || now.duration_since(self.sent) >= REPORT_EVERY)
                    .then_some(Kind::Progress)
            }
        };
        self.last = Some((position_ms, paused, now));
        if let Some(kind) = kind {
            self.send(kind, position_ms, paused);
        }
    }
}

impl Drop for PlaybackReporter {
    fn drop(&mut self) {
        if let Some((position, paused, _)) = self.last {
            self.send(Kind::Stop, position, paused);
        }
    }
}
