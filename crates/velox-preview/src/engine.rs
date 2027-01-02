//! The pictures of one file: a thread that opens the decoder, runs the
//! planner's jobs on it, and keeps what comes back.

use crate::bars::{BarSurvey, BarsReport};
use crate::cache::{Film, PreviewCache, PreviewIdentity};
use crate::encode;
use crate::grabber::{FrameGrabber, GrabError, GrabOptions, GrabbedFrame, GrabberFactory};
use crate::input::PreviewInput;
use crate::lock;
use crate::outbox::{PreviewEvent, Sender, UnavailableReason};
use crate::planner::{Job, JobKind, Outcome, Planner, PlannerConfig, Playback, Show};
use std::any::Any;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use velox_protocol::source::BoxFuture;
use velox_protocol::MediaSource;

/// Failures without a single picture before the file is given up on.
const HOPELESS: u32 = 5;
const OPEN_TRIES: u32 = 3;
/// How long a search for black bars waits to try a failed open again.
const REOPEN_MS: u64 = 2_000;
/// The longest an exact frame is decoded for.
const EXACT_LIMIT: Duration = Duration::from_secs(2);

/// Looking for the black bars in the file's picture. Every frame fetched for
/// whatever reason is looked at, and the survey asks for its own.
#[derive(Clone)]
pub struct BarsJob {
    /// Kept by the caller, so another engine carries on where this one left.
    pub survey: Arc<Mutex<BarSurvey>>,
    /// Told of each new result, on the engine's thread with no lock held.
    pub report: Arc<dyn Fn(BarsReport) + Send + Sync>,
    /// Someone is waiting: do not hold back for the buffer.
    pub urgent: bool,
}

/// The file, opened for the pictures.
pub struct Opened {
    pub source: Arc<dyn MediaSource>,
    /// Without it the pictures are kept in memory only.
    pub identity: Option<PreviewIdentity>,
    /// Kept for as long as the source is read, then dropped.
    pub hold: Option<Box<dyn Any + Send>>,
    /// The file is on this device.
    pub local: bool,
}

/// Opens the file for the pictures. The token cancels it.
pub type Opener = Box<
    dyn Fn(CancellationToken) -> BoxFuture<'static, Result<Opened, GrabError>> + Send + 'static,
>;

pub struct EngineConfig {
    /// Carried by every event.
    pub open_id: u64,
    pub duration_ms: u64,
    /// The file is on this device, so there is nothing to wait for before
    /// opening it.
    pub local: bool,
    pub options: GrabOptions,
    pub cache: Option<Arc<PreviewCache>>,
    pub fetch_ahead: bool,
    pub bars: Option<BarsJob>,
}

struct Picture {
    jpeg: Arc<Vec<u8>>,
    width: u32,
    height: u32,
}

struct State {
    planner: Planner,
    pictures: BTreeMap<u64, Picture>,
    stop: bool,
    stopped: bool,
    /// Why there are no more pictures to be had. Kept ones are still shown.
    dead: Option<UnavailableReason>,
    /// Counts the drags, so a failed open is tried again on the next one.
    drags: u64,
    bars: Option<BarsJob>,
    /// Gives up the exact frame being fetched.
    exact: Option<CancellationToken>,
}

/// A survey's result and who to tell, once no lock is held.
type News = (Arc<dyn Fn(BarsReport) + Send + Sync>, BarsReport);

fn tell(news: Option<News>) {
    if let Some((report, result)) = news {
        let _ = catch_unwind(AssertUnwindSafe(|| report(result)));
    }
}

impl State {
    /// Stops the exact frame on its way once the planner has no use for it.
    fn give_up_unwanted(&mut self) {
        if self.planner.abandons() {
            if let Some(exact) = &self.exact {
                exact.cancel();
            }
        }
    }

    /// Passes what the survey wants next to the planner.
    fn plan_survey(&mut self) -> Option<News> {
        let Some(bars) = &self.bars else {
            self.planner.set_survey(None);
            return None;
        };
        let mut survey = lock(&bars.survey);
        let request = survey.next_request(self.planner.keyframes());
        self.planner.set_survey(request);
        survey.news().map(|news| (Arc::clone(&bars.report), news))
    }

    /// There are no more frames: the survey settles for what it has.
    fn give_up_survey(&mut self) -> Option<News> {
        let bars = self.bars.as_ref()?;
        let mut survey = lock(&bars.survey);
        survey.give_up();
        survey.news().map(|news| (Arc::clone(&bars.report), news))
    }
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    cancel: CancellationToken,
    events: Sender,
    open_id: u64,
    started: Instant,
}

impl Shared {
    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn show(&self, state: &State, show: Option<Show>) {
        let Some(show) = show else { return };
        if let Some(picture) = state.pictures.get(&show.time_ms) {
            self.events.send(PreviewEvent::Picture {
                open_id: self.open_id,
                for_ms: show.for_ms,
                time_ms: show.time_ms,
                jpeg: Arc::clone(&picture.jpeg),
                width: picture.width,
                height: picture.height,
            });
        }
    }

    fn unavailable(&self, reason: UnavailableReason) {
        self.events.send(PreviewEvent::Unavailable {
            open_id: self.open_id,
            reason,
        });
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, until: Option<u64>) -> MutexGuard<'a, State> {
        match until {
            Some(at) => {
                let patience = Duration::from_millis(at.saturating_sub(self.now()).max(1));
                self.changed
                    .wait_timeout(state, patience)
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0
            }
            None => self
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        }
    }
}

/// Gets and keeps the pictures of one file. Dropping it stops it.
pub struct PreviewEngine {
    shared: Arc<Shared>,
}

impl PreviewEngine {
    pub fn start(
        config: EngineConfig,
        factory: Arc<dyn GrabberFactory>,
        opener: Opener,
        runtime: Handle,
        events: Sender,
    ) -> Self {
        let mut planner = Planner::new(PlannerConfig {
            duration_ms: config.duration_ms,
            local: config.local,
            content_bytes: 0,
            fetch_ahead: config.fetch_ahead,
        });
        planner.set_survey_urgent(config.bars.as_ref().is_some_and(|bars| bars.urgent));
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                planner,
                pictures: BTreeMap::new(),
                stop: false,
                stopped: false,
                dead: None,
                drags: 0,
                bars: config.bars,
                exact: None,
            }),
            changed: Condvar::new(),
            cancel: CancellationToken::new(),
            events,
            open_id: config.open_id,
            started: Instant::now(),
        });
        let worker = Worker {
            shared: Arc::clone(&shared),
            factory,
            opener,
            runtime,
            options: config.options,
            cache: config.cache,
        };
        let spawned = thread::Builder::new()
            .name("velox-preview".into())
            .spawn(move || worker.run());
        if spawned.is_err() {
            lock(&shared.state).stopped = true;
        }
        Self { shared }
    }

    /// The finger is at `ms`. Never blocks on the file or the decoder.
    pub fn preview_at(&self, ms: u64) {
        let mut state = lock(&self.shared.state);
        if state.stop {
            return;
        }
        let began = !state.planner.dragging();
        if began {
            state.drags += 1;
        }
        let show = state.planner.drag(self.shared.now(), ms);
        self.shared.show(&state, show);
        state.give_up_unwanted();
        if began {
            if let Some(reason) = state.dead {
                self.shared.unavailable(reason);
            }
        }
        self.shared.changed.notify_all();
    }

    pub fn preview_end(&self) {
        let mut state = lock(&self.shared.state);
        state.planner.end_drag();
        state.give_up_unwanted();
        drop(state);
        self.shared.changed.notify_all();
    }

    pub fn set_playback(&self, playback: Playback) {
        lock(&self.shared.state).planner.set_playback(playback);
        self.shared.changed.notify_all();
    }

    /// Starts, or with `None` stops, looking for black bars.
    pub fn set_bars(&self, bars: Option<BarsJob>) {
        let mut state = lock(&self.shared.state);
        state
            .planner
            .set_survey_urgent(bars.as_ref().is_some_and(|bars| bars.urgent));
        state.bars = bars;
        self.shared.changed.notify_all();
    }

    pub fn set_fetch_ahead(&self, fetch_ahead: bool) {
        lock(&self.shared.state)
            .planner
            .set_fetch_ahead(fetch_ahead);
        self.shared.changed.notify_all();
    }

    /// Stops without waiting: reads fail at once and the decoder is closed on
    /// its own thread as soon as the call it is in returns.
    pub fn stop(&self) {
        lock(&self.shared.state).stop = true;
        self.shared.cancel.cancel();
        self.shared.changed.notify_all();
    }

    /// Whether the thread has let go of the decoder and the file within
    /// `patience`.
    pub fn wait_stopped(&self, patience: Duration) -> bool {
        let state = lock(&self.shared.state);
        let (state, _) = self
            .shared
            .changed
            .wait_timeout_while(state, patience, |state| !state.stopped)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.stopped
    }
}

impl Drop for PreviewEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    shared: Arc<Shared>,
    factory: Arc<dyn GrabberFactory>,
    opener: Opener,
    runtime: Handle,
    options: GrabOptions,
    cache: Option<Arc<PreviewCache>>,
}

/// What an open decoder needs, closed in the right order when dropped.
struct Decoder {
    grabber: Arc<dyn FrameGrabber>,
    input: Arc<PreviewInput>,
    _hold: Option<Box<dyn Any + Send>>,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = catch_unwind(AssertUnwindSafe(|| self.grabber.close()));
    }
}

/// Marks the engine stopped however its thread ends.
struct Ended(Arc<Shared>);

impl Drop for Ended {
    fn drop(&mut self) {
        lock(&self.0.state).stopped = true;
        self.0.changed.notify_all();
    }
}

impl Worker {
    fn run(self) {
        let _ended = Ended(Arc::clone(&self.shared));
        let mut film = None;
        let mut tries = 0;
        loop {
            // Not while the film is still finding its feet on the network.
            let drags = {
                let mut state = lock(&self.shared.state);
                loop {
                    if state.stop {
                        return;
                    }
                    if state.planner.may_open() {
                        break state.drags;
                    }
                    state = self.shared.wait(state, None);
                }
            };
            match self.open(&mut film) {
                Ok(decoder) => return self.serve(&decoder, film),
                Err(GrabError::Cancelled) => return,
                Err(error) => {
                    tries += 1;
                    let unsupported = error == GrabError::Unsupported;
                    let reason = if unsupported {
                        UnavailableReason::Unsupported
                    } else {
                        UnavailableReason::ReadFailed
                    };
                    let mut state = lock(&self.shared.state);
                    if state.planner.dragging() {
                        self.shared.unavailable(reason);
                    }
                    if unsupported || tries >= OPEN_TRIES {
                        state.dead = Some(reason);
                        return self.only_kept(state);
                    }
                    // Again on the next drag, or in a moment for a survey.
                    let again = self.shared.now() + REOPEN_MS;
                    while !state.stop && state.drags == drags {
                        let timed = state.bars.is_some().then_some(again);
                        if timed.is_some_and(|at| self.shared.now() >= at) {
                            break;
                        }
                        state = self.shared.wait(state, timed);
                    }
                    if state.stop {
                        return;
                    }
                }
            }
        }
    }

    /// Waits for the end; the finger is served from what is kept.
    fn only_kept<'a>(&'a self, mut state: MutexGuard<'a, State>) {
        while !state.stop {
            if let Some(news) = state.give_up_survey() {
                drop(state);
                tell(Some(news));
                state = lock(&self.shared.state);
                continue;
            }
            state = self.shared.wait(state, None);
        }
    }

    fn open(&self, film: &mut Option<Film>) -> Result<Decoder, GrabError> {
        // First: without a decoder there is no reason to open the file.
        let grabber = self.factory.create()?;
        let cancel = self.shared.cancel.clone();
        let opened = self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(GrabError::Cancelled),
                opened = (self.opener)(cancel.clone()) => opened,
            }
        })?;
        if film.is_none() {
            *film = self.load_kept(opened.identity.as_ref());
        }
        let input = Arc::new(PreviewInput::new(
            Arc::clone(&opened.source),
            self.runtime.clone(),
            self.shared.cancel.clone(),
        ));
        lock(&self.shared.state)
            .planner
            .set_size_and_place(input.len(), opened.local);
        let decoder = Decoder {
            grabber,
            input,
            _hold: opened.hold,
        };
        let info = catch_unwind(AssertUnwindSafe(|| {
            decoder
                .grabber
                .open(Arc::clone(&decoder.input), self.options)
        }))
        .unwrap_or_else(|_| Err(GrabError::Failed("decoder panicked".into())))?;
        lock(&self.shared.state)
            .planner
            .set_keyframes(info.keyframes_ms);
        Ok(decoder)
    }

    fn load_kept(&self, identity: Option<&PreviewIdentity>) -> Option<Film> {
        let mut film = self.cache.as_ref()?.film(identity?);
        let kept = film.load();
        let mut state = lock(&self.shared.state);
        for picture in kept {
            state.planner.add_picture(picture.time_ms, picture.until_ms);
            state.pictures.insert(
                picture.time_ms,
                Picture {
                    jpeg: Arc::new(picture.jpeg),
                    width: picture.width,
                    height: picture.height,
                },
            );
        }
        let show = state.planner.offer();
        self.shared.show(&state, show);
        Some(film)
    }

    fn serve(&self, decoder: &Decoder, mut film: Option<Film>) {
        let mut got_any = false;
        let mut failures = 0;
        loop {
            let (job, news, token) = {
                let mut state = lock(&self.shared.state);
                loop {
                    if state.stop {
                        return;
                    }
                    let news = state.plan_survey();
                    if news.is_some() {
                        break (None, news, CancellationToken::new());
                    }
                    let now = self.shared.now();
                    if let Some(job) = state.planner.next_job(now) {
                        let token = CancellationToken::new();
                        state.exact = (job.kind == JobKind::Exact).then(|| token.clone());
                        break (Some(job), None, token);
                    }
                    let wake = state.planner.wake_at(now);
                    state = self.shared.wait(state, wake);
                }
            };
            tell(news);
            let Some(job) = job else { continue };
            let deadline = (job.kind == JobKind::Exact).then(|| Instant::now() + EXACT_LIMIT);
            let grabbed = self.grab(decoder, job, token.clone(), deadline);
            if !matches!(grabbed, Err(GrabError::Cancelled)) && job.kind == JobKind::Survey {
                if let Some(bars) = &lock(&self.shared.state).bars {
                    lock(&bars.survey).looked(job.request.ms());
                }
            }
            match grabbed {
                Ok((frame, jpeg, bytes)) => {
                    got_any = true;
                    self.keep(decoder, &mut film, frame, jpeg, bytes);
                }
                Err(GrabError::Cancelled) if self.shared.cancel.is_cancelled() => return,
                // Given up on purpose, which is no failure.
                Err(GrabError::Cancelled) if job.kind == JobKind::Exact => {
                    let outcome = if token.is_cancelled() {
                        Outcome::Cancelled
                    } else {
                        Outcome::TimedOut
                    };
                    let mut state = lock(&self.shared.state);
                    let show = state.planner.finished(self.shared.now(), outcome);
                    self.shared.show(&state, show);
                }
                Err(_) => {
                    failures += 1;
                    let mut state = lock(&self.shared.state);
                    let show = state.planner.finished(self.shared.now(), Outcome::Failed);
                    self.shared.show(&state, show);
                    if !got_any && failures >= HOPELESS {
                        state.dead = Some(UnavailableReason::Unsupported);
                        if state.planner.dragging() {
                            self.shared.unavailable(UnavailableReason::Unsupported);
                        }
                        return self.only_kept(state);
                    }
                }
            }
        }
    }

    fn grab(
        &self,
        decoder: &Decoder,
        job: Job,
        token: CancellationToken,
        deadline: Option<Instant>,
    ) -> Result<(GrabbedFrame, Vec<u8>, u64), GrabError> {
        decoder.input.begin_grab(token, deadline);
        let result = catch_unwind(AssertUnwindSafe(|| decoder.grabber.grab(job.request)))
            .unwrap_or_else(|_| Err(GrabError::Failed("decoder panicked".into())));
        let bytes = decoder
            .input
            .end_grab(result.is_ok() && job.kind != JobKind::Exact);
        let frame = result?;
        let jpeg =
            encode::jpeg(&frame).ok_or_else(|| GrabError::Failed("unusable picture".into()))?;
        Ok((frame, jpeg, bytes))
    }

    fn keep(
        &self,
        decoder: &Decoder,
        film: &mut Option<Film>,
        frame: GrabbedFrame,
        jpeg: Vec<u8>,
        bytes: u64,
    ) {
        let survey = lock(&self.shared.state)
            .bars
            .as_ref()
            .map(|bars| Arc::clone(&bars.survey));
        if let Some(survey) = survey {
            lock(&survey).add(frame.time_ms, frame.width, frame.height, &frame.bgra);
        }
        let jpeg = Arc::new(jpeg);
        let line_speed = decoder.input.line_speed();
        let until = {
            let mut state = lock(&self.shared.state);
            state.pictures.insert(
                frame.time_ms,
                Picture {
                    jpeg: Arc::clone(&jpeg),
                    width: frame.width,
                    height: frame.height,
                },
            );
            let show = state.planner.finished(
                self.shared.now(),
                Outcome::Got {
                    time_ms: frame.time_ms,
                    bytes,
                    line_speed,
                },
            );
            self.shared.show(&state, show);
            state.planner.answers_until(frame.time_ms)
        };
        if let (Some(film), Some(until)) = (film, until) {
            film.store(frame.time_ms, until, &jpeg);
        }
    }
}
