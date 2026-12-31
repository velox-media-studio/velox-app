//! What must always hold. Deliberately simpler than the core: it only looks at
//! commands, effects, the public state, and what the fake player really did.

use super::super::attempt::Phase;
use super::super::*;
use super::player::Stage;
use super::world::{Check, Life, World};
use crate::progress::ProgressSample;
use crate::queue::QueueStart;
use crate::PlaysOnItsOwn;
use std::collections::BTreeSet;
use velox_player::{
    same_non_progress_state, ConnectionState, PlaybackStatus, QueueMode, SleepTimer,
};

pub struct Oracle {
    pub closed: bool,
    pub published: PlayerState,
    pub published_position: u64,
    /// Keys and sources of the queue, in order.
    pub queue: Vec<(String, u32)>,
    /// What each listed item does without being asked for.
    kinds: BTreeMap<String, PlaysOnItsOwn>,
    /// Surviving neighbours of a removed current item.
    anchor_after: Vec<String>,
    anchor_before: Vec<String>,
    fresh_list: bool,
    /// Running totals of relative seeks asked while a seek had to wait. They
    /// count from wherever the file or an earlier waiting seek leaves it.
    held_deltas: std::collections::BTreeMap<u64, Vec<i64>>,
    mode: QueueMode,
    after: AfterPlayback,
    speed: f64,
    volume: f64,
    muted: bool,
    video: bool,
    /// The user paused and has not asked to play since.
    paused: bool,
    deadline: Option<u64>,
    /// Attempt before the command being checked.
    pub attempt_before: Option<AttemptId>,
    /// Queue key a delay was set for, and the delay.
    delay: (Option<String>, i64),
    /// Volume the player has once every queued command ran.
    sent_volume: f64,
    /// Positions each file really had, or that the user asked for.
    positions: BTreeMap<u64, BTreeSet<u64>>,
    /// Newest sample per file; it may be written again after a failure.
    saved: BTreeMap<u64, ProgressSample>,
    /// Files whose last frame was shown with all data delivered.
    played_out: BTreeSet<u64>,
    /// Completed records that passed the check. A refused one is written again
    /// as it was, however far the file has been replayed since.
    completed: BTreeSet<(u64, u64)>,
}

impl Default for Oracle {
    fn default() -> Self {
        Self {
            closed: false,
            published: PlayerState::default(),
            published_position: 0,
            queue: Vec::new(),
            kinds: BTreeMap::new(),
            anchor_after: Vec::new(),
            anchor_before: Vec::new(),
            fresh_list: false,
            held_deltas: Default::default(),
            mode: QueueMode::Sequential,
            after: AfterPlayback::Next,
            speed: 1.0,
            volume: 100.0,
            muted: false,
            video: true,
            paused: false,
            deadline: None,
            attempt_before: None,
            delay: (None, 0),
            sent_volume: 100.0,
            positions: BTreeMap::new(),
            saved: BTreeMap::new(),
            played_out: BTreeSet::new(),
            completed: BTreeSet::new(),
        }
    }
}

fn pairs(items: &[CoreItem<u32>]) -> Vec<(String, u32)> {
    items.iter().map(|i| (i.key.clone(), i.source)).collect()
}

fn kinds(items: &[CoreItem<u32>]) -> BTreeMap<String, PlaysOnItsOwn> {
    items
        .iter()
        .map(|i| (i.key.clone(), i.plays_on_its_own))
        .collect()
}

impl Oracle {
    pub fn accepted(&mut self, command: &Command<u32>, before: &PlayerState, now: u64) {
        match command {
            Command::Adjust(AdjustCommand::StepFrame { .. }) => self.paused = true,
            Command::Open(spec) => {
                self.queue = Vec::new();
                self.forget_walk();
                self.speed = 1.0;
                self.paused = spec.paused;
            }
            Command::OpenQueue { items, paused, .. } => {
                self.queue = pairs(items);
                self.kinds = kinds(items);
                self.forget_walk();
                self.speed = 1.0;
                self.paused = *paused;
            }
            Command::ReplaceQueue(items) => self.replace_queue(items, before),
            Command::MoveItem { key, to } => {
                if let Some(from) = self.queue.iter().position(|(k, _)| k == key) {
                    let moved = self.queue.remove(from);
                    self.queue.insert((*to).min(self.queue.len()), moved);
                }
            }
            Command::SetQueueMode(mode) => {
                // Who follows a removed current item does not depend on the mode.
                self.mode = *mode;
            }
            Command::SetAfterPlayback(after) => self.after = *after,
            Command::Next | Command::Previous | Command::Jump(_) | Command::Play => {
                self.paused = false;
            }
            Command::Pause => {
                self.paused = !matches!(before.status, PlaybackStatus::Idle | PlaybackStatus::Error)
            }
            Command::TogglePlayPause => self.paused = false,
            Command::Stop | Command::Close => {
                self.queue = Vec::new();
                self.forget_walk();
                self.paused = false;
                self.deadline = None;
            }
            Command::SetSpeed(speed) => self.speed = *speed,
            Command::SetVolume(volume) => self.volume = *volume,
            Command::SetMuted(muted) => self.muted = *muted,
            Command::SetVideoEnabled(video) => self.video = *video,
            Command::SetSleepTimer(timer) => {
                self.deadline = match timer {
                    SleepTimer::Minutes(minutes) => Some(now + u64::from(*minutes) * 60_000),
                    _ => None,
                }
            }
            _ => {}
        }
    }

    /// A refused setting falls back to what the player has.
    pub fn after_refusal(&mut self, command: &PlayerCommand, state: &PlayerState) {
        match command {
            PlayerCommand::SetSpeed(_) => self.speed = state.speed,
            PlayerCommand::SetMuted(_) => self.muted = state.is_muted,
            PlayerCommand::SetVideo(_) => self.video = state.video_enabled,
            _ => {}
        }
    }

    pub fn sending(&mut self, command: &PlayerCommand) {
        match command {
            PlayerCommand::Load(params) => self.sent_volume = params.volume,
            PlayerCommand::SetVolume(volume) => self.sent_volume = *volume,
            _ => {}
        }
    }

    fn forget_walk(&mut self) {
        self.anchor_after.clear();
        self.anchor_before.clear();
        self.fresh_list = false;
    }

    fn replace_queue(&mut self, items: &[CoreItem<u32>], before: &PlayerState) {
        let current = before
            .queue
            .as_ref()
            .and_then(|queue| queue.current_key.clone());
        let new_keys: BTreeSet<String> = items.iter().map(|item| item.key.clone()).collect();
        let present = |key: &String| new_keys.contains(key);
        if current.as_ref().is_some_and(present) {
            self.forget_walk();
        } else if let Some(index) = self
            .queue
            .iter()
            .position(|(key, _)| Some(key) == current.as_ref())
        {
            self.anchor_after = self.queue[index + 1..]
                .iter()
                .map(|(key, _)| key.clone())
                .filter(present)
                .collect();
            self.anchor_before = self.queue[..index]
                .iter()
                .map(|(key, _)| key.clone())
                .filter(present)
                .collect();
        } else {
            self.anchor_after.retain(present);
            self.anchor_before.retain(present);
        }
        self.fresh_list =
            !items.is_empty() && self.anchor_after.is_empty() && self.anchor_before.is_empty();
        self.queue = pairs(items);
        self.kinds = kinds(items);
    }

    /// Whether this mode starts something by itself once the current item
    /// is over.
    fn goes_on_by_itself(&self, current: Option<&String>) -> bool {
        let listed = current.is_some_and(|key| self.queue.iter().any(|(k, _)| k == key));
        (self.mode == QueueMode::RepeatOne && listed) || self.moves_on_by_itself(current)
    }

    /// The same, leaving out repeat-one starting the current item over: what
    /// decides whether a list that has finished still has somewhere to go.
    fn moves_on_by_itself(&self, current: Option<&String>) -> bool {
        let taken = |key: &String| {
            let kind = self.kinds.get(key).copied().unwrap_or_default();
            match self.mode {
                // A removed current item has nothing to repeat: on in order.
                QueueMode::Sequential | QueueMode::RepeatOne => kind == PlaysOnItsOwn::Always,
                _ => kind != PlaysOnItsOwn::Never,
            }
        };
        let index = current.and_then(|key| self.queue.iter().position(|(k, _)| k == key));
        let mut keys = self.queue.iter().map(|(key, _)| key);
        match self.mode {
            QueueMode::Sequential | QueueMode::RepeatOne => match index {
                Some(index) => keys.nth(index + 1).is_some_and(taken),
                None => {
                    let next = self.anchor_after.first();
                    next.or_else(|| keys.next().filter(|_| self.fresh_list))
                        .is_some_and(taken)
                }
            },
            // Repeating comes round to the current item too.
            QueueMode::RepeatAll => keys.any(taken),
            QueueMode::Shuffle => keys.any(|key| Some(key) != current && taken(key)),
        }
    }

    fn has_next(&self, current: Option<&String>) -> Option<bool> {
        let index = current.and_then(|key| self.queue.iter().position(|(k, _)| k == key));
        let count = self.queue.len();
        match (index, self.mode) {
            (None, QueueMode::RepeatAll) => Some(count > 0),
            // Shuffle leaves out what is only ever played by hand.
            (None, QueueMode::Shuffle) => Some(self.goes_on_by_itself(None)),
            (None, _) => Some(!self.anchor_after.is_empty() || self.fresh_list),
            (Some(_), QueueMode::RepeatAll) => Some(count > 1),
            (Some(_), QueueMode::Shuffle) => None,
            (Some(index), _) => Some(index + 1 < count),
        }
    }
}

macro_rules! ensure {
    ($condition:expr, $($message:tt)+) => {
        let holds: bool = $condition;
        if !holds {
            return Err(format!($($message)+));
        }
    };
}

fn is_opening(status: PlaybackStatus) -> bool {
    matches!(status, PlaybackStatus::Opening | PlaybackStatus::Loading)
}

fn is_playing(status: PlaybackStatus) -> bool {
    matches!(status, PlaybackStatus::Playing | PlaybackStatus::Buffering)
}

impl World {
    pub fn check_player_command(&self, command: &PlayerCommand) -> Check {
        match command {
            PlayerCommand::Load(params) => {
                if let Some(id) = self.sources.registration(&params.url) {
                    self.live(Resource::Registration(id), "a load")?;
                }
                if let Some(id) = self.sources.descriptor(&params.url) {
                    self.live(Resource::Descriptor(id), "a load")?;
                }
                let current = self.core.attempt.as_ref().map(|attempt| attempt.id);
                ensure!(current == Some(params.attempt), "loading an old attempt");
                Ok(())
            }
            PlayerCommand::AddSubtitle { path, .. } => {
                let file = path.split('/').nth(2).and_then(|id| id.parse().ok());
                self.live(Resource::Subtitle(FileId(file.unwrap_or(0))), "sub-add")
            }
            _ => Ok(()),
        }
    }

    fn live(&self, resource: Resource, user: &str) -> Check {
        let life = self.ledger.get(&resource);
        ensure!(
            life == Some(&Life::Live),
            "{user} uses {resource:?}: {life:?}"
        );
        Ok(())
    }

    /// Nothing the player has or will load may need a released resource.
    pub fn check_unused(&self, resource: Resource) -> Check {
        let needs = |params: &LoadParams| match resource {
            Resource::Registration(id) => self.sources.registration(&params.url) == Some(id),
            Resource::Descriptor(id) => self.sources.descriptor(&params.url) == Some(id),
            _ => false,
        };
        let ends = |command: &PlayerCommand| {
            matches!(command, PlayerCommand::Load(_) | PlayerCommand::Stop)
        };
        let queued = self
            .queue
            .iter()
            .any(|(_, command)| matches!(command, PlayerCommand::Load(params) if needs(params)));
        ensure!(!queued, "{resource:?} released before its load ran");
        let replaced = self
            .reply
            .as_ref()
            .is_some_and(|(_, c, r)| ends(c) && r.is_ok());
        let waiting = self.player.queued.as_ref();
        ensure!(
            !waiting.is_some_and(|(_, params)| needs(params)) || replaced,
            "{resource:?} released before the player used it"
        );
        let reading = self.player.file.as_ref().is_some_and(|f| needs(&f.params));
        ensure!(
            !reading || !self.player.is_reading(),
            "{resource:?} released while the player reads it"
        );
        Ok(())
    }

    pub fn check_save(&mut self, sample: &ProgressSample) -> Check {
        let previous = self.oracle.saved.insert(sample.file_id, sample.clone());
        let record = (sample.file_id, sample.position_ms);
        if previous.as_ref() == Some(sample)
            || (sample.completed && self.oracle.completed.contains(&record))
        {
            return Ok(());
        }
        let known = self.oracle.positions.get(&sample.file_id);
        let moved = self.oracle.held_deltas.get(&sample.file_id);
        let length = super::sources::facts_of_file(sample.file_id).shown_duration();
        let from_held = |from: &u64| {
            moved.into_iter().flatten().any(|delta| {
                let to = from.saturating_add_signed(*delta);
                to.min(length.unwrap_or(u64::MAX)) == sample.position_ms
            })
        };
        // A loop end behind the position seeks to the loop start.
        let looped = self.core.state().ab_loop.start_ms == Some(sample.position_ms);
        ensure!(
            looped
                || known.is_some_and(|known| {
                    known.contains(&sample.position_ms) || known.iter().any(from_held)
                }),
            "saved {sample:?}, but the file never was there"
        );
        if let Some(duration) = sample.duration_ms {
            let facts = super::sources::facts_of_file(sample.file_id);
            ensure!(
                facts.shown_duration() == Some(duration),
                "saved a duration of another file: {sample:?}"
            );
        }
        ensure!(
            !sample.completed || self.oracle.played_out.contains(&sample.file_id),
            "saved as watched, but it never played to its end: {sample:?}"
        );
        if sample.completed {
            self.oracle.completed.insert(record);
        }
        Ok(())
    }

    fn remember_position(&mut self) {
        let Some(file) = &self.player.file else {
            return;
        };
        let Some(id) = file.facts.file_id else {
            return;
        };
        self.oracle
            .positions
            .entry(id)
            .or_default()
            .insert(file.position);
        if file.delivered && file.eof {
            self.oracle.played_out.insert(id);
        } else {
            self.oracle.played_out.remove(&id);
        }
    }

    pub fn check_command(&mut self, command: &Command<u32>, before: &PlayerState) -> Check {
        let state = self.core.state();
        let queue = state.queue.as_ref();
        let key = queue.and_then(|queue| queue.current_key.clone());
        match command {
            Command::SeekTo { position_ms, .. } => self.asked_for(*position_ms, before),
            Command::SeekBy { delta_ms, .. } => {
                let held = self.core.attempt.as_ref();
                let held = held.filter(|a| a.held_seek.is_some() || !a.ready);
                if let Some(id) = held.and_then(|a| a.origin.file_id) {
                    let totals = self.oracle.held_deltas.entry(id).or_default();
                    let last = totals.last().copied().unwrap_or(0);
                    totals.push(last.saturating_add(*delta_ms));
                    // A later absolute seek starts the count again.
                    totals.push(*delta_ms);
                }
                // A finished file is shown at its full length, but the player
                // counts from where it actually stopped.
                let attempt = self.core.attempt.as_ref().map(|attempt| attempt.id);
                let from = match &self.player.file {
                    Some(file)
                        if file.eof
                            && Some(file.params.attempt) == attempt
                            && !before.seeking
                            && before.duration_ms == Some(before.position_ms) =>
                    {
                        file.position
                    }
                    _ => before.position_ms,
                };
                self.asked_for(from.saturating_add_signed(*delta_ms), before);
            }
            Command::Play if before.status == PlaybackStatus::Error => {
                ensure!(is_opening(state.status), "play did not retry: {state:?}");
            }
            Command::Play if before.status != PlaybackStatus::Idle => {
                ensure!(!state.paused, "play left it paused");
                ensure!(state.status != PlaybackStatus::Ended, "play left it ended");
                ensure!(queue.is_none_or(|q| !q.finished), "play left it finished");
            }
            Command::Open(_) => {
                ensure!(state.status == PlaybackStatus::Opening, "open: {state:?}");
                self.oracle.queue = vec![(key.unwrap_or_default(), 0)];
            }
            Command::OpenQueue { items, start, .. } => {
                let QueueStart::Index(index) = start else {
                    return Ok(());
                };
                ensure!(state.status == PlaybackStatus::Opening, "open: {state:?}");
                ensure!(key.as_ref() == Some(&items[*index].key), "wrong start item");
            }
            Command::Jump(target) => {
                ensure!(is_opening(state.status), "jump: {state:?}");
                ensure!(key.as_ref() == Some(target), "jump went to {key:?}");
            }
            Command::Next if before.queue.as_ref().is_some_and(|queue| queue.has_next) => {
                ensure!(is_opening(state.status), "next did nothing");
            }
            Command::Stop | Command::Close => {
                ensure!(state.status == PlaybackStatus::Idle, "stop: {state:?}");
            }
            Command::SetAudioDelay(delay) => {
                let attempt = self.core.attempt.as_ref();
                self.oracle.delay = (attempt.map(|a| a.origin.key.clone()), *delay);
            }
            Command::ReplaceQueue(_)
            | Command::MoveItem { .. }
            | Command::SetQueueMode(_)
            | Command::SetShuffleSeed(_)
            | Command::SetAfterPlayback(_) => {
                let attempt = self.core.attempt.as_ref().map(|attempt| attempt.id);
                ensure!(
                    attempt == self.oracle.attempt_before,
                    "a queue edit opened something"
                );
                ensure!(
                    state.status == before.status,
                    "a queue edit changed playback"
                );
            }
            _ => {}
        }
        Ok(())
    }

    fn asked_for(&mut self, position: u64, before: &PlayerState) {
        let attempt = self.core.attempt.as_ref();
        if let Some(id) = attempt.and_then(|attempt| attempt.origin.file_id) {
            let asked = position.min(before.duration_ms.unwrap_or(u64::MAX));
            let positions = self.oracle.positions.entry(id).or_default();
            positions.insert(asked);
            // A seek held until the file is loaded is cut to the length
            // that is known by then.
            if before.duration_ms.is_none() {
                let length = super::sources::facts_of_file(id).shown_duration();
                positions.insert(asked.min(length.unwrap_or(u64::MAX)));
            }
        }
    }

    pub fn check_transition(&mut self, before: &PlayerState, input: &Input<u32>) -> Check {
        let state = self.core.state();
        let timer = |state: &PlayerState| state.queue.as_ref().map(|queue| queue.sleep_timer);
        if self.oracle.deadline.is_some_and(|at| at <= self.now) {
            self.oracle.deadline = None;
            let off = matches!(timer(&state), None | Some(SleepTimer::Off));
            ensure!(off, "the sleep timer did not fire");
            let failed = matches!(state.status, PlaybackStatus::Idle | PlaybackStatus::Error);
            if matches!(input, Input::Timer) {
                ensure!(state.paused || failed, "the sleep timer did not pause");
            }
        }
        let refused = matches!(input, Input::PlayerReply { result: Err(_), .. });
        if before.status != PlaybackStatus::Ended && state.status == PlaybackStatus::Ended {
            let current = state.queue.as_ref().and_then(|q| q.current_key.as_ref());
            let goes_on = state.queue.as_ref().is_some_and(|queue| queue.has_next)
                && self.oracle.goes_on_by_itself(current)
                && self.oracle.after == AfterPlayback::Next
                && timer(before) != Some(SleepTimer::EndOfItem);
            ensure!(
                !goes_on || refused,
                "stopped at the end although there is more"
            );
        }
        Ok(())
    }

    /// Holds after every single step.
    pub fn after_step(&mut self) -> Check {
        self.remember_position();
        let state = self.core.state();
        let oracle = &self.oracle;
        ensure!(
            same_non_progress_state(&oracle.published, &state),
            "published {:?}\n but the state is {state:?}",
            oracle.published
        );
        ensure!(state.speed == oracle.speed, "speed is {}", state.speed);
        ensure!(state.volume == oracle.volume, "volume is {}", state.volume);
        ensure!(
            state.is_muted == oracle.muted,
            "muted is {}",
            state.is_muted
        );
        ensure!(
            state.video_enabled == oracle.video,
            "video is {}",
            state.video_enabled
        );
        let gone = matches!(state.status, PlaybackStatus::Idle | PlaybackStatus::Error);
        ensure!(!oracle.paused || state.paused || gone, "the pause was lost");
        ensure!(
            self.faults || state.status != PlaybackStatus::Error,
            "failed: {state:?}"
        );
        let key = self
            .core
            .attempt
            .as_ref()
            .map(|attempt| &attempt.origin.key);
        // What was kept for the file being played comes back with it.
        let kept = self
            .core
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.content.media)
            .and_then(|media| self.medias.get(&media))
            .and_then(|source| self.delays.get(source));
        ensure!(
            state.audio_delay_ms == 0
                || (key == oracle.delay.0.as_ref() && state.audio_delay_ms == oracle.delay.1)
                || kept.is_some_and(|delays| delays.0 == state.audio_delay_ms),
            "the delay of another file is used"
        );
        self.check_queue(&state)?;
        self.check_volume(&state)?;
        self.check_waiting(&state)?;
        self.check_audible(&state)
    }

    fn check_queue(&self, state: &PlayerState) -> Check {
        let oracle = &self.oracle;
        let Some(queue) = &state.queue else {
            ensure!(oracle.queue.is_empty(), "the queue vanished");
            return Ok(());
        };
        ensure!(
            queue.total == oracle.queue.len(),
            "total is {}",
            queue.total
        );
        let playing = self
            .core
            .attempt
            .as_ref()
            .map(|attempt| &attempt.origin.key);
        let listed = playing.filter(|key| oracle.queue.iter().any(|(k, _)| k == *key));
        ensure!(
            queue.current_key.as_ref() == listed,
            "the queue shows {:?}, but {playing:?} is open",
            queue.current_key
        );
        if let Some(expected) = oracle.has_next(listed) {
            ensure!(queue.has_next == expected, "has_next is {}", queue.has_next);
        }
        if queue.finished {
            ensure!(
                state.status == PlaybackStatus::Ended,
                "finished while {:?}",
                state.status
            );
            ensure!(
                !(queue.has_next && oracle.moves_on_by_itself(listed)),
                "finished although there is a next item"
            );
        }
        ensure!(
            !queue.close_requested || state.status == PlaybackStatus::Ended,
            "close is still requested while {:?}",
            state.status
        );
        Ok(())
    }

    fn check_volume(&self, state: &PlayerState) -> Check {
        let timer = state
            .queue
            .as_ref()
            .map_or(SleepTimer::Off, |queue| queue.sleep_timer);
        let left = match timer {
            SleepTimer::Off if state.queue.is_none() => return Ok(()),
            SleepTimer::Off => None,
            SleepTimer::Minutes(_) => self.oracle.deadline.map(|at| at.saturating_sub(self.now)),
            SleepTimer::EndOfItem => state
                .duration_ms
                .filter(|_| is_playing(state.status) || state.status == PlaybackStatus::Paused)
                .map(|duration| duration.saturating_sub(state.position_ms)),
        };
        let factor = left.map_or(1.0, |left| (left as f64 / 10_000.0).min(1.0));
        // While an automatic start waits, the last sound plays out: stopping at
        // the end of the item fades nothing any more.
        let factor = match timer {
            SleepTimer::EndOfItem if self.core.waiting_to_start() => 1.0,
            _ => factor,
        };
        let expected = self.oracle.volume * factor;
        let slack = match timer {
            SleepTimer::Off => 0.0,
            // Time passes between two inputs.
            SleepTimer::Minutes(_) => self.oracle.volume * 0.021 + 0.01,
            SleepTimer::EndOfItem => 0.011,
        };
        ensure!(
            (self.oracle.sent_volume - expected).abs() <= slack,
            "the player gets volume {} instead of {expected}",
            self.oracle.sent_volume
        );
        Ok(())
    }

    /// Showing progress needs something that can still make progress.
    fn check_waiting(&self, state: &PlayerState) -> Check {
        let opening_job = self.jobs.iter().any(|(_, work, cancelled)| {
            !cancelled && matches!(work, Work::Resolve { .. } | Work::Prepare { .. })
        });
        let signals = !self.wire.is_empty() || self.player.has_signals();
        let commands = !self.queue.is_empty() || self.reply.is_some();
        let waiting = match state.status {
            PlaybackStatus::Opening => opening_job,
            PlaybackStatus::Loading => opening_job || commands || signals || self.player.is_busy(),
            // Either data is missing or a seek is taking long.
            PlaybackStatus::Buffering => {
                signals
                    || commands
                    || self.player.is_busy()
                    || self.player.file.as_ref().is_some_and(|f| f.buffering)
            }
            _ => true,
        };
        ensure!(waiting, "{:?} with nothing left to wait for", state.status);
        if state.seeking {
            let pending = commands || signals || self.player.is_busy() || self.timer.is_some();
            ensure!(pending, "seeking with nothing left to wait for");
        }
        Ok(())
    }

    fn check_audible(&self, state: &PlayerState) -> Check {
        let Some(file) = self.player.audible() else {
            return Ok(());
        };
        let current = self.core.attempt.as_ref().map(|attempt| attempt.id);
        let ours = current == Some(file.params.attempt);
        if ours && !state.paused && (is_playing(state.status) || is_opening(state.status)) {
            return Ok(());
        }
        let silences = |command: &PlayerCommand| {
            matches!(
                command,
                PlayerCommand::Load(_) | PlayerCommand::Stop | PlayerCommand::SetPaused(true)
            )
        };
        let coming = self.queue.iter().any(|(_, command)| silences(command))
            || self.reply.as_ref().is_some_and(|(_, command, _)| silences(command))
            // The core learns of a started file, or of its end, a little later.
            || (ours && (self.player.has_signals() || !self.wire.is_empty() || !self.queue.is_empty() || self.reply.is_some()));
        ensure!(
            coming,
            "attempt {:?} is heard while {:?}",
            file.params.attempt,
            state.status
        );
        Ok(())
    }

    /// Holds whenever nothing is outstanding.
    pub fn check_settled(&self) -> Check {
        let state = self.core.state();
        let status = state.status;
        ensure!(!is_opening(status), "stays {status:?} forever");
        ensure!(!state.seeking, "seeks forever");
        ensure!(
            self.oracle.published_position == state.position_ms || is_playing(status),
            "published position {} instead of {}",
            self.oracle.published_position,
            state.position_ms
        );
        if matches!(status, PlaybackStatus::Idle | PlaybackStatus::Error) {
            ensure!(self.player.audible().is_none(), "heard while {status:?}");
            return Ok(());
        }
        let Some(attempt) = &self.core.attempt else {
            return Err(format!("{status:?} without a file"));
        };
        let Some(file) = &self.player.file else {
            ensure!(
                attempt.phase == Phase::Ended,
                "{status:?}, but the player is empty"
            );
            return Ok(());
        };
        let player = &self.player;
        ensure!(
            file.params.attempt == attempt.id,
            "the player has another file"
        );
        ensure!(
            file.stage == Stage::Running || file.buffering,
            "still {:?}",
            file.stage
        );
        ensure!(player.paused == state.paused, "paused is {}", player.paused);
        ensure!(
            player.speed == state.speed,
            "player speed is {}",
            player.speed
        );
        ensure!(
            player.muted == state.is_muted,
            "player mute is {}",
            player.muted
        );
        ensure!(
            player.video == state.video_enabled,
            "player video is {}",
            player.video
        );
        ensure!(
            player.volume == self.oracle.sent_volume,
            "player volume is {}",
            player.volume
        );
        let waiting = self.core.waiting_to_start();
        ensure!(
            !waiting || self.timer.is_some(),
            "waiting to play on with no timer"
        );
        ensure!(
            !file.eof || status == PlaybackStatus::Ended || waiting,
            "{status:?} at the end of the file"
        );
        ensure!(
            status != PlaybackStatus::Ended || file.eof,
            "ended in the middle of the file"
        );
        // A file that played to its end is shown at its full length.
        // (The phase: before playing on by itself it does not show as ended.)
        let expected = match (&attempt.phase, state.duration_ms) {
            (Phase::Ended, Some(duration)) => duration,
            _ => file.position,
        };
        ensure!(
            state.position_ms == expected,
            "position is {}",
            state.position_ms
        );
        let slow_seek = status == PlaybackStatus::Buffering && state.seeking && !state.paused;
        ensure!(
            slow_seek
                || (status == PlaybackStatus::Buffering)
                    == (file.buffering && !state.paused && !file.eof),
            "{status:?}, but buffering is {}",
            file.buffering
        );
        if let Some(id) = self.sources.registration(&file.params.url) {
            let truth = &self.sources.registrations[&id].health;
            let same = matches!(
                (truth, &state.connection),
                (Health::Healthy, ConnectionState::Ok)
                    | (
                        Health::Reconnecting { .. },
                        ConnectionState::Reconnecting { .. }
                    )
                    | (Health::Failed { .. }, ConnectionState::Lost { .. })
            );
            ensure!(
                same,
                "the source is {truth:?}, shown as {:?}",
                state.connection
            );
        }
        let secondary = Some(velox_player::SubtitleRole::Secondary);
        let active = |kind| {
            let mut tracks = file.tracks.iter().filter(|t| t.subtitle_role != secondary);
            tracks.find(|t| t.track_type == kind && t.is_selected)
        };
        let audio = active(velox_player::TrackType::Audio).map(|track| track.id);
        ensure!(state.active_audio_track_id == audio, "audio track");
        let subtitle = active(velox_player::TrackType::Subtitle).map(|track| track.id);
        ensure!(state.active_subtitle_track_id == subtitle, "subtitle track");
        Ok(())
    }

    pub fn check_closed(&self) -> Check {
        ensure!(self.oracle.closed, "the session did not finish closing");
        ensure!(self.is_idle(), "work is left after closing");
        for (resource, life) in &self.ledger {
            ensure!(*life != Life::Live, "{resource:?} was never released");
        }
        for (request, answer) in &self.requests {
            ensure!(answer.is_some(), "{request:?} was never answered");
        }
        ensure!(self.player.audible().is_none(), "heard after closing");
        Ok(())
    }
}
