//! Reads the headers of library files in the background, so that every file
//! gets its resolution, HDR format, codecs, sound, length and tracks.
//!
//! One task owns all the state. It is told what changes (the app, the network,
//! sources, scans, playback) and works out from that how many files may be
//! read from each source. Reads over that number are stopped and free places
//! are filled. With nothing to read it waits without polling.
//!
//! A source may be read while the app is in front, the source is online and no
//! scan of it is queued or listing:
//!
//! | situation                        | reads | which files          |
//! |----------------------------------|-------|----------------------|
//! | normally                         | 2     | any                  |
//! | a scan is identifying            | 1     | any                  |
//! | playing from it, or metered      | 1     | the ones asked for   |
//!
//! At most four run at once, and only one of them on a metered network. Local
//! folders are not affected by a metered network.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::{AbortHandle, Id, JoinError, JoinSet};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use velox_model::library::{FileProbe, SourceKind};
use velox_probe::{probe_media, ProbeError, ProbeLimits};
use velox_protocol::{FileSystem, ProtocolError};
use velox_storage::{MediaInfoResult, MediaInfoTarget, VeloxDatabase};

use crate::playing::Playing;

const PER_SOURCE: usize = 2;
const TOTAL: usize = 4;
/// Results are written together: this many, or whatever came in this long.
const BATCH_FILES: usize = 50;
const BATCH_DELAY: Duration = Duration::from_secs(5);
/// The limit for reading one file.
const FILE_TIMEOUT: Duration = Duration::from_secs(20);
/// Network errors in a row after which a source is left alone, and for how long.
const ERRORS_BEFORE_PAUSE: u32 = 3;
/// Network errors after which one file is set aside.
const ERRORS_BEFORE_SET_ASIDE: u32 = 3;
const ERROR_PAUSE: Duration = Duration::from_secs(5 * 60);
/// How many asked-for files are remembered.
const MAX_REQUESTS: usize = 200;
/// How many files are picked from the database at a time.
const REFILL: usize = 32;

/// How the reader gets at the files of a source.
pub trait MediaInfoFiles: Send + Sync + 'static {
    fn file_system(&self, source_id: u64) -> Arc<dyn FileSystem>;
}

/// What the scan of a source is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScanActivity {
    #[default]
    Idle,
    /// Queued, or still listing folders.
    Listing,
    /// Listing is over and files are being identified.
    Identifying,
}

enum Message {
    Foreground(bool),
    Metered(bool),
    Online(u64, bool),
    Scan(u64, ScanActivity),
    Forget(u64),
    Request(Vec<u64>),
    Played(u64),
    PlayingChanged,
    Written { files: Vec<u64>, stale: bool },
}

/// Results that have been read and not yet saved.
struct Outbox {
    db: Arc<VeloxDatabase>,
    /// The batch being gathered.
    gathering: Mutex<Vec<MediaInfoResult>>,
    /// Batches closed and waiting to be written, oldest first.
    batches: Mutex<VecDeque<Vec<MediaInfoResult>>>,
    /// Held across a write, so that `flush` returns after a write in progress.
    writing: Mutex<()>,
}

impl Outbox {
    /// Adds to the batch being gathered and returns its size.
    fn add(&self, result: MediaInfoResult) -> usize {
        let mut gathering = lock(&self.gathering);
        gathering.push(result);
        gathering.len()
    }

    /// Closes the batch being gathered. What is read from now on goes into the
    /// next one, however long the writes take. False if there was nothing.
    fn seal(&self) -> bool {
        let mut gathering = lock(&self.gathering);
        if gathering.is_empty() {
            return false;
        }
        lock(&self.batches).push_back(std::mem::take(&mut *gathering));
        true
    }

    /// Writes the oldest closed batch. Blocks. `None` when there is none.
    fn write_next(&self) -> Option<(Vec<u64>, bool)> {
        let _writing = lock(&self.writing);
        let results = lock(&self.batches).pop_front()?;
        let files = results.iter().map(|result| result.file_id).collect();
        let stale = match self.db.write_media_info(&results) {
            Ok(stale) => !stale.is_empty(),
            Err(_) => {
                tracing::warn!("media information not saved");
                false
            }
        };
        Some((files, stale))
    }

    /// Saves everything that has been read. Blocks.
    fn flush(&self) {
        self.seal();
        while self.write_next().is_some() {}
    }
}

/// The background reader. It stops when [`close`](Self::close) is called.
pub struct MediaInfoReader {
    messages: UnboundedSender<Message>,
    outbox: Arc<Outbox>,
    cancel: CancellationToken,
}

impl MediaInfoReader {
    /// Starts in the foreground, on an unmetered network, knowing of no source
    /// that is online.
    pub fn new(
        db: Arc<VeloxDatabase>,
        files: Arc<dyn MediaInfoFiles>,
        playing: Arc<Playing>,
        runtime: &Handle,
    ) -> Self {
        let (messages, inbox) = unbounded_channel();
        let outbox = Arc::new(Outbox {
            db: Arc::clone(&db),
            gathering: Mutex::default(),
            batches: Mutex::default(),
            writing: Mutex::default(),
        });
        let changes = messages.clone();
        playing.on_change(move || {
            let _ = changes.send(Message::PlayingChanged);
        });
        let cancel = CancellationToken::new();
        let scheduler = Scheduler {
            db,
            files,
            playing,
            messages: messages.clone(),
            outbox: Arc::clone(&outbox),
            foreground: true,
            metered: false,
            sources: HashMap::new(),
            removed: HashSet::new(),
            requests: VecDeque::new(),
            played: VecDeque::new(),
            jobs: JoinSet::new(),
            running: HashMap::new(),
            unwritten: HashSet::new(),
            flush_at: None,
        };
        runtime.spawn(scheduler.run(inbox, cancel.clone()));
        Self {
            messages,
            outbox,
            cancel,
        }
    }

    fn send(&self, message: Message) {
        // Fails only once closed.
        let _ = self.messages.send(message);
    }

    pub fn set_foreground(&self, foreground: bool) {
        self.send(Message::Foreground(foreground));
    }

    pub fn set_metered(&self, metered: bool) {
        self.send(Message::Metered(metered));
    }

    pub fn set_online(&self, source_id: u64, online: bool) {
        self.send(Message::Online(source_id, online));
    }

    pub fn set_scan(&self, source_id: u64, activity: ScanActivity) {
        self.send(Message::Scan(source_id, activity));
    }

    /// Stops reading a removed source for good.
    pub fn forget(&self, source_id: u64) {
        self.send(Message::Forget(source_id));
    }

    /// Reads these files before any other, and saves each as soon as it is
    /// read. They go ahead of those asked for earlier.
    pub fn request(&self, file_ids: Vec<u64>) {
        self.send(Message::Request(file_ids));
    }

    /// Like [`Self::request`] for a file that is being played, which is read
    /// even when it is outside the media library.
    pub fn request_played(&self, file_id: u64) {
        self.send(Message::Played(file_id));
    }

    /// Stops every read. Returns at once.
    pub fn close(&self) {
        self.cancel.cancel();
    }

    /// Saves what has been read and not yet written. Blocks.
    pub fn flush(&self) {
        self.outbox.flush();
    }
}

impl Drop for MediaInfoReader {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
struct Source {
    online: bool,
    /// `None` until looked up.
    local: Option<bool>,
    scan: ScanActivity,
    /// The next files to read, best first.
    queue: VecDeque<MediaInfoTarget>,
    /// Nothing is left to pick until something changes.
    exhausted: bool,
    /// Gone from the source; left alone until the next scan.
    missing: HashSet<u64>,
    /// Met a network error; tried again after the others.
    failed: HashSet<u64>,
    /// Network errors met by each file. One with too many is left alone until
    /// the next scan, the source comes online again or a page asks for it.
    strikes: HashMap<u64, u32>,
    errors: u32,
    paused_until: Option<Instant>,
}

impl Source {
    /// Gives everything another try.
    fn retry(&mut self) {
        self.errors = 0;
        self.paused_until = None;
        self.failed.clear();
        self.exhausted = false;
    }
}

struct Job {
    target: MediaInfoTarget,
    requested: bool,
    abort: AbortHandle,
}

enum Outcome {
    Read(Box<FileProbe>),
    /// The file itself cannot be read.
    Unreadable,
    Missing,
    /// The source could not be reached; nothing is held against the file.
    Network,
}

async fn read(files: Arc<dyn FileSystem>, locator: String) -> Outcome {
    let attempt = async {
        let source = files.open(&locator).await?;
        probe_media(source.as_ref(), "", &ProbeLimits::default()).await
    };
    match tokio::time::timeout(FILE_TIMEOUT, attempt).await {
        Err(_) => Outcome::Network,
        Ok(Ok(probe)) => Outcome::Read(Box::new(probe.file)),
        Ok(Err(ProbeError::Source(error))) => match error {
            ProtocolError::NotFound(_)
            | ProtocolError::SourceChanged
            | ProtocolError::InvalidRange
            | ProtocolError::InvalidPath(_)
            | ProtocolError::PermissionDenied(_) => Outcome::Missing,
            _ => Outcome::Network,
        },
        Ok(Err(_)) => Outcome::Unreadable,
    }
}

struct Scheduler {
    db: Arc<VeloxDatabase>,
    files: Arc<dyn MediaInfoFiles>,
    playing: Arc<Playing>,
    messages: UnboundedSender<Message>,
    outbox: Arc<Outbox>,
    foreground: bool,
    metered: bool,
    sources: HashMap<u64, Source>,
    removed: HashSet<u64>,
    /// Asked for and not started, first to be read first.
    requests: VecDeque<MediaInfoTarget>,
    /// Played files outside the library. They wait until reading is free.
    played: VecDeque<MediaInfoTarget>,
    jobs: JoinSet<Outcome>,
    running: HashMap<Id, Job>,
    /// Read but not saved yet, so not to be picked again.
    unwritten: HashSet<u64>,
    flush_at: Option<Instant>,
}

impl Scheduler {
    async fn run(mut self, mut inbox: UnboundedReceiver<Message>, cancel: CancellationToken) {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                _ = self.schedule() => {}
            }
            let deadline = self.deadline();
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return,
                Some(message) = inbox.recv() => {
                    self.handle(message).await;
                    while let Ok(message) = inbox.try_recv() {
                        self.handle(message).await;
                    }
                }
                Some(joined) = self.jobs.join_next_with_id() => self.finished(joined),
                _ = sleep_until(deadline) => self.timers(),
            }
        }
    }

    async fn handle(&mut self, message: Message) {
        match message {
            Message::Foreground(foreground) => {
                if foreground && !self.foreground {
                    for source in self.sources.values_mut() {
                        source.exhausted = false;
                    }
                }
                self.foreground = foreground;
                if !foreground {
                    self.flush();
                }
            }
            Message::Metered(metered) => self.metered = metered,
            Message::Online(source_id, online) => self.online(source_id, online).await,
            Message::Scan(source_id, activity) => {
                if self.removed.contains(&source_id) {
                    return;
                }
                let source = self.sources.entry(source_id).or_default();
                if source.scan == activity {
                    return;
                }
                source.scan = activity;
                // The files and their links may be different now.
                source.queue.clear();
                source.exhausted = false;
                if activity == ScanActivity::Idle {
                    source.missing.clear();
                    source.failed.clear();
                    source.strikes.clear();
                    let asked: Vec<u64> = self.requests.iter().map(|t| t.file_id).collect();
                    self.requests = self.targets(asked).await.into();
                }
            }
            Message::Forget(source_id) => {
                self.removed.insert(source_id);
                // `schedule` stops what is still being read from it.
                self.requests.retain(|t| t.source_id != source_id);
                self.played.retain(|t| t.source_id != source_id);
                self.sources.remove(&source_id);
            }
            Message::Request(file_ids) => self.request(file_ids).await,
            Message::Played(file_id) => self.queue_played(file_id).await,
            // The next `schedule` looks at the new state.
            Message::PlayingChanged => {}
            Message::Written { files, stale } => {
                for file_id in files {
                    self.unwritten.remove(&file_id);
                }
                if stale {
                    for source in self.sources.values_mut() {
                        source.exhausted = false;
                    }
                }
            }
        }
    }

    async fn online(&mut self, source_id: u64, online: bool) {
        if self.removed.contains(&source_id) {
            return;
        }
        let source = self.sources.entry(source_id).or_default();
        if online && !source.online {
            source.retry();
            // They may have failed only because the source was gone.
            source.strikes.clear();
            source.queue.clear();
        }
        source.online = online;
        if online && source.local.is_none() {
            let db = Arc::clone(&self.db);
            let found = tokio::task::spawn_blocking(move || db.get_source(source_id)).await;
            if let Ok(Ok(Some(found))) = found {
                source.local = Some(found.kind == SourceKind::Local);
            }
        }
    }

    async fn targets(&self, file_ids: Vec<u64>) -> Vec<MediaInfoTarget> {
        let db = Arc::clone(&self.db);
        tokio::task::spawn_blocking(move || db.media_info_targets(&file_ids))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    async fn queue_played(&mut self, file_id: u64) {
        if self.is_taken(file_id) {
            return;
        }
        let db = Arc::clone(&self.db);
        let targets = tokio::task::spawn_blocking(move || db.played_media_info_targets(&[file_id]))
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        self.played.retain(|t| t.file_id != file_id);
        for target in targets {
            self.played.push_front(target);
        }
        self.played.truncate(MAX_REQUESTS);
    }

    async fn request(&mut self, mut file_ids: Vec<u64>) {
        let mut seen = HashSet::new();
        file_ids.retain(|id| seen.len() < MAX_REQUESTS && seen.insert(*id));
        // Already being read or waiting to be saved: only hurry the saving.
        for job in self.running.values_mut() {
            job.requested |= seen.contains(&job.target.file_id);
        }
        if file_ids.iter().any(|id| self.unwritten.contains(id)) {
            self.flush();
        }
        file_ids.retain(|id| !self.is_taken(*id));
        let targets = self.targets(file_ids).await;
        self.requests.retain(|t| !seen.contains(&t.file_id));
        for target in targets.into_iter().rev() {
            self.requests.push_front(target);
        }
        self.requests.truncate(MAX_REQUESTS);
        for source in self.sources.values_mut() {
            source.queue.retain(|t| !seen.contains(&t.file_id));
            source.missing.retain(|id| !seen.contains(id));
            source.strikes.retain(|id, _| !seen.contains(id));
            // Files pushed off the end are for the queue again.
            source.exhausted = false;
        }
    }

    fn is_taken(&self, file_id: u64) -> bool {
        self.unwritten.contains(&file_id)
            || self
                .running
                .values()
                .any(|job| job.target.file_id == file_id)
    }

    /// Whether this source waits on a metered network.
    fn is_held_back(&self, source_id: u64) -> bool {
        self.metered
            && self
                .sources
                .get(&source_id)
                .is_some_and(|source| source.local != Some(true))
    }

    /// How many reads the source may have now, and whether files nobody asked
    /// for may be among them.
    fn allowance(&self, source_id: u64) -> (usize, bool) {
        let Some(source) = self.sources.get(&source_id) else {
            return (0, false);
        };
        if !self.foreground
            || !source.online
            || source.paused_until.is_some()
            || source.scan == ScanActivity::Listing
        {
            (0, false)
        } else if self.playing.is_playing(source_id) || self.is_held_back(source_id) {
            (1, false)
        } else if source.scan == ScanActivity::Identifying {
            (1, true)
        } else {
            (PER_SOURCE, true)
        }
    }

    fn reading_from(&self, source_id: u64) -> usize {
        self.running
            .values()
            .filter(|job| job.target.source_id == source_id)
            .count()
    }

    fn has_room(&self, source_id: u64, requested: bool) -> bool {
        let (reads, any_file) = self.allowance(source_id);
        (requested || any_file)
            && self.reading_from(source_id) < reads
            && !(self.is_held_back(source_id)
                && self
                    .running
                    .values()
                    .any(|job| self.is_held_back(job.target.source_id)))
    }

    /// Stops the reads that are no longer allowed; they are read again later.
    fn stop_excess(&mut self) {
        let mut jobs: Vec<(bool, Id, u64)> = self
            .running
            .iter()
            .map(|(id, job)| (job.requested, *id, job.target.source_id))
            .collect();
        // Asked-for reads keep their places first.
        jobs.sort_by_key(|(requested, ..)| !requested);
        let mut kept: HashMap<u64, usize> = HashMap::new();
        let mut kept_held_back = false;
        for (requested, id, source_id) in jobs {
            let (reads, any_file) = self.allowance(source_id);
            let held_back = self.is_held_back(source_id);
            let count = kept.entry(source_id).or_default();
            if *count < reads && (requested || any_file) && !(held_back && kept_held_back) {
                *count += 1;
                kept_held_back |= held_back;
                continue;
            }
            let Some(job) = self.running.remove(&id) else {
                continue;
            };
            job.abort.abort();
            // Nothing is read again from a removed source.
            let Some(source) = self.sources.get_mut(&source_id) else {
                continue;
            };
            if job.requested {
                self.requests.push_front(job.target);
            } else {
                source.queue.push_front(job.target);
            }
        }
    }

    async fn schedule(&mut self) {
        self.stop_excess();
        while self.running.len() < TOTAL {
            let asked = self
                .requests
                .iter()
                .position(|t| self.has_room(t.source_id, true));
            if let Some(target) = asked.and_then(|index| self.requests.remove(index)) {
                self.start(target, true);
                continue;
            }
            // Played files give way like any other: not while their source
            // is playing or held back.
            let played = self
                .played
                .iter()
                .position(|t| self.has_room(t.source_id, false));
            if let Some(target) = played.and_then(|index| self.played.remove(index)) {
                self.start(target, false);
            } else if !self.start_next().await {
                return;
            }
        }
    }

    /// Starts the best file nobody asked for; false when there is none.
    async fn start_next(&mut self) -> bool {
        let ready: Vec<u64> = self
            .sources
            .keys()
            .copied()
            .filter(|&id| self.has_room(id, false))
            .collect();
        for &source_id in &ready {
            self.refill(source_id).await;
        }
        // Movies and shows before the rest, then the source with fewer reads.
        let best = ready
            .into_iter()
            .filter_map(|id| {
                let next = self.sources.get(&id)?.queue.front()?;
                Some(((next.linked, PER_SOURCE - self.reading_from(id)), id))
            })
            .max();
        let Some(target) = best.and_then(|(_, id)| self.sources.get_mut(&id)?.queue.pop_front())
        else {
            return false;
        };
        self.start(target, false);
        true
    }

    async fn refill(&mut self, source_id: u64) {
        loop {
            let Some(source) = self.sources.get(&source_id) else {
                return;
            };
            if !source.queue.is_empty() || source.exhausted {
                return;
            }
            let skip: HashSet<u64> = source
                .missing
                .iter()
                .chain(&source.failed)
                .chain(
                    source
                        .strikes
                        .iter()
                        .filter(|(_, count)| **count >= ERRORS_BEFORE_SET_ASIDE)
                        .map(|(id, _)| id),
                )
                .chain(&self.unwritten)
                .copied()
                .chain(self.running.values().map(|job| job.target.file_id))
                .chain(self.requests.iter().map(|t| t.file_id))
                .collect();
            let db = Arc::clone(&self.db);
            let limit = REFILL + skip.len();
            let found =
                tokio::task::spawn_blocking(move || db.media_info_candidates(source_id, limit))
                    .await;
            let Some(source) = self.sources.get_mut(&source_id) else {
                return;
            };
            let Ok(Ok(found)) = found else {
                source.exhausted = true;
                return;
            };
            source.queue = found
                .into_iter()
                .filter(|t| !skip.contains(&t.file_id))
                .collect();
            if source.queue.is_empty() && !source.failed.is_empty() {
                source.failed.clear();
                continue;
            }
            source.exhausted = source.queue.is_empty();
            return;
        }
    }

    fn start(&mut self, target: MediaInfoTarget, requested: bool) {
        let files = self.files.file_system(target.source_id);
        let abort = self.jobs.spawn(read(files, target.locator.clone()));
        self.running.insert(
            abort.id(),
            Job {
                target,
                requested,
                abort,
            },
        );
    }

    fn finished(&mut self, joined: Result<(Id, Outcome), JoinError>) {
        let (id, outcome) = match joined {
            Ok(done) => done,
            // A panic while parsing costs only that file.
            Err(error) if error.is_panic() => (error.id(), Outcome::Unreadable),
            Err(_) => return,
        };
        // A read that was stopped is no longer listed.
        let Some(job) = self.running.remove(&id) else {
            return;
        };
        let Some(source) = self.sources.get_mut(&job.target.source_id) else {
            return;
        };
        let probe = match outcome {
            Outcome::Read(probe) => Some(*probe),
            Outcome::Unreadable => None,
            Outcome::Missing => {
                source.errors = 0;
                source.missing.insert(job.target.file_id);
                source.exhausted = false;
                return;
            }
            Outcome::Network => {
                source.failed.insert(job.target.file_id);
                source.exhausted = false;
                source.errors += 1;
                if source.errors >= ERRORS_BEFORE_PAUSE {
                    source.errors = 0;
                    source.paused_until = Some(Instant::now() + ERROR_PAUSE);
                }
                let strikes = source.strikes.entry(job.target.file_id).or_default();
                *strikes += 1;
                if job.requested && *strikes < ERRORS_BEFORE_SET_ASIDE {
                    self.requests.push_back(job.target);
                }
                return;
            }
        };
        source.errors = 0;
        self.unwritten.insert(job.target.file_id);
        let gathered = self.outbox.add(MediaInfoResult {
            file_id: job.target.file_id,
            size_bytes: job.target.size_bytes,
            modified_at_epoch_sec: job.target.modified_at_epoch_sec,
            probe,
        });
        if job.requested || gathered >= BATCH_FILES {
            self.flush();
        } else {
            self.flush_at
                .get_or_insert_with(|| Instant::now() + BATCH_DELAY);
        }
    }

    fn flush(&mut self) {
        self.flush_at = None;
        if !self.outbox.seal() {
            return;
        }
        let outbox = Arc::clone(&self.outbox);
        let messages = self.messages.clone();
        tokio::task::spawn_blocking(move || {
            if let Some((files, stale)) = outbox.write_next() {
                let _ = messages.send(Message::Written { files, stale });
            }
        });
    }

    fn deadline(&self) -> Option<Instant> {
        self.sources
            .values()
            .filter_map(|source| source.paused_until)
            .chain(self.flush_at)
            .min()
    }

    fn timers(&mut self) {
        let now = Instant::now();
        if self.flush_at.is_some_and(|at| at <= now) {
            self.flush();
        }
        for source in self.sources.values_mut() {
            if source.paused_until.is_some_and(|until| until <= now) {
                source.retry();
            }
        }
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
