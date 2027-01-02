//! Threaded shell around [`crate::core::SessionCore`].

mod adjust;
mod api;
mod controls;
pub(crate) mod descriptors;
mod jobs;
mod network;
mod notifier;
mod pending;
mod player;
pub(crate) mod preview;
mod release;
mod resources;
mod store;
mod subtitle_jobs;
mod timer;
mod tracks;
mod worker;

use crate::core::types::TrackWrite;
use crate::core::types::{Command, CoreItem, Effect, Input, RequestError, RequestId};
use crate::core::{CoreOptions, SessionCore};
use crate::progress::ProgressStore;
use crate::queue::{QueueContents, QueueEntry};
use crate::session::MediaResolver;
use crate::session::ResolvedMedia;
use crate::session::{Clock, PlayerSession, SessionError, SessionOptions};
use notifier::Notifier;
pub use pending::PendingOpen;
use release::{ReleaseLane, ReleaseMsg};
use resources::Resources;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use store::StoreWriter;
use timer::Timer;
use tokio_util::sync::CancellationToken;
use tracks::TrackWriter;
use velox_player::OpenErrorInfo;
use velox_player::{MpvBridge, PlayerError, PlayerListener, PlayerState};
use velox_preview::bars::FoundBars;
use worker::WorkerPool;

pub(crate) type Handle = Arc<dyn MediaResolver>;

struct CoreState {
    core: SessionCore<Handle>,
    closed_emitted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShutdownPhase {
    Open,
    Closing,
    Done,
}

/// How long `close` waits for a listener call that is running.
const LISTENER_GRACE: Duration = Duration::from_secs(1);

/// How long `close` waits for worker threads to finish.
const WORKER_GRACE: Duration = Duration::from_millis(200);

/// How long `close` waits for the seek bar pictures to stop.
const PREVIEW_GRACE: Duration = Duration::from_millis(800);

/// A test hook that is told the URL it runs for.
#[cfg(test)]
pub(crate) type UrlHook = Arc<dyn Fn(&str) + Send + Sync>;

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestHooks {
    pub scan: Option<Arc<dyn Fn() + Send + Sync>>,
    pub scan_entry: Option<Arc<dyn Fn() + Send + Sync>>,
    pub add_sub: Option<Arc<dyn Fn() + Send + Sync>>,
    pub add_subtitle_check: Option<Arc<dyn Fn() + Send + Sync>>,
    pub open_after_subscribe: Option<UrlHook>,
    pub health_before_connection: Option<Arc<dyn Fn() + Send + Sync>>,
    pub open_before_probe: Option<Arc<dyn Fn() + Send + Sync>>,
}

pub(crate) struct Inner {
    pub options: SessionOptions,
    pub clock: Arc<dyn Clock>,
    pub progress_store: Arc<dyn ProgressStore>,
    pub resources: Resources,
    pub runtime: Mutex<Option<tokio::runtime::Runtime>>,
    pub runtime_handle: tokio::runtime::Handle,
    bridge: Mutex<Option<Arc<dyn MpvBridge>>>,
    state: Mutex<CoreState>,
    /// Signalled after every core step.
    step_cv: Condvar,
    /// The waiting open, cancelled by whatever supersedes it.
    claim: Mutex<CancellationToken>,
    current: Mutex<pending::Current>,
    pub closed: AtomicBool,
    close_signal: Mutex<bool>,
    close_cv: Condvar,
    shutdown_gate: Mutex<ShutdownPhase>,
    shutdown_cv: Condvar,
    waiters: Mutex<HashMap<RequestId, std::sync::mpsc::Sender<Result<(), RequestError>>>>,
    next_request: AtomicU64,
    pending_job_done: Mutex<Vec<crate::core::types::JobId>>,
    pub workers: OnceLock<WorkerPool>,
    pub release: OnceLock<ReleaseLane>,
    pub store_writer: OnceLock<StoreWriter>,
    pub track_writer: TrackWriter,
    pub notifier: OnceLock<Notifier>,
    pub timer: OnceLock<Timer>,
    player_tx: Mutex<Option<std::sync::mpsc::Sender<player::PlayerMsg>>>,
    player_done: Arc<(Mutex<bool>, Condvar)>,
    player_handle: Mutex<Option<JoinHandle<()>>>,
    pub public_handles: AtomicUsize,
    weak_self: OnceLock<Weak<Inner>>,
    preview: preview::Slot,
    preview_cache: OnceLock<Arc<velox_preview::PreviewCache>>,
    /// True while the compiled shaders are waiting to be written down.
    sealing_shaders: Arc<AtomicBool>,
    /// Black bars found in this session, by file.
    session_bars: Mutex<HashMap<String, velox_preview::bars::FoundBars>>,
    #[cfg(test)]
    pub test_hooks: Mutex<TestHooks>,
    /// True while subtitle downloads have to stand aside for playback.
    pub subtitle_hold: tokio::sync::watch::Sender<bool>,
    /// Bytes read so far of the companion downloads under way.
    pub download_progress: Mutex<HashMap<(crate::core::types::MediaId, String), u64>>,
    /// Health subscriptions whose task is still running.
    #[cfg(test)]
    pub health_subscriptions: Arc<AtomicUsize>,
}

impl Inner {
    pub(crate) fn new(
        bridge: Arc<dyn MpvBridge>,
        listener: Arc<dyn PlayerListener>,
        options: SessionOptions,
    ) -> Result<Arc<Self>, SessionError> {
        player::set_initial_options(&bridge, &options.player, &options.cache_dir)?;
        bridge
            .initialize()
            .map_err(|error| SessionError::Player(PlayerError::Bridge(error)))?;
        player::observe_properties(&bridge)
            .map_err(|error| SessionError::Player(PlayerError::Bridge(error)))?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("velox-session-rt")
            .build()
            .map_err(|error| SessionError::Io(format!("create runtime: {error}")))?;
        let runtime_handle = runtime.handle().clone();
        let shuffle_seed = options.shuffle_seed.unwrap_or_else(default_queue_seed);
        let core_options = CoreOptions {
            progress_interval_ms: options.progress_interval.as_millis() as u64,
            companion_limit: options.companion_limit,
            shuffle_seed,
        };
        let core = SessionCore::new(options.player.clone(), core_options);
        let clock = Arc::clone(&options.clock);
        let progress_store = Arc::clone(&options.progress_store);
        let (player_tx, player_rx) = std::sync::mpsc::channel();
        let inner = Arc::new(Self {
            options,
            clock,
            progress_store,
            resources: Resources::new(),
            runtime: Mutex::new(Some(runtime)),
            runtime_handle,
            bridge: Mutex::new(Some(bridge)),
            state: Mutex::new(CoreState {
                core,
                closed_emitted: false,
            }),
            step_cv: Condvar::new(),
            claim: Mutex::new(CancellationToken::new()),
            current: Mutex::new(pending::Current::default()),
            closed: AtomicBool::new(false),
            close_signal: Mutex::new(false),
            close_cv: Condvar::new(),
            shutdown_gate: Mutex::new(ShutdownPhase::Open),
            shutdown_cv: Condvar::new(),
            waiters: Mutex::new(HashMap::new()),
            next_request: AtomicU64::new(0),
            pending_job_done: Mutex::new(Vec::new()),
            workers: OnceLock::new(),
            release: OnceLock::new(),
            store_writer: OnceLock::new(),
            track_writer: TrackWriter::spawn(),
            notifier: OnceLock::new(),
            timer: OnceLock::new(),
            player_tx: Mutex::new(Some(player_tx)),
            player_done: Arc::new((Mutex::new(false), Condvar::new())),
            player_handle: Mutex::new(None),
            public_handles: AtomicUsize::new(1),
            weak_self: OnceLock::new(),
            preview: preview::Slot::default(),
            sealing_shaders: Arc::default(),
            session_bars: Mutex::default(),
            preview_cache: OnceLock::new(),
            #[cfg(test)]
            test_hooks: Mutex::new(TestHooks::default()),
            subtitle_hold: tokio::sync::watch::Sender::new(false),
            download_progress: Mutex::default(),
            #[cfg(test)]
            health_subscriptions: Arc::new(AtomicUsize::new(0)),
        });
        let _ = inner.weak_self.set(Arc::downgrade(&inner));
        let _ = inner.workers.set(WorkerPool::spawn(&inner));
        let _ = inner.release.set(ReleaseLane::spawn(&inner));
        let weak_store = Arc::downgrade(&inner);
        let store_store = Arc::clone(&inner.progress_store);
        let store_writer = StoreWriter::spawn(store_store, move |input| {
            if let Some(inner) = weak_store.upgrade() {
                inner.feed_input(input);
            }
        });
        let _ = inner.store_writer.set(store_writer);
        let weak_timer = Arc::downgrade(&inner);
        let timer_clock = Arc::clone(&inner.clock);
        let timer = Timer::spawn(timer_clock, move |input| {
            if let Some(inner) = weak_timer.upgrade() {
                inner.feed_input(input);
            }
        });
        let _ = inner.timer.set(timer);
        let _ = inner.notifier.set(Notifier::spawn(listener));
        let player_handle = player::spawn(
            Arc::downgrade(&inner),
            player_rx,
            Arc::clone(&inner.player_done),
        );
        *inner
            .player_handle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = player_handle;
        Ok(inner)
    }

    pub(crate) fn self_weak(&self) -> Weak<Inner> {
        self.weak_self
            .get()
            .cloned()
            .unwrap_or_else(|| unreachable!("weak self is set before workers start"))
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.now().as_millis() as u64
    }

    pub(crate) fn bridge(&self) -> Option<Arc<dyn MpvBridge>> {
        self.bridge
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn next_request_id(&self) -> RequestId {
        RequestId(self.next_request.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub(crate) fn register_waiter(
        &self,
        request: RequestId,
    ) -> std::sync::mpsc::Receiver<Result<(), RequestError>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(request, tx);
        rx
    }

    pub(crate) fn cancel_waiter(&self, request: RequestId) {
        self.waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&request);
    }

    pub(crate) fn send_command(&self, command: Command<Handle>) -> Result<(), SessionError> {
        self.send_open(command).map(|_| ())
    }

    /// Runs a command and returns the open number that it left behind.
    pub(crate) fn send_open(&self, command: Command<Handle>) -> Result<u64, SessionError> {
        self.run_command(None, command)
    }

    /// Runs the open of a claim, unless something has superseded it.
    fn send_claimed(
        &self,
        claim: &CancellationToken,
        command: Command<Handle>,
    ) -> Result<u64, SessionError> {
        self.run_command(Some(claim), command)
    }

    fn run_command(
        &self,
        claim: Option<&CancellationToken>,
        command: Command<Handle>,
    ) -> Result<u64, SessionError> {
        let (open_id, released, retired) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Checked under the state lock, so nothing slips in between.
            if claim.is_some_and(CancellationToken::is_cancelled) {
                return Err(SessionError::Cancelled);
            }
            if state.closed_emitted {
                return Err(SessionError::Closed);
            }
            if pending::supersedes(&command) {
                self.cancel_claims();
            }
            let effects = state
                .core
                .command(self.now_ms(), command)
                .map_err(SessionError::from)?;
            let open_id = state.core.open_id();
            let released = self.follow_current(&state);
            self.dispatch_locked(&mut state, effects);
            let retired = self.follow_preview(&state);
            (open_id, released, retired)
        };
        self.step_cv.notify_all();
        preview::settle(retired);
        drop(released);
        self.flush_synthetic_jobs();
        Ok(open_id)
    }

    fn keep_bars(&self, media: &ResolvedMedia, found: FoundBars) {
        if let Some(key) = preview::bars_key(media) {
            self.session_bars
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key, found);
        }
    }

    /// The black bars known for a media before it is loaded.
    fn known_bars(&self, media: &ResolvedMedia) -> Option<FoundBars> {
        let this_session = preview::bars_key(media).and_then(|key| {
            self.session_bars
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&key)
                .copied()
        });
        this_session.or_else(|| media.track_memory()?.bars())
    }

    pub(crate) fn feed_input(&self, input: Input<Handle>) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let (released, retired) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.closed_emitted {
                return;
            }
            let effects = state.core.handle(self.now_ms(), input);
            let released = self.follow_current(&state);
            self.dispatch_locked(&mut state, effects);
            (released, self.follow_preview(&state))
        };
        self.step_cv.notify_all();
        preview::settle(retired);
        drop(released);
        self.flush_synthetic_jobs();
    }

    fn flush_synthetic_jobs(&self) {
        loop {
            let job = self
                .pending_job_done
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .pop();
            let Some(job) = job else {
                return;
            };
            self.feed_input(Input::JobDone {
                job,
                result: crate::core::types::JobResult::Cancelled,
            });
        }
    }

    fn dispatch_locked(&self, state: &mut CoreState, effects: Vec<Effect<Handle>>) {
        for effect in effects {
            match effect {
                Effect::Player { id, command } => {
                    if let Some(tx) = self
                        .player_tx
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .as_ref()
                    {
                        let _ = tx.send(player::PlayerMsg::Command { id, command });
                    }
                }
                Effect::Start { job, work } => {
                    if let Some(workers) = self.workers.get() {
                        workers.start(job, work);
                    }
                }
                Effect::Cancel(job) => {
                    if let Some(workers) = self.workers.get() {
                        if workers.abandon(job) {
                            self.pending_job_done
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .push(job);
                        }
                    }
                }
                Effect::Save { seq, sample } => {
                    if let Some(writer) = self.store_writer.get() {
                        writer.submit(seq, sample);
                    }
                }
                Effect::Remember { media, write } => {
                    let media = self.resources.media(media);
                    if let (Some(media), TrackWrite::Bars(found)) = (&media, &write) {
                        self.keep_bars(media, *found);
                    }
                    if let Some(memory) = media.and_then(|media| media.track_memory()) {
                        self.track_writer.submit(memory, write);
                    }
                }
                Effect::SetTimer(next) => {
                    if let Some(timer) = self.timer.get() {
                        timer.set(next);
                    }
                }
                Effect::Publish(published) => {
                    if let Some(notifier) = self.notifier.get() {
                        notifier.push_state(published);
                    }
                }
                Effect::PublishPosition {
                    position_ms,
                    buffered_ms,
                    open_id,
                } => {
                    if let Some(notifier) = self.notifier.get() {
                        notifier.push_position(position_ms, buffered_ms, open_id);
                    }
                }
                Effect::Release(resource) => {
                    if let Some(release) = self.release.get() {
                        release.push(ReleaseMsg::Resource(resource));
                    }
                }
                Effect::HoldSubtitles(held) => {
                    self.subtitle_hold.send_replace(held);
                }
                Effect::RetrySource(registration) => {
                    if let Some(release) = self.release.get() {
                        release.push(ReleaseMsg::RetrySource(registration));
                    }
                }
                Effect::Discard(handles) => {
                    if let Some(release) = self.release.get() {
                        release.push(ReleaseMsg::Discard(handles));
                    }
                }
                Effect::Reply { request, result } => {
                    let waiter = self
                        .waiters
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&request);
                    if let Some(waiter) = waiter {
                        let _ = waiter.send(result);
                    }
                }
                Effect::Closed => {
                    state.closed_emitted = true;
                    self.closed.store(true, Ordering::SeqCst);
                    let mut signal = self
                        .close_signal
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    *signal = true;
                    self.close_cv.notify_all();
                }
            }
        }
    }

    pub(crate) fn state(&self) -> PlayerState {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .core
            .state()
    }

    pub(crate) fn current_file_id(&self) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .core
            .current_file_id()
    }

    pub(crate) fn queue_contents(&self) -> QueueContents {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (revision, items) = state.core.queue_items();
        let entry = |item: &CoreItem<Handle>| QueueEntry {
            key: item.key.clone(),
            title: item.title.clone(),
            resolver: Arc::clone(&item.source),
        };
        QueueContents {
            revision,
            open_id: state.core.open_id(),
            items: items.iter().map(entry).collect(),
        }
    }

    pub(crate) fn queue_mode(&self) -> velox_player::QueueMode {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .core
            .queue_mode()
    }

    #[cfg(test)]
    pub(crate) fn wait_player_quiet(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let pending = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .core
                .player_commands_pending();
            if !pending || Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Waits until nothing asked for so far is still under way, or two seconds.
    #[cfg(test)]
    pub(crate) fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let busy = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .core
                .has_work_in_flight();
            // Registrations are released on their own thread.
            let released = self
                .release
                .get()
                .is_none_or(|release| release.wait_drained(Duration::from_millis(1)));
            let delivered = self
                .notifier
                .get()
                .is_none_or(|notifier| notifier.is_current_thread() || notifier.is_idle());
            if !busy && released && delivered {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn subtitle_offers(&self) -> Vec<crate::session::SubtitleOffer> {
        let (offers, media) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (state.core.subtitle_offers(), state.core.offer_media())
        };
        let progress = self
            .download_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        offers
            .into_iter()
            .map(|(subtitle, downloading)| {
                let read = media.and_then(|media| progress.get(&(media, subtitle.path.clone())));
                crate::session::SubtitleOffer {
                    downloaded_bytes: downloading.then(|| read.copied().unwrap_or(0)),
                    subtitle,
                }
            })
            .collect()
    }

    pub(crate) fn skipped_subtitles(&self) -> Vec<crate::subtitles::SkippedCompanionSubtitle> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .core
            .skipped_subtitles()
            .to_vec()
    }

    fn wait_closed(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut signal = self
            .close_signal
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            if *signal {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (next, _) = self
                .close_cv
                .wait_timeout(signal, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            signal = next;
        }
    }

    /// Writes down the compiled shaders once playback has had time to compile
    /// them: an app is often ended without its session being shut down.
    pub(crate) fn seal_shaders_soon(&self) {
        if self.sealing_shaders.swap(true, Ordering::SeqCst) {
            return;
        }
        let sealing = Arc::clone(&self.sealing_shaders);
        let cache_dir = self.options.cache_dir.clone();
        self.runtime_handle.spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let _ =
                tokio::task::spawn_blocking(move || crate::shader_cache::seal(&cache_dir)).await;
            sealing.store(false, Ordering::SeqCst);
        });
    }

    pub(crate) fn shutdown(&self) -> Result<(), SessionError> {
        let notifier_current = self.notifier.get().is_some_and(Notifier::is_current_thread);
        {
            let mut phase = self
                .shutdown_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match *phase {
                ShutdownPhase::Done => return Ok(()),
                ShutdownPhase::Closing => {
                    if notifier_current {
                        return Ok(());
                    }
                    let _ = self
                        .shutdown_cv
                        .wait_timeout(phase, Duration::from_secs(7))
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    return Ok(());
                }
                ShutdownPhase::Open => {
                    *phase = ShutdownPhase::Closing;
                }
            }
        }
        crate::shader_cache::seal(&self.options.cache_dir);
        let started = Instant::now();
        let deadline = started + Duration::from_secs(5);
        let _ = self.send_command(Command::Close);
        let mut closed = self.wait_closed(Duration::from_secs(5));
        if !closed {
            if let Some(workers) = self.workers.get() {
                for job in workers.abandon_all() {
                    self.feed_input(Input::JobDone {
                        job,
                        result: crate::core::types::JobResult::Cancelled,
                    });
                }
                closed = self.wait_closed(Duration::from_millis(100));
            }
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(50));

        // The notifier is stopped first among listener writers; if close was
        // called from inside a callback, that callback returns on its own.
        if let Some(notifier) = self.notifier.get() {
            notifier.stop(remaining.min(LISTENER_GRACE));
        }
        if let Some(timer) = self.timer.get() {
            timer.stop();
        }
        self.track_writer
            .shutdown(remaining.min(Duration::from_millis(300)));
        if let Some(writer) = self.store_writer.get() {
            if closed {
                let _ = writer.shutdown(true, remaining.min(Duration::from_millis(300)));
            } else {
                let _ = writer.shutdown(false, Duration::ZERO);
            }
        }
        // Every job has been answered or abandoned by now, so this is only for
        // threads to leave. One stuck in cancelled work is left behind.
        if let Some(workers) = self.workers.get() {
            workers.stop_and_join(WORKER_GRACE);
        }
        let release_drained = self
            .release
            .get()
            .is_some_and(|release| release.wait_drained(remaining.min(Duration::from_millis(500))));
        if let Some(release) = self.release.get() {
            release.stop_and_join(closed && release_drained);
        }

        // The decoder is closed, and its reads are over, before the runtime
        // goes.
        self.close_preview(remaining.min(PREVIEW_GRACE));

        // A close that timed out may have left the current media in place.
        self.release_current();
        // Stop health tasks and remaining resources before the runtime goes.
        self.resources.clear();
        let proxy = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(proxy) = proxy {
            proxy.shutdown();
        }
        // The player is destroyed only after its users stopped, and before
        // leftover descriptors are closed after a timed-out close.
        self.bridge
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if !closed {
            self.resources.close_leftover_descriptors();
        }
        if let Some(runtime) = self
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            // Waiting for a runtime panics on a thread that already runs one.
            if tokio::runtime::Handle::try_current().is_ok() {
                runtime.shutdown_background();
            } else {
                runtime.shutdown_timeout(Duration::from_millis(200));
            }
        }
        // Stop the player thread if it is still running.
        if let Some(tx) = self
            .player_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            let _ = tx.send(player::PlayerMsg::Stop);
        }
        let (done_lock, done_cv) = &*self.player_done;
        let mut done = done_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let player_deadline = Instant::now() + Duration::from_millis(500);
        while !*done {
            let now = Instant::now();
            if now >= player_deadline {
                break;
            }
            let (next, _) = done_cv
                .wait_timeout(done, player_deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            done = next;
        }
        let player_done = *done;
        drop(done);
        if player_done {
            let handle = self
                .player_handle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(handle) = handle {
                let _ = handle.join();
            }
        }
        {
            let mut phase = self
                .shutdown_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *phase = ShutdownPhase::Done;
            self.shutdown_cv.notify_all();
        }
        Ok(())
    }

    pub(crate) fn run_scan_hook(&self) {
        #[cfg(test)]
        {
            let hook = self
                .test_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .scan
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    pub(crate) fn run_scan_entry_hook(&self) {
        #[cfg(test)]
        {
            let hook = self
                .test_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .scan_entry
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    pub(crate) fn run_add_sub_hook(&self) {
        #[cfg(test)]
        {
            let hook = self
                .test_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .add_sub
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    pub(crate) fn run_add_subtitle_check_hook(&self) {
        #[cfg(test)]
        {
            let hook = self
                .test_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .add_subtitle_check
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn run_health_before_connection_hook(&self) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .health_before_connection
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }

    #[cfg(test)]
    pub(crate) fn run_open_after_subscribe_hook(&self, url: &str) {
        let hook = self
            .test_hooks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .open_after_subscribe
            .clone();
        if let Some(hook) = hook {
            hook(url);
        }
    }

    pub(crate) fn run_open_before_probe_hook(&self) {
        #[cfg(test)]
        {
            let hook = self
                .test_hooks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .open_before_probe
                .clone();
            if let Some(hook) = hook {
                hook();
            }
        }
    }

    pub(crate) fn reply_error(result: Result<(), RequestError>) -> Result<(), SessionError> {
        match result {
            Ok(()) => Ok(()),
            Err(RequestError::Cancelled) => Err(SessionError::Cancelled),
            Err(RequestError::Player(message)) => {
                Err(SessionError::Player(PlayerError::Bridge(message)))
            }
            Err(RequestError::Failed(error)) => Err(map_open_error(error)),
        }
    }
}

fn map_open_error(error: OpenErrorInfo) -> SessionError {
    use velox_player::OpenErrorCategory;
    match error.category {
        OpenErrorCategory::TooLarge => SessionError::SubtitleTooLarge {
            limit: crate::subtitles::MAX_TEXT_SUBTITLE_BYTES,
        },
        OpenErrorCategory::Unsupported => SessionError::Unsupported {
            feature: error.message,
        },
        OpenErrorCategory::Interrupted => SessionError::Cancelled,
        _ => SessionError::Io(error.message),
    }
}

fn default_queue_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15)
}

impl PlayerSession {
    pub(crate) fn init(
        bridge: Arc<dyn MpvBridge>,
        listener: Arc<dyn PlayerListener>,
        options: SessionOptions,
    ) -> Result<Arc<Self>, SessionError> {
        let inner = Inner::new(bridge, listener, options)?;
        Ok(Arc::new(Self {
            inner,
            public: true,
        }))
    }

    pub(crate) fn inner(&self) -> &Arc<Inner> {
        &self.inner
    }
}
