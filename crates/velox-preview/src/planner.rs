//! Which frame to fetch next, and which picture to show.
//!
//! A pure state machine: no threads, clock or files. The caller passes the
//! time in, runs the [`Job`] it is given and reports the result.

use crate::grabber::GrabRequest;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// A finger that has not moved for this long gets the exact frame.
const SETTLE_MS: u64 = 130;
/// A moving finger gets exact frames too when, over the last [`SLOW_WINDOW_MS`],
/// it stayed within [`SLOW_TRAVEL_MS`] of the film.
const SLOW_WINDOW_MS: u64 = 150;
const SLOW_TRAVEL_MS: u64 = 2_000;
/// The exact frame is worth fetching when the picture is further off than this.
const EXACT_IF_OFF_MS: u64 = 50;
/// An exact frame expected to take longer than this is not asked for.
const EXACT_BUDGET_MS: u64 = 1_500;
/// An attempt shorter than both of these says more about the cost of starting
/// than about the speed of decoding.
const LEARN_WALK_MS: u64 = 1_000;
const LEARN_TOOK_MS: u64 = 500;
/// Without an index, a picture this close counts as the wanted one.
const NEAR_MS: u64 = 1_000;
/// With an index, how far a frame's time may differ from the index.
const INDEX_SLACK_MS: u64 = 100;

/// A network file opens its decoder once this much is buffered.
const OPEN_AHEAD_MS: u64 = 10_000;
/// Fetching ahead starts at this much buffered and stops below the other.
const FETCH_START_MS: u64 = 20_000;
const FETCH_STOP_MS: u64 = 15_000;

const WINDOW_MS: u64 = 120_000;
const WINDOW_STEP_MS: u64 = 10_000;
const SPREAD_POINTS: usize = 64;
const SCARCE_POINTS: usize = 32;
const DENSE_STEP_MS: u64 = 30_000;
const MAX_PICTURES: usize = 200;
/// Shortest time between two fetches on a line with little to spare.
const SCARCE_GAP_MS: u64 = 2_000;

/// A finger's frame that failed is tried again after this long.
const DRAG_RETRY_MS: u64 = 1_000;
const DRAG_TRIES: u8 = 3;
/// A frame that failed while fetching ahead is left alone this long.
const RETRY_MS: u64 = 5_000;
/// Fetching ahead rests after this many failures in a row.
const FAILURES_BEFORE_REST: u8 = 3;
const REST_MS: u64 = 30_000;

#[derive(Debug, Clone, Default)]
pub struct PlannerConfig {
    pub duration_ms: u64,
    /// The file is read from this device, so reading it costs playback nothing.
    pub local: bool,
    /// Size of the file, for its bit rate.
    pub content_bytes: u64,
    pub fetch_ahead: bool,
}

/// Where playback is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Playback {
    pub position_ms: u64,
    /// How much is buffered past the position; `None` when unknown.
    pub buffered_ahead_ms: Option<u64>,
    pub buffered_to_end: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// For the finger.
    Drag,
    /// The exact frame, once the finger rests.
    Exact,
    /// To find the black bars in the picture.
    Survey,
    /// Before anyone asks.
    Ahead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub kind: JobKind,
    pub request: GrabRequest,
}

/// Show the picture of `time_ms`, picked for a finger at `for_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Show {
    pub for_ms: u64,
    pub time_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Got {
        time_ms: u64,
        /// Bytes read from the source for this frame.
        bytes: u64,
        /// Bytes per second the reads have been arriving at.
        line_speed: Option<u64>,
    },
    Failed,
    /// Given up because it was no longer wanted.
    Cancelled,
    /// Given up because it took too long.
    TimedOut,
}

#[derive(Debug, Clone, Copy)]
struct Finger {
    target_ms: u64,
    moved_at: u64,
    exact_tried: bool,
    failures: u8,
    retry_at: u64,
}

#[derive(Debug)]
pub struct Planner {
    config: PlannerConfig,
    keyframes: Vec<u64>,
    /// Picture time to the latest request it answers: no keyframe lies between
    /// the two, so every target in the range gets this picture.
    pictures: BTreeMap<u64, u64>,
    finger: Option<Finger>,
    shown: Option<u64>,
    busy: Option<(Job, u64)>,
    playback: Playback,
    buffer_is_deep: bool,
    line_speed: Option<u64>,
    next_fetch_at: u64,
    /// Requests that failed, and when they may be tried again.
    failed: BTreeMap<u64, u64>,
    failures_in_a_row: u8,
    /// The next frame the search for black bars wants.
    survey: Option<u64>,
    /// Someone is waiting to see the bars gone.
    survey_urgent: bool,
    /// When the finger was where, back to one place before the slow window.
    trail: VecDeque<(u64, u64)>,
    /// The film walked through by an exact frame, and how long that took.
    exact_speed: Option<(u64, u64)>,
}

impl Planner {
    pub fn new(mut config: PlannerConfig) -> Self {
        config.duration_ms = config.duration_ms.max(1);
        Self {
            config,
            keyframes: Vec::new(),
            pictures: BTreeMap::new(),
            finger: None,
            shown: None,
            busy: None,
            playback: Playback::default(),
            buffer_is_deep: false,
            line_speed: None,
            next_fetch_at: 0,
            failed: BTreeMap::new(),
            failures_in_a_row: 0,
            survey: None,
            survey_urgent: false,
            trail: VecDeque::new(),
            exact_speed: None,
        }
    }

    pub(crate) fn keyframes(&self) -> &[u64] {
        &self.keyframes
    }

    /// The frame wanted to find black bars, fetched after the finger's and
    /// before any fetched ahead.
    pub fn set_survey(&mut self, request: Option<u64>) {
        self.survey = request;
    }

    /// A survey that is urgent does not wait for the buffer, like the finger.
    pub fn set_survey_urgent(&mut self, urgent: bool) {
        self.survey_urgent = urgent;
    }

    pub fn set_keyframes(&mut self, mut keyframes: Vec<u64>) {
        keyframes.retain(|&ms| ms <= self.config.duration_ms);
        keyframes.sort_unstable();
        keyframes.dedup();
        self.keyframes = keyframes;
    }

    /// Records a picture kept from before.
    pub fn add_picture(&mut self, time_ms: u64, until_ms: u64) {
        let until = self.pictures.entry(time_ms).or_insert(time_ms);
        *until = (*until).max(until_ms);
    }

    /// The latest request the picture of `time_ms` answers.
    pub fn answers_until(&self, time_ms: u64) -> Option<u64> {
        self.pictures.get(&time_ms).copied()
    }

    pub fn picture_count(&self) -> usize {
        self.pictures.len()
    }

    pub fn set_size_and_place(&mut self, content_bytes: u64, local: bool) {
        self.config.content_bytes = content_bytes;
        self.config.local = local;
    }

    pub fn set_fetch_ahead(&mut self, fetch_ahead: bool) {
        self.config.fetch_ahead = fetch_ahead;
    }

    pub fn set_playback(&mut self, playback: Playback) {
        self.playback = playback;
        match playback.buffered_ahead_ms {
            _ if playback.buffered_to_end => self.buffer_is_deep = true,
            Some(ahead) if ahead >= FETCH_START_MS => self.buffer_is_deep = true,
            Some(ahead) if ahead >= FETCH_STOP_MS => {}
            _ => self.buffer_is_deep = false,
        }
    }

    /// Whether the decoder may be opened without taking the line away from a
    /// film that is just starting.
    pub fn may_open(&self) -> bool {
        self.config.local
            || self.finger.is_some()
            || self.survey_urgent
            || self.playback.buffered_to_end
            || self
                .playback
                .buffered_ahead_ms
                .is_some_and(|ahead| ahead >= OPEN_AHEAD_MS)
    }

    pub fn dragging(&self) -> bool {
        self.finger.is_some()
    }

    /// The finger is at `target_ms`.
    pub fn drag(&mut self, now: u64, target_ms: u64) -> Option<Show> {
        let target_ms = target_ms.min(self.config.duration_ms);
        match &mut self.finger {
            Some(finger) if finger.target_ms == target_ms => {}
            finger => {
                if finger.is_none() {
                    self.shown = None;
                    self.trail.clear();
                }
                self.trail.push_back((now, target_ms));
                while self
                    .trail
                    .get(1)
                    .is_some_and(|&(at, _)| at + SLOW_WINDOW_MS <= now)
                {
                    self.trail.pop_front();
                }
                *finger = Some(Finger {
                    target_ms,
                    moved_at: now,
                    exact_tried: false,
                    failures: 0,
                    retry_at: 0,
                });
            }
        }
        self.offer()
    }

    pub fn end_drag(&mut self) {
        self.finger = None;
        self.shown = None;
    }

    /// Whether the exact frame being fetched is no longer worth finishing: the
    /// finger has gone, needs another keyframe first, or already sees a picture
    /// at least as close as the one on its way.
    pub fn abandons(&self) -> bool {
        let Some((job, _)) = self.busy else {
            return false;
        };
        if job.kind != JobKind::Exact {
            return false;
        }
        let Some(finger) = self.finger else {
            return true;
        };
        let target = finger.target_ms;
        !self.covered(self.request_for(target))
            || self
                .shown
                .is_some_and(|shown| shown.abs_diff(target) <= job.request.ms().abs_diff(target))
    }

    /// Whether the exact frame at `target` can be had in good time, going by
    /// how fast this file has given them so far.
    pub fn exact_affordable(&self, target: u64) -> bool {
        match (self.exact_speed, self.walk_to(target)) {
            (Some((walked, took)), Some(walk)) => {
                u128::from(walk) * u128::from(took)
                    <= u128::from(walked) * u128::from(EXACT_BUDGET_MS)
            }
            _ => true,
        }
    }

    /// How much film is decoded to reach the exact frame at `target`.
    fn walk_to(&self, target: u64) -> Option<u64> {
        let from = if self.keyframes.is_empty() {
            self.pictures
                .range(..=target)
                .next_back()
                .map(|(&at, _)| at)
        } else {
            let split = self.keyframes.partition_point(|&at| at <= target);
            split.checked_sub(1).map(|i| self.keyframes[i])
        };
        from.map(|from| target - from)
    }

    /// The closest picture for the finger, when it is closer than the one shown.
    pub fn offer(&mut self) -> Option<Show> {
        let target = self.finger?.target_ms;
        let best = self.nearest_picture(target)?;
        if self
            .shown
            .is_some_and(|shown| best.abs_diff(target) >= shown.abs_diff(target))
        {
            return None;
        }
        self.shown = Some(best);
        Some(Show {
            for_ms: target,
            time_ms: best,
        })
    }

    /// The next frame to fetch. `None` while one is being fetched.
    pub fn next_job(&mut self, now: u64) -> Option<Job> {
        if self.busy.is_some() {
            return None;
        }
        let job = self.pick(now)?;
        self.busy = Some((job, now));
        Some(job)
    }

    fn pick(&mut self, now: u64) -> Option<Job> {
        if let Some(finger) = self.finger {
            let request = self.request_for(finger.target_ms);
            if !self.covered(request) {
                let may_try = finger.failures < DRAG_TRIES && finger.retry_at <= now;
                return may_try.then_some(Job {
                    kind: JobKind::Drag,
                    request: GrabRequest::Keyframe { ms: request },
                });
            }
            if self.wants_exact(finger) {
                if now < finger.moved_at + SETTLE_MS && !self.moving_slowly(now) {
                    return None;
                }
                if let Some(finger) = &mut self.finger {
                    finger.exact_tried = true;
                }
                return Some(Job {
                    kind: JobKind::Exact,
                    request: GrabRequest::Exact {
                        ms: finger.target_ms,
                    },
                });
            }
        }
        if let Some(ms) = self.survey {
            if self.may_survey(now) {
                self.survey = None;
                return Some(Job {
                    kind: JobKind::Survey,
                    request: GrabRequest::Keyframe { ms },
                });
            }
        }
        if !self.may_fetch_ahead() || now < self.next_fetch_at {
            return None;
        }
        let ms = self.next_ahead(now)?;
        Some(Job {
            kind: JobKind::Ahead,
            request: GrabRequest::Keyframe { ms },
        })
    }

    fn wants_exact(&self, finger: Finger) -> bool {
        !finger.exact_tried
            && self.exact_affordable(finger.target_ms)
            && self
                .nearest_picture(finger.target_ms)
                .is_some_and(|ms| ms.abs_diff(finger.target_ms) > EXACT_IF_OFF_MS)
    }

    fn moving_slowly(&self, now: u64) -> bool {
        let Some(finger) = self.finger else {
            return false;
        };
        // Where the finger was when the window began; without one it has not
        // been down long enough to tell.
        let Some(first) = self
            .trail
            .iter()
            .rposition(|&(at, _)| at + SLOW_WINDOW_MS <= now)
        else {
            return false;
        };
        self.trail
            .range(first..)
            .all(|&(_, ms)| ms.abs_diff(finger.target_ms) <= SLOW_TRAVEL_MS)
    }

    fn may_survey(&self, now: u64) -> bool {
        self.survey_urgent
            || ((self.config.local || self.buffer_is_deep) && now >= self.next_fetch_at)
    }

    fn may_fetch_ahead(&self) -> bool {
        self.config.fetch_ahead
            && (self.config.local || self.buffer_is_deep)
            && self.pictures.len() < MAX_PICTURES
    }

    /// When [`Planner::next_job`] may have something without new input.
    pub fn wake_at(&self, now: u64) -> Option<u64> {
        if self.busy.is_some() {
            return None;
        }
        if let Some(finger) = self.finger {
            if !self.covered(self.request_for(finger.target_ms)) {
                return (finger.failures < DRAG_TRIES && finger.retry_at > now)
                    .then_some(finger.retry_at);
            }
            if self.wants_exact(finger) {
                let due = finger.moved_at + SETTLE_MS;
                return (due > now).then_some(due);
            }
        }
        let survey_waits = self.survey.is_some() && (self.config.local || self.buffer_is_deep);
        if !(self.may_fetch_ahead() || survey_waits) {
            return None;
        }
        if self.next_fetch_at > now {
            return Some(self.next_fetch_at);
        }
        self.failed
            .values()
            .copied()
            .filter(|&at| at > now && at < u64::MAX)
            .min()
    }

    /// The job handed out last has ended.
    pub fn finished(&mut self, now: u64, outcome: Outcome) -> Option<Show> {
        let (job, started) = self.busy.take()?;
        let request = job.request.ms();
        if job.kind == JobKind::Exact {
            self.learn_speed(request, now.saturating_sub(started), outcome);
        }
        match outcome {
            Outcome::Got {
                time_ms,
                bytes,
                line_speed,
            } => {
                self.line_speed = line_speed.or(self.line_speed);
                let answers = match job.kind {
                    JobKind::Exact => time_ms,
                    JobKind::Drag | JobKind::Survey | JobKind::Ahead => request.max(time_ms),
                };
                self.add_picture(time_ms, answers);
                self.failures_in_a_row = 0;
                // A frame from after its request would be asked for again and
                // again.
                if matches!(job.kind, JobKind::Drag | JobKind::Ahead) && !self.covered(request) {
                    self.failed.insert(request, u64::MAX);
                    if let Some(finger) = &mut self.finger {
                        finger.failures = DRAG_TRIES;
                    }
                }
                if matches!(job.kind, JobKind::Survey | JobKind::Ahead) && !self.config.local {
                    self.next_fetch_at = self.paced(started, bytes);
                }
            }
            Outcome::Failed => match job.kind {
                JobKind::Drag => {
                    if let Some(finger) = &mut self.finger {
                        if self::request_near(&self.keyframes, finger.target_ms) == request {
                            finger.failures += 1;
                            finger.retry_at = now + DRAG_RETRY_MS;
                        }
                    }
                }
                // The survey moves on to its next place.
                JobKind::Exact | JobKind::Survey => {}
                JobKind::Ahead => {
                    self.failed.insert(request, now + RETRY_MS);
                    self.failures_in_a_row += 1;
                    if self.failures_in_a_row >= FAILURES_BEFORE_REST {
                        self.failures_in_a_row = 0;
                        self.next_fetch_at = now + REST_MS;
                    }
                }
            },
            Outcome::Cancelled | Outcome::TimedOut => {}
        }
        self.offer()
    }

    fn learn_speed(&mut self, target: u64, took: u64, outcome: Outcome) {
        if !matches!(outcome, Outcome::Got { .. } | Outcome::TimedOut) {
            return;
        }
        if let Some(walked) = self.walk_to(target) {
            if walked >= LEARN_WALK_MS || took >= LEARN_TOOK_MS {
                self.exact_speed = Some((walked.max(1), took.max(1)));
            }
        }
    }

    /// Bytes per second to spare for fetching ahead, and whether that is little.
    fn spare(&self) -> (u64, bool) {
        let bit_rate = (u128::from(self.config.content_bytes) * 1_000
            / u128::from(self.config.duration_ms)) as u64;
        let margin = self.line_speed.unwrap_or(0).saturating_sub(bit_rate);
        let little = self.line_speed.is_none() || margin.saturating_mul(10) < bit_rate * 3;
        (margin / 2, little)
    }

    /// When the next fetch ahead may start, after one that read `bytes`.
    fn paced(&self, started: u64, bytes: u64) -> u64 {
        let (allowance, little) = self.spare();
        let spread = (u128::from(bytes) * 1_000)
            .checked_div(u128::from(allowance))
            .map_or(SCARCE_GAP_MS, |ms| ms.min(u128::from(REST_MS)) as u64);
        let gap = if little {
            spread.max(SCARCE_GAP_MS)
        } else {
            spread
        };
        started.saturating_add(gap)
    }

    fn next_ahead(&self, now: u64) -> Option<u64> {
        let little = !self.config.local && self.spare().1;
        let duration = self.config.duration_ms;
        let wanted = |ms: u64| {
            let request = self.request_for(ms);
            let resting = self.failed.get(&request).is_some_and(|&at| at > now);
            (!resting && !self.covered(request)).then_some(request)
        };
        if little {
            return spread(duration).take(SCARCE_POINTS).find_map(wanted);
        }
        let position = self.playback.position_ms.min(duration);
        let window = (0..=WINDOW_MS / WINDOW_STEP_MS).flat_map(|step| {
            let away = step * WINDOW_STEP_MS;
            let after = (position + away <= duration).then_some(position + away);
            let before = (away > 0).then(|| position.checked_sub(away)).flatten();
            [after, before].into_iter().flatten()
        });
        // Every 30 seconds needs this many points of the halving order.
        let dense = (duration / DENSE_STEP_MS + 1).next_power_of_two() as usize;
        window
            .chain(spread(duration).take(dense.max(SPREAD_POINTS)))
            .find_map(wanted)
    }

    /// What to ask the decoder for, for a finger at `ms`.
    fn request_for(&self, ms: u64) -> u64 {
        request_near(&self.keyframes, ms)
    }

    /// Whether the picture a request would give is already here.
    fn covered(&self, request: u64) -> bool {
        // Any of them: the picture of an exact frame may lie between a keyframe
        // and what that keyframe answers.
        let answered = self
            .pictures
            .range(..=request)
            .rev()
            .any(|(_, &until)| until >= request);
        let slack = if self.keyframes.is_empty() {
            NEAR_MS
        } else {
            INDEX_SLACK_MS
        };
        answered
            || self
                .pictures
                .range(request.saturating_sub(slack)..=request.saturating_add(slack))
                .next()
                .is_some()
    }

    fn nearest_picture(&self, ms: u64) -> Option<u64> {
        let before = self.pictures.range(..=ms).next_back().map(|(&at, _)| at);
        let after = self.pictures.range(ms..).next().map(|(&at, _)| at);
        closer(ms, before, after)
    }
}

fn closer(ms: u64, before: Option<u64>, after: Option<u64>) -> Option<u64> {
    match (before, after) {
        (Some(before), Some(after)) if after.abs_diff(ms) < before.abs_diff(ms) => Some(after),
        (before, after) => before.or(after),
    }
}

/// The keyframe closest to `ms` on either side, or `ms` without an index.
pub(crate) fn request_near(keyframes: &[u64], ms: u64) -> u64 {
    let split = keyframes.partition_point(|&at| at <= ms);
    let before = split.checked_sub(1).map(|i| keyframes[i]);
    closer(ms, before, keyframes.get(split).copied()).unwrap_or(ms)
}

/// The start, the middle, the quarters and so on: any prefix of this covers the
/// whole file evenly.
fn spread(duration: u64) -> impl Iterator<Item = u64> {
    let mut seen = BTreeSet::new();
    (0u64..1 << 16).filter_map(move |i| {
        // The bits of `i` reversed, as a fraction of the duration.
        let fraction = i.reverse_bits();
        let ms = ((u128::from(duration) * u128::from(fraction)) >> 64) as u64;
        seen.insert(ms).then_some(ms)
    })
}
