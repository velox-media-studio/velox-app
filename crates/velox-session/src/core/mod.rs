//! The playback session as one pure state machine.
//!
//! [`SessionCore`] owns every piece of session state and has no threads, locks,
//! I/O, or clock. The shell feeds it [`Input`]s and carries out the returned
//! [`Effect`]s in order. See `docs/design/playback-session.md`.

mod adjust;
mod attempt;
mod audio_files;
pub mod bridge;
mod commands;
mod end;
mod memory;
pub(crate) mod order;
mod player;
mod progress;
pub mod props;
pub(crate) mod refill;
mod sleep;
pub(crate) mod subtitle_rules;
mod subtitles;
mod track_match;
pub mod types;
mod view;
pub(crate) use view::PreviewFacts;
mod waiting;

#[cfg(test)]
mod tests;

pub use props::Prop;
pub use types::*;

use adjust::Adjust;
use attempt::{Attempt, Held, JobRecord, PlayerFile, Prefetch, Unsettled};
use order::QueueOrder;
use player::{Dial, Sent};
use progress::Saves;
use sleep::Sleep;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use velox_player::{AfterPlayback, PlayerConfig, PlayerState, QueueState};

/// Tunables fixed for the lifetime of a session.
#[derive(Debug, Clone)]
pub struct CoreOptions {
    /// Time between progress saves while playing.
    pub progress_interval_ms: u64,
    /// Companion subtitles added automatically per video.
    pub companion_limit: usize,
    pub shuffle_seed: u64,
}

impl Default for CoreOptions {
    fn default() -> Self {
        Self {
            progress_interval_ms: 10_000,
            companion_limit: crate::subtitles::MAX_COMPANION_SUBTITLES,
            shuffle_seed: 0,
        }
    }
}

/// What became of an open, once that is known.
pub(crate) enum OpenOutcome {
    /// The player took the file.
    Loaded,
    Failed(velox_player::OpenErrorInfo),
    /// Something else was opened, or playback was stopped.
    Superseded,
}

/// All state of a playback session. `R` is an opaque, cheaply cloned handle to
/// whatever can resolve a queue item.
pub struct SessionCore<R> {
    options: CoreOptions,
    config: PlayerConfig,
    now: u64,
    last_id: u64,
    /// Counts explicit opens.
    open_id: u64,
    out: Vec<Effect<R>>,
    discarded: Vec<R>,

    // What the user wants, across files.
    paused: Dial<bool>,
    speed: Dial<f64>,
    muted: Dial<bool>,
    video: Dial<bool>,
    volume: f64,
    volume_sent: f64,
    /// `cache-pause-wait` as last written, in milliseconds.
    wait_sent: u64,
    adjust: Adjust,
    sleep: Sleep,
    order: QueueOrder<CoreItem<R>>,
    after: AfterPlayback,
    finished: bool,
    close_requested: bool,
    /// When the last replay or automatic advance started.
    last_auto_start: Option<u64>,

    // The file being opened or played, and preparations for the next one.
    attempt: Option<Attempt<R>>,
    prefetch: Option<Prefetch>,
    prefetch_failed: Option<String>,

    // Work outside the core that has not reported back.
    jobs: BTreeMap<JobId, JobRecord>,
    probe: Option<JobId>,
    /// What the shell was last told about holding subtitle downloads.
    subtitles_held: bool,
    sent: BTreeMap<CommandId, Sent>,
    refused_options: BTreeSet<String>,
    saves: Saves,

    // What the player holds, as of the last queued command.
    subtitles_hidden: bool,
    player_file: PlayerFile,
    player_entry: Option<i64>,
    last_file_command: Option<CommandId>,
    loads_unanswered: u32,
    /// Signals that arrived while a load had no entry number yet.
    early: VecDeque<PlayerSignal>,
    stream_entry: Option<i64>,
    held: Vec<Held>,
    unsettled: Vec<Unsettled>,
    last_fence: u64,

    timer: Option<u64>,
    published: PlayerState,
    published_position: (u64, Option<u64>),
    position_published_at: u64,
    dirty: bool,
    queue_dirty: bool,
    position_moved: bool,
    force_position: bool,
    queue_view: Option<QueueState>,

    closing: bool,
    closed: bool,
}

impl<R: Clone> SessionCore<R> {
    /// Creates an idle core. The shell must already have applied
    /// `config.to_mpv_options()` to the player.
    pub fn new(config: PlayerConfig, options: CoreOptions) -> Self {
        let order = QueueOrder::new(options.shuffle_seed);
        Self {
            adjust: Adjust::new(&config),
            options,
            config,
            now: 0,
            last_id: 0,
            open_id: 0,
            out: Vec::new(),
            discarded: Vec::new(),
            paused: Dial::new(false),
            speed: Dial::new(1.0),
            muted: Dial::new(false),
            video: Dial::new(true),
            volume: 100.0,
            volume_sent: 100.0,
            wait_sent: refill::PLAIN_WAIT_MS,
            sleep: Sleep::default(),
            order,
            after: AfterPlayback::Next,
            finished: false,
            close_requested: false,
            last_auto_start: None,
            attempt: None,
            prefetch: None,
            prefetch_failed: None,
            jobs: BTreeMap::new(),
            probe: None,
            sent: BTreeMap::new(),
            refused_options: BTreeSet::new(),
            saves: Saves::default(),
            subtitles_hidden: false,
            player_file: PlayerFile::None,
            player_entry: None,
            last_file_command: None,
            loads_unanswered: 0,
            early: VecDeque::new(),
            stream_entry: None,
            held: Vec::new(),
            unsettled: Vec::new(),
            last_fence: 0,
            timer: None,
            published: PlayerState::default(),
            published_position: (0, None),
            position_published_at: 0,
            dirty: false,
            queue_dirty: false,
            position_moved: false,
            force_position: false,
            queue_view: None,
            closing: false,
            subtitles_held: false,
            closed: false,
        }
    }

    /// Validates and runs a command. An error means nothing changed.
    pub fn command(
        &mut self,
        now_ms: u64,
        command: Command<R>,
    ) -> Result<Vec<Effect<R>>, CommandError> {
        self.check(&command)?;
        Ok(self.handle(now_ms, Input::Command(command)))
    }

    /// Applies one input and returns what the shell must do, in order. A
    /// command that [`Self::check`] refuses is ignored.
    pub fn handle(&mut self, now_ms: u64, input: Input<R>) -> Vec<Effect<R>> {
        self.now = self.now.max(now_ms);
        self.expire_sleep();
        match input {
            Input::Command(command) => {
                if self.check(&command).is_ok() {
                    self.run_command(command);
                }
            }
            Input::PlayerReply { id, result } => self.on_player_reply(id, result),
            Input::Player(signal) => {
                self.early.push_back(signal);
                self.compact_early();
                self.drain_signals();
            }
            Input::JobDone { job, result } => self.on_job_done(job, result),
            Input::ProgressSaved { file_id, seq, ok } => self.on_progress_saved(file_id, seq, ok),
            Input::SourceHealth {
                registration,
                health,
            } => self.on_source_health(registration, health),
            Input::ProxyRebound => self.on_proxy_rebound(),
            Input::Bars { media, report } => self.on_bars(media, report),
            Input::Timer => {}
        }
        self.settle();
        std::mem::take(&mut self.out)
    }

    /// Brings everything derived from the state up to date: player settings,
    /// waiting work, the timer, and the published state.
    fn settle(&mut self) {
        self.expire_sleep();
        self.pump_held_seek();
        self.check_pending_seek();
        self.check_pending_end();
        self.check_unseen();
        self.check_end_wait();
        self.check_waiting();
        self.pump_subtitles();
        self.pace_subtitles();
        self.pump_prefetch();
        self.sync_player();
        self.complete_bars();
        self.sync_adjust();
        self.answer_flushes();
        self.publish();
        self.refresh_timer();
        if !self.discarded.is_empty() {
            let discarded = std::mem::take(&mut self.discarded);
            self.emit(Effect::Discard(discarded));
        }
        if self.closing && !self.closed && self.is_drained() {
            self.closed = true;
            self.emit(Effect::Closed);
        }
    }

    /// The library record of the open being worked on or playing.
    pub fn current_file_id(&self) -> Option<u64> {
        self.attempt.as_ref()?.origin.file_id
    }

    /// The state shown to the user. Reflects every accepted command at once.
    pub fn state(&self) -> PlayerState {
        self.derive()
    }

    /// The number of the latest explicit open.
    pub fn open_id(&self) -> u64 {
        self.open_id
    }

    pub fn queue_mode(&self) -> velox_player::QueueMode {
        self.order.mode
    }

    /// The listed items in order, with the handles they were given.
    pub fn queue_items(&self) -> (u64, &[CoreItem<R>]) {
        (self.order.revision, &self.order.items)
    }

    pub fn is_closed(&self) -> bool {
        self.closing
    }

    /// Whether the file ended and the next automatic start is still due.
    #[cfg(test)]
    pub(crate) fn waiting_to_start(&self) -> bool {
        self.attempt.as_ref().is_some_and(|a| a.end_wait.is_some())
    }

    #[cfg(test)]
    pub(crate) fn player_commands_pending(&self) -> bool {
        !self.sent.is_empty()
    }

    fn emit(&mut self, effect: Effect<R>) {
        self.out.push(effect);
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn release(&mut self, resource: Resource) {
        self.emit(Effect::Release(resource));
    }

    fn reply(&mut self, request: RequestId, result: Result<(), RequestError>) {
        self.emit(Effect::Reply { request, result });
    }

    /// Nothing outside the core is running, owned, or owed an answer.
    /// Whether a job or a player command is still out.
    #[cfg(test)]
    pub(crate) fn has_work_in_flight(&self) -> bool {
        !self.jobs.is_empty() || self.player_commands_pending()
    }

    fn is_drained(&self) -> bool {
        self.jobs.is_empty()
            && self.sent.is_empty()
            && self.held.is_empty()
            && self.unsettled.is_empty()
            && self.saves.is_idle()
    }

    fn refresh_timer(&mut self) {
        let seek_check = self
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.seek.as_ref()?.check_at);
        let end_recheck = self
            .attempt
            .as_ref()
            .and_then(|attempt| Some(attempt.end_recheck?.at));
        let end_wait = self.attempt.as_ref().and_then(|attempt| attempt.end_wait);
        let waiting = self.next_waiting_check();
        let tick = self.next_sleep_tick();
        let unseen = self.attempt.as_ref().and_then(Attempt::seen_deadline);
        let adjust = self.next_adjust_check();
        let next = [
            tick,
            seek_check,
            end_recheck,
            end_wait,
            waiting,
            unseen,
            adjust,
        ]
        .into_iter()
        .flatten()
        .min();
        if next != self.timer {
            self.timer = next;
            self.emit(Effect::SetTimer(next));
        }
    }
}
