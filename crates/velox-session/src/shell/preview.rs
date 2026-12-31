//! Seek bar pictures: when the decoder for them is opened and let go.
//!
//! An engine lives as long as one resolved media is current. It reads a second
//! opening of the file, so the player's own reads go on undisturbed.
//!
//! The same engine finds the black bars in the picture. With the seek bar
//! pictures off, one is opened for that alone and closed when it has an answer.
//!
//! The lock here is taken with or without the core lock held, and nothing that
//! holds it calls into the core.

use super::{CoreState, Handle, Inner};
use crate::core::types::{Input, MediaId};
use crate::core::PreviewFacts;
use crate::session::{MediaLocation, PlayerSession, ResolvedMedia, SessionError};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};
use velox_preview::bars::{BarSurvey, BarsReport};
use velox_preview::{
    BarsJob, EngineConfig, GrabError, GrabOptions, GrabberFactory, Opened, Opener, Outbox,
    Playback, PreviewCache, PreviewEngine, PreviewEvent, PreviewIdentity, PreviewListener, Quiet,
    Sender, UnavailableReason,
};
use velox_protocol::{LocalFileSource, MediaSource};

/// How long a switch waits for the listener to finish with the old file.
const LISTENER_PATIENCE: Duration = Duration::from_millis(200);

/// What the platform brings for the pictures.
pub struct PreviewSetup {
    pub factory: Arc<dyn GrabberFactory>,
    pub listener: Arc<dyn PreviewListener>,
    pub options: GrabOptions,
}

/// What the user and the device allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPolicy {
    pub enabled: bool,
    /// Off on a mobile network, on low power or when the device is hot. The
    /// picture under the finger is fetched all the same.
    pub fetch_ahead: bool,
}

impl Default for PreviewPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            fetch_ahead: true,
        }
    }
}

#[derive(Default)]
pub(crate) struct Slot {
    /// Set while there is a setup, so that sessions without one do no work.
    on: AtomicBool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    setup: Option<Active>,
    /// The frame decoder for finding black bars when there is no `setup`.
    search: Option<Arc<dyn GrabberFactory>>,
    running: Option<Running>,
    policy: PreviewPolicy,
    facts: Option<PreviewFacts>,
    /// What playback could not tell: why the media has no pictures.
    transcoded: bool,
    finger: Option<u64>,
    in_background: bool,
    /// Back from the background: this media waits to be asked for.
    on_demand: Option<MediaId>,
    /// The search for black bars in the current media, kept across engines.
    survey: Option<(MediaId, Arc<Mutex<BarSurvey>>)>,
    /// Cutting was switched on while this media played: someone is waiting.
    urgent: Option<MediaId>,
}

struct Active {
    factory: Arc<dyn GrabberFactory>,
    options: GrabOptions,
    outbox: Outbox,
}

struct Running {
    engine: PreviewEngine,
    media: MediaId,
    open_id: u64,
    /// Opened to find black bars only: it shows nothing.
    bars_only: bool,
    /// What it was last told about the search: looking, and in a hurry.
    search: (bool, bool),
}

impl State {
    /// Takes in the newest facts.
    fn see(&mut self, facts: Option<PreviewFacts>) {
        if let (Some(before), Some(now)) = (self.facts, facts) {
            if before.media == now.media && before.ready && !before.crop_bars && now.crop_bars {
                self.urgent = Some(now.media);
            }
        }
        if facts.is_some_and(|facts| !facts.crop_bars) {
            self.urgent = None;
        }
        self.facts = facts;
    }

    /// The engine that shows pictures, when one is running.
    fn pictures(&self) -> Option<&Running> {
        self.running.as_ref().filter(|running| !running.bars_only)
    }

    fn retire(&mut self) -> Retired {
        let running = self.running.take()?;
        let quiet = self
            .setup
            .as_ref()
            .filter(|_| !running.bars_only)
            .map(|active| active.outbox.retire());
        running.engine.stop();
        Some((quiet, running.engine))
    }
}

/// An engine that was stopped, to be waited for without any lock held.
pub(super) type Retired = Option<(Option<Quiet>, PreviewEngine)>;

/// Returns once the listener is done with a retired file.
pub(super) fn settle(retired: Retired) {
    if let Some((Some(quiet), _engine)) = retired {
        quiet.wait(LISTENER_PATIENCE);
    }
}

fn lock(slot: &Slot) -> MutexGuard<'_, State> {
    slot.state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn locked(survey: &Mutex<BarSurvey>) -> MutexGuard<'_, BarSurvey> {
    survey
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Names a file for as long as it is unchanged, to keep its black bars for the
/// session when the library does not hold it.
pub(super) fn bars_key(media: &ResolvedMedia) -> Option<String> {
    let identity = match &media.location {
        MediaLocation::LocalPath(path) => media
            .preview_identity
            .clone()
            .or_else(|| local_identity(path)),
        #[cfg(unix)]
        MediaLocation::Fd { fd, .. } => {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::File::from(fd.try_clone().ok()?).metadata().ok()?;
            Some(PreviewIdentity {
                source: "local".into(),
                path: format!("fd:{}:{}", meta.dev(), meta.ino()),
                size: meta.len(),
                modified: Some(meta.mtime()),
            })
        }
        _ => media.preview_identity.clone(),
    }?;
    Some(format!(
        "{}\n{}\n{}\n{:?}",
        identity.source, identity.path, identity.size, identity.modified
    ))
}

fn playback(facts: &PreviewFacts) -> Playback {
    Playback {
        position_ms: facts.position_ms,
        buffered_ahead_ms: facts
            .buffered_ms
            .map(|end| end.saturating_sub(facts.position_ms)),
        buffered_to_end: facts
            .buffered_ms
            .zip(facts.duration_ms)
            .is_some_and(|(end, duration)| end + 1_000 >= duration),
    }
}

impl Inner {
    /// Follows the core's current media. Run after each core step.
    pub(super) fn follow_preview(&self, state: &CoreState) -> Retired {
        if !self.preview.on.load(Ordering::SeqCst) {
            return None;
        }
        let facts = state.core.preview_facts();
        let mut preview = lock(&self.preview);
        preview.see(facts);
        self.apply_preview(state, &mut preview)
    }

    /// Where an engine's news about black bars goes.
    fn bars_reporter(&self, media: MediaId) -> Arc<dyn Fn(BarsReport) + Send + Sync> {
        let inner = self.self_weak();
        Arc::new(move |report| {
            if let Some(inner) = inner.upgrade() {
                inner.feed_input(Input::Bars { media, report });
            }
        })
    }

    /// No frame can be had for the search: it ends with what it has.
    fn give_up_search(&self, media: MediaId, survey: &Mutex<BarSurvey>) {
        let news = {
            let mut survey = locked(survey);
            survey.give_up();
            survey.news()
        };
        if let Some(news) = news {
            let report = self.bars_reporter(media);
            // Not from here: the core's lock may be held.
            self.runtime_handle.spawn_blocking(move || report(news));
        }
    }

    /// Starts, feeds or stops the engine to match the facts.
    fn apply_preview(&self, core: &CoreState, state: &mut State) -> Retired {
        let facts = state.facts;
        let usable = facts.filter(|f| f.ready && f.has_video && f.seekable);
        // The search for this media's bars, when they are to be cut.
        let survey = usable.filter(|f| f.crop_bars).and_then(|f| {
            let duration_ms = f.duration_ms?;
            match &state.survey {
                Some((media, survey)) if *media == f.media => Some(Arc::clone(survey)),
                _ => {
                    let survey = Arc::new(Mutex::new(match f.bars {
                        Some(bars) => BarSurvey::remembered(bars),
                        None => BarSurvey::new(duration_ms),
                    }));
                    state.survey = Some((f.media, Arc::clone(&survey)));
                    Some(survey)
                }
            }
        });
        let searching = survey.as_ref().is_some_and(|s| !locked(s).is_over());
        let asked = state.finger.is_some();
        let shows = state.setup.is_some()
            && state.policy.enabled
            && facts.is_some_and(|f| state.on_demand != Some(f.media) || asked);

        let stale = state.running.as_ref().is_some_and(|running| {
            state.in_background
                || !facts.is_some_and(|f| f.media == running.media && f.open_id == running.open_id)
                || match running.bars_only {
                    true => !searching || shows,
                    false => !state.policy.enabled,
                }
        });
        let retired = if stale { state.retire() } else { None };
        let Some(facts) = facts else {
            state.transcoded = false;
            return retired;
        };
        let search = (survey.is_some(), state.urgent == Some(facts.media));
        let job = survey.as_ref().map(|survey| BarsJob {
            survey: Arc::clone(survey),
            report: self.bars_reporter(facts.media),
            urgent: search.1,
        });
        if let Some(running) = &mut state.running {
            running.engine.set_playback(playback(&facts));
            if running.search != search {
                running.search = search;
                running.engine.set_bars(job);
            }
            return retired;
        }
        if state.in_background || usable.is_none() || !(shows || searching) {
            return retired;
        }
        let (Some(duration_ms), Some(media)) =
            (facts.duration_ms, self.resources.media(facts.media))
        else {
            return retired;
        };
        state.transcoded = media.transcoded;
        let factory = state
            .setup
            .as_ref()
            .map(|active| Arc::clone(&active.factory))
            .or_else(|| state.search.clone());
        let opening = match (factory, core.core.current_resolver()) {
            (Some(factory), Some(resolver)) if !media.transcoded => self
                .preview_opener(&media, resolver)
                .map(|opening| (factory, opening)),
            _ => None,
        };
        let Some((factory, (opener, local))) = opening else {
            if let Some(survey) = survey.filter(|_| searching) {
                self.give_up_search(facts.media, &survey);
            }
            return retired;
        };
        let engine = PreviewEngine::start(
            EngineConfig {
                open_id: facts.open_id,
                duration_ms,
                local,
                options: state
                    .setup
                    .as_ref()
                    .map_or_else(GrabOptions::default, |active| active.options),
                cache: shows.then(|| self.preview_cache()),
                fetch_ahead: shows && state.policy.fetch_ahead,
                bars: job,
            },
            factory,
            opener,
            self.runtime_handle.clone(),
            match &state.setup {
                Some(active) if shows => active.outbox.sender(),
                _ => Sender::nowhere(),
            },
        );
        engine.set_playback(playback(&facts));
        if let Some(finger) = state.finger.filter(|_| shows) {
            engine.preview_at(finger);
        }
        state.running = Some(Running {
            engine,
            media: facts.media,
            open_id: facts.open_id,
            bars_only: !shows,
            search,
        });
        retired
    }

    /// How the engine gets the file, and whether it is on this device.
    fn preview_opener(&self, media: &ResolvedMedia, resolver: Handle) -> Option<(Opener, bool)> {
        // A descriptor may be given out once; read a copy of the one in use.
        #[cfg(unix)]
        if let MediaLocation::Fd { fd, .. } = &media.location {
            let file = Arc::new(std::fs::File::from(fd.try_clone().ok()?));
            let opener: Opener = Box::new(move |_| {
                let file = file.try_clone();
                Box::pin(async move { open_descriptor(file.map_err(|_| GrabError::Read)?) })
            });
            return Some((opener, true));
        }
        let local = !matches!(media.location, MediaLocation::Source { .. });
        let opener: Opener = Box::new(move |cancel| {
            let resolver = Arc::clone(&resolver);
            Box::pin(async move {
                let resolved =
                    resolver
                        .resolve_beside(cancel)
                        .await
                        .map_err(|error| match error {
                            SessionError::Cancelled | SessionError::Closed => GrabError::Cancelled,
                            SessionError::Unsupported { .. } => GrabError::Unsupported,
                            _ => GrabError::Read,
                        })?;
                open_resolved(resolved).await
            })
        });
        Some((opener, local))
    }

    fn preview_cache(&self) -> Arc<PreviewCache> {
        Arc::clone(
            self.preview_cache
                .get_or_init(|| PreviewCache::new(&self.options.cache_dir)),
        )
    }

    pub(super) fn background_preview(&self) {
        let retired = {
            let mut state = lock(&self.preview);
            state.in_background = true;
            state.finger = None;
            state.retire()
        };
        settle(retired);
    }

    pub(super) fn foreground_preview(&self) {
        let mut state = lock(&self.preview);
        if state.in_background {
            state.in_background = false;
            state.on_demand = state.facts.map(|facts| facts.media);
        }
    }

    /// Lets the pictures go for good.
    pub(super) fn close_preview(&self, patience: Duration) {
        self.preview.on.store(false, Ordering::SeqCst);
        let (retired, setup) = {
            let mut state = lock(&self.preview);
            state.search = None;
            (state.retire(), state.setup.take())
        };
        if let Some((quiet, engine)) = retired {
            if let Some(quiet) = quiet {
                quiet.wait(LISTENER_PATIENCE.min(patience));
            }
            engine.wait_stopped(patience);
        }
        drop(setup);
    }
}

/// The reason there is nothing to show, for media that has started.
fn unavailable(facts: &PreviewFacts, transcoded: bool) -> Option<UnavailableReason> {
    if !facts.ready {
        None
    } else if !facts.has_video {
        Some(UnavailableReason::AudioOnly)
    } else if !facts.seekable {
        Some(UnavailableReason::NotSeekable)
    } else if facts.duration_ms.is_none() {
        Some(UnavailableReason::UnknownDuration)
    } else {
        transcoded.then_some(UnavailableReason::Transcoding)
    }
}

impl PlayerSession {
    /// Turns seek bar pictures on with `setup`, or off with `None`.
    ///
    /// The decoder of the current media is opened in the background once the
    /// first frame is out; a file that streams waits for some buffer first.
    pub fn set_preview(&self, setup: Option<PreviewSetup>) -> Result<(), SessionError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(SessionError::Closed);
        }
        let (old, retired) = {
            // The core lock first: what is current must not change meanwhile.
            let core = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state = lock(&self.inner.preview);
            let retired = state.retire();
            let old = state.setup.take();
            state.setup = setup.map(|setup| Active {
                factory: setup.factory,
                options: setup.options,
                outbox: Outbox::new(setup.listener),
            });
            state.finger = None;
            self.inner.preview.on.store(
                state.setup.is_some() || state.search.is_some(),
                Ordering::SeqCst,
            );
            state.see(core.core.preview_facts());
            self.inner.apply_preview(&core, &mut state);
            (old, retired)
        };
        settle(retired);
        drop(old);
        Ok(())
    }

    /// Gives the session a frame decoder to find black bars with, for while
    /// there are no seek bar pictures. Without either, nothing is cut that
    /// was not found before.
    pub fn set_bar_search(&self, factory: Arc<dyn GrabberFactory>) {
        if self.inner.closed.load(Ordering::SeqCst) {
            return;
        }
        let core = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state = lock(&self.inner.preview);
        state.search = Some(factory);
        self.inner.preview.on.store(true, Ordering::SeqCst);
        state.see(core.core.preview_facts());
        self.inner.apply_preview(&core, &mut state);
    }

    /// The finger is at `position_ms` on the seek bar. Never blocks on the
    /// file; pictures arrive at the listener.
    pub fn preview_at(&self, position_ms: u64) {
        let slot = &self.inner.preview;
        if !slot.on.load(Ordering::SeqCst) {
            return;
        }
        let mut state = lock(slot);
        let began = state.finger.replace(position_ms).is_none();
        if state.in_background {
            return;
        }
        if let Some(running) = state.pictures() {
            running.engine.preview_at(position_ms);
            return;
        }
        // Not open yet, or nothing to open: the core has to be asked.
        drop(state);
        let core = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state = lock(slot);
        state.see(core.core.preview_facts());
        let retired = self.inner.apply_preview(&core, &mut state);
        // Only a search's engine can go here, and it has no listener.
        drop(retired);
        let (Some(facts), Some(active)) = (state.facts, state.setup.as_ref()) else {
            return;
        };
        if state.pictures().is_some() || !began {
            return;
        }
        let reason = if state.policy.enabled {
            unavailable(&facts, state.transcoded)
        } else {
            Some(UnavailableReason::Disabled)
        };
        if let Some(reason) = reason {
            active.outbox.sender().send(PreviewEvent::Unavailable {
                open_id: facts.open_id,
                reason,
            });
        }
    }

    /// The finger was lifted.
    pub fn preview_end(&self) {
        let mut state = lock(&self.inner.preview);
        state.finger = None;
        if let Some(running) = state.pictures() {
            running.engine.preview_end();
        }
    }

    pub fn set_preview_policy(&self, policy: PreviewPolicy) {
        let retired = {
            let core = self
                .inner
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut state = lock(&self.inner.preview);
            state.policy = policy;
            if let Some(running) = state.pictures() {
                running.engine.set_fetch_ahead(policy.fetch_ahead);
            }
            state.see(core.core.preview_facts());
            self.inner.apply_preview(&core, &mut state)
        };
        settle(retired);
    }

    /// Bytes the kept pictures take on disk.
    pub fn preview_cache_size(&self) -> u64 {
        self.inner.preview_cache().size()
    }

    pub fn clear_preview_cache(&self) {
        self.inner.preview_cache().clear();
    }

    /// Removes the kept pictures of the files of one source, named as in their
    /// [`PreviewIdentity`].
    pub fn remove_preview_source(&self, source: &str) {
        self.inner.preview_cache().remove_source(source);
    }
}

#[cfg(unix)]
fn open_descriptor(file: std::fs::File) -> Result<Opened, GrabError> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|_| GrabError::Read)?;
    let identity = PreviewIdentity {
        source: "local".into(),
        path: format!("fd:{}:{}", meta.dev(), meta.ino()),
        size: meta.len(),
        modified: Some(meta.mtime()),
    };
    let source = LocalFileSource::from_file(file).map_err(|_| GrabError::Unsupported)?;
    Ok(Opened {
        source: Arc::new(source),
        identity: Some(identity),
        hold: None,
        local: true,
    })
}

async fn open_resolved(resolved: ResolvedMedia) -> Result<Opened, GrabError> {
    let hold = resolved
        .take_hold()
        .map(|hold| Box::new(hold) as Box<dyn std::any::Any + Send>);
    let mut identity = resolved.preview_identity.clone();
    let (source, local): (Arc<dyn MediaSource>, bool) = match resolved.location {
        MediaLocation::LocalPath(path) => {
            let source = LocalFileSource::open(&path)
                .await
                .map_err(|_| GrabError::Read)?;
            identity = identity.or_else(|| local_identity(&path));
            (Arc::new(source), true)
        }
        MediaLocation::Source { source, .. } => (source, false),
        MediaLocation::Fd { .. } => return Err(GrabError::Unsupported),
    };
    if let Some(identity) = &mut identity {
        identity.size = source.content_length();
    }
    Ok(Opened {
        source,
        identity,
        hold,
        local,
    })
}

fn local_identity(path: &Path) -> Option<PreviewIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(PreviewIdentity {
        source: "local".into(),
        path: path.to_string_lossy().into_owned(),
        size: meta.len(),
        modified: i64::try_from(modified.as_secs()).ok(),
    })
}
