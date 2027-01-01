//! Reading one file over more than one connection when one is not enough.
//!
//! Some links give each TCP connection far less than they can carry in all.
//! A source that can open a second connection to the same file keeps a
//! [`LinkState`], which tells it how badly the player wants data, and a
//! [`LanePolicy`], which says when another connection is worth trying and
//! whether it was worth keeping. The source owns the connections.
//!
//! A source for another protocol joins by returning its `LinkState` from
//! [`MediaSource::parallel_link`](crate::MediaSource::parallel_link), sending
//! each read over the connection with the fewest bytes outstanding, and
//! reporting reads to the policy.

use crate::lock;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

/// Connections one file may be read over.
pub const MAX_LANES: usize = 4;

/// Reads slower than this on average, while the player is short of data, call
/// for another connection.
const SLOW_READ: Duration = Duration::from_millis(500);
/// How far back the speed and the read times look.
const HISTORY: Duration = Duration::from_secs(8);
/// A pause this long with nothing outstanding starts the measurements over.
const IDLE_GAP: Duration = Duration::from_secs(1);
/// Least time and reads before the speed is judged.
const BEFORE_SPAN: Duration = Duration::from_secs(2);
const BEFORE_READS: usize = 4;
/// A new connection has this long to get going before it is measured.
const WARM_UP: Duration = Duration::from_secs(1);
const AFTER_SPAN: Duration = Duration::from_secs(4);
const AFTER_READS: usize = 8;
/// A trial is decided by now however few reads there were.
const AFTER_SPAN_MOST: Duration = Duration::from_secs(10);
/// A connection is kept when the total speed rose by at least this factor.
const GAIN: f64 = 1.25;
/// No other trial for this long after one that did not help.
const REST: Duration = Duration::from_secs(60);
/// The same after a connection that was in use went away.
const REST_AFTER_LOSS: Duration = Duration::from_secs(5);

/// How badly the player wants data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Demand {
    /// Enough for now: keep what there is.
    #[default]
    Steady,
    /// Out of data or nearly: another connection may be tried.
    Starved,
    /// Below comfortable: connections that proved useful are opened again.
    Short,
    /// Plenty buffered, or nothing left to read: one connection.
    Sated,
}

impl Demand {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Starved,
            2 => Self::Short,
            3 => Self::Sated,
            _ => Self::Steady,
        }
    }
}

/// How the connections of a file are doing. Speeds are in bytes per second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LinkReport {
    /// Connections in use, including one being tried.
    pub lanes: u32,
    /// What each has been delivering lately, the first one first.
    pub lane_speeds: [u64; MAX_LANES],
    /// Total speed before and after the last connection was tried.
    pub trial_before: u64,
    pub trial_after: u64,
    /// Round trip to the server, measured while connecting.
    pub rtt_ms: u64,
}

type Callback = Arc<dyn Fn() + Send + Sync>;

/// Shared between a source and whoever reads from it.
#[derive(Default)]
pub struct LinkState {
    demand: AtomicU8,
    lanes: AtomicUsize,
    report: Mutex<LinkReport>,
    on_sated: Mutex<Option<Callback>>,
}

impl LinkState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn demand(&self) -> Demand {
        Demand::from_u8(self.demand.load(Ordering::SeqCst))
    }

    pub fn set_demand(&self, demand: Demand) {
        let was = Demand::from_u8(self.demand.swap(demand as u8, Ordering::SeqCst));
        // Reads stop when the player has enough, so nothing else would tell
        // the source to let its connections go.
        if demand == Demand::Sated && was != Demand::Sated {
            let callback = lock(&self.on_sated).clone();
            if let Some(callback) = callback {
                callback();
            }
        }
    }

    /// Called when the demand turns to [`Demand::Sated`].
    pub fn on_sated(&self, callback: impl Fn() + Send + Sync + 'static) {
        *lock(&self.on_sated) = Some(Arc::new(callback));
    }

    /// Connections in use; zero until the source says otherwise.
    pub fn lanes(&self) -> usize {
        self.lanes.load(Ordering::SeqCst)
    }

    pub fn report(&self) -> LinkReport {
        *lock(&self.report)
    }

    pub fn publish(&self, report: LinkReport) {
        self.lanes.store(report.lanes as usize, Ordering::SeqCst);
        *lock(&self.report) = report;
    }
}

/// What the source should do with its extra connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Open one more, then call [`LanePolicy::opened`] or
    /// [`LanePolicy::open_failed`].
    Open,
    /// Close the newest.
    CloseNewest,
    /// Close all but the first.
    CloseExtra,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    Settled,
    /// `before` is `None` when reopening connections already proven.
    Opening {
        before: Option<f64>,
    },
    Trying {
        before: f64,
        opened: Instant,
        /// Where the measuring started, and what arrived since.
        from: Option<Instant>,
        bytes: usize,
        reads: usize,
    },
}

struct Done {
    at: Instant,
    bytes: usize,
    took: Duration,
    lane: usize,
}

/// Decides how many connections one file is read over.
pub struct LanePolicy {
    lanes: usize,
    proven: usize,
    phase: Phase,
    resting_until: Option<Instant>,
    outstanding: usize,
    idle_since: Option<Instant>,
    history: VecDeque<Done>,
    trial_before: u64,
    trial_after: u64,
}

impl Default for LanePolicy {
    fn default() -> Self {
        Self {
            lanes: 1,
            proven: 1,
            phase: Phase::Settled,
            resting_until: None,
            outstanding: 0,
            idle_since: None,
            history: VecDeque::new(),
            trial_before: 0,
            trial_after: 0,
        }
    }
}

impl LanePolicy {
    /// Connections in use, including one being tried.
    pub fn lanes(&self) -> usize {
        self.lanes
    }

    /// A read was sent.
    pub fn started(&mut self, now: Instant) {
        if self.outstanding == 0
            && self
                .idle_since
                .is_some_and(|since| now.duration_since(since) > IDLE_GAP)
        {
            self.history.clear();
            if let Phase::Trying {
                from, bytes, reads, ..
            } = &mut self.phase
            {
                (*from, *bytes, *reads) = (None, 0, 0);
            }
        }
        self.outstanding += 1;
    }

    /// A read ended, having brought `bytes` over `lane`; zero when it failed or
    /// was given up.
    pub fn finished(&mut self, now: Instant, lane: usize, bytes: usize, took: Duration) {
        self.outstanding = self.outstanding.saturating_sub(1);
        if self.outstanding == 0 {
            self.idle_since = Some(now);
        }
        if bytes == 0 {
            return;
        }
        self.history.push_back(Done {
            at: now,
            bytes,
            took,
            lane,
        });
        while self
            .history
            .front()
            .is_some_and(|done| now.duration_since(done.at) > HISTORY)
        {
            self.history.pop_front();
        }
        if let Phase::Trying {
            opened,
            from,
            bytes: total,
            reads,
            ..
        } = &mut self.phase
        {
            match from {
                Some(_) => {
                    *total += bytes;
                    *reads += 1;
                }
                None if now.duration_since(*opened) >= WARM_UP => *from = Some(now),
                None => {}
            }
        }
    }

    /// Says what to do now. Call after each read and when the demand changes.
    pub fn step(&mut self, now: Instant, demand: Demand) -> Option<Step> {
        if demand == Demand::Sated {
            let extra = self.lanes > 1;
            self.phase = Phase::Settled;
            self.lanes = 1;
            return extra.then_some(Step::CloseExtra);
        }
        match self.phase {
            Phase::Opening { .. } => None,
            Phase::Trying {
                before,
                from,
                bytes,
                reads,
                ..
            } => self.judge(now, before, from?, bytes, reads),
            Phase::Settled => self.consider(now, demand),
        }
    }

    fn consider(&mut self, now: Instant, demand: Demand) -> Option<Step> {
        if self.resting_until.is_some_and(|until| now < until) {
            return None;
        }
        if self.lanes < self.proven {
            if !matches!(demand, Demand::Starved | Demand::Short) {
                return None;
            }
            self.phase = Phase::Opening { before: None };
            return Some(Step::Open);
        }
        if demand != Demand::Starved || self.lanes >= MAX_LANES {
            return None;
        }
        if self.history.len() < BEFORE_READS {
            return None;
        }
        let slowness: Duration = self.history.iter().map(|done| done.took).sum();
        if slowness / self.history.len() as u32 <= SLOW_READ {
            return None;
        }
        let first = self.history.front()?;
        let span = now.duration_since(first.at);
        if span < BEFORE_SPAN {
            return None;
        }
        // The first read only marks where the measuring starts.
        let bytes: usize = self.history.iter().skip(1).map(|done| done.bytes).sum();
        let last = self.history.back()?.at;
        let speed = bytes as f64 / last.duration_since(first.at).as_secs_f64().max(0.001);
        self.phase = Phase::Opening {
            before: Some(speed),
        };
        Some(Step::Open)
    }

    fn judge(
        &mut self,
        now: Instant,
        before: f64,
        from: Instant,
        bytes: usize,
        reads: usize,
    ) -> Option<Step> {
        let span = now.duration_since(from);
        let enough = span >= AFTER_SPAN && reads >= AFTER_READS;
        if !enough && span < AFTER_SPAN_MOST {
            return None;
        }
        let after = bytes as f64 / span.as_secs_f64();
        self.trial_before = before as u64;
        self.trial_after = after as u64;
        self.phase = Phase::Settled;
        self.history.clear();
        if after >= before * GAIN {
            self.proven = self.lanes;
            return None;
        }
        self.lanes -= 1;
        self.proven = self.lanes;
        self.resting_until = Some(now + REST);
        Some(Step::CloseNewest)
    }

    /// The connection asked for is ready. `false` when it is no longer wanted.
    pub fn opened(&mut self, now: Instant) -> bool {
        let Phase::Opening { before } = self.phase else {
            return false;
        };
        self.lanes += 1;
        self.phase = match before {
            Some(before) => Phase::Trying {
                before,
                opened: now,
                from: None,
                bytes: 0,
                reads: 0,
            },
            None => Phase::Settled,
        };
        true
    }

    pub fn open_failed(&mut self, now: Instant) {
        if let Phase::Opening { .. } = self.phase {
            self.phase = Phase::Settled;
            self.proven = self.lanes;
            self.resting_until = Some(now + REST);
        }
    }

    /// An extra connection failed and was dropped.
    pub fn lost(&mut self, now: Instant) {
        self.lanes = self.lanes.saturating_sub(1).max(1);
        let trying = matches!(self.phase, Phase::Trying { .. });
        if trying {
            self.phase = Phase::Settled;
            self.proven = self.lanes;
        }
        self.resting_until = Some(now + if trying { REST } else { REST_AFTER_LOSS });
    }

    pub fn report(&self, now: Instant, rtt: Duration) -> LinkReport {
        let mut lane_speeds = [0u64; MAX_LANES];
        let recent = self
            .history
            .iter()
            .filter(|done| now.duration_since(done.at) <= HISTORY);
        let mut first = None;
        for done in recent {
            // As when judging, the first read only marks the start.
            if first.is_none() {
                first = Some(done.at);
            } else if let Some(speed) = lane_speeds.get_mut(done.lane) {
                *speed += done.bytes as u64;
            }
        }
        let span = first.map_or(0.0, |first| now.duration_since(first).as_secs_f64());
        for speed in &mut lane_speeds {
            *speed = match span > 0.2 {
                true => (*speed as f64 / span) as u64,
                false => 0,
            };
        }
        LinkReport {
            lanes: self.lanes as u32,
            lane_speeds,
            trial_before: self.trial_before,
            trial_after: self.trial_after,
            rtt_ms: rtt.as_millis() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHUNK: usize = 256 * 1024;

    /// A link that gives each connection one chunk per `each`, and all of them
    /// together no more than one per `all`.
    struct Link {
        policy: LanePolicy,
        now: Instant,
        each: Duration,
        all: Duration,
        due: Vec<Instant>,
        steps: Vec<Step>,
    }

    impl Link {
        fn new(each_ms: u64, all_ms: u64) -> Self {
            Self {
                policy: LanePolicy::default(),
                now: Instant::now(),
                each: Duration::from_millis(each_ms),
                all: Duration::from_millis(all_ms),
                due: Vec::new(),
                steps: Vec::new(),
            }
        }

        fn run(&mut self, secs: u64, demand: Demand) {
            let end = self.now + Duration::from_secs(secs);
            while self.now < end {
                let lanes = self.policy.lanes();
                let took = self.each.max(self.all * lanes as u32);
                while self.due.len() < lanes {
                    self.policy.started(self.now);
                    self.due.push(self.now + took);
                }
                let (index, at) = self
                    .due
                    .iter()
                    .copied()
                    .enumerate()
                    .min_by_key(|(_, at)| *at)
                    .expect("a read is outstanding");
                self.now = at;
                self.due.remove(index);
                self.policy.finished(at, index, CHUNK, took);
                let step = self.policy.step(at, demand);
                match step {
                    Some(Step::Open) => assert!(self.policy.opened(at)),
                    Some(_) => self.due.truncate(self.policy.lanes()),
                    None => {}
                }
                self.steps.extend(step);
            }
        }
    }

    #[tokio::test]
    async fn connections_that_add_up_are_kept_up_to_four() {
        let mut link = Link::new(750, 10);
        link.run(60, Demand::Starved);
        assert_eq!(link.policy.lanes(), MAX_LANES);
        assert_eq!(link.steps, [Step::Open; 3]);
        let report = link.policy.report(link.now, Duration::from_millis(45));
        assert!(report.trial_after as f64 >= report.trial_before as f64 * GAIN);
    }

    #[tokio::test]
    async fn a_link_that_is_slow_in_all_goes_back_to_one_and_rests() {
        let mut link = Link::new(100, 700);
        link.run(20, Demand::Starved);
        assert_eq!(link.steps, [Step::Open, Step::CloseNewest]);
        assert_eq!(link.policy.lanes(), 1);
        link.run(45, Demand::Starved);
        assert_eq!(link.steps.len(), 2, "not again within a minute");
        link.run(20, Demand::Starved);
        assert!(link.steps.len() > 2);
    }

    #[tokio::test]
    async fn quick_reads_never_ask_for_more() {
        let mut link = Link::new(50, 10);
        link.run(30, Demand::Starved);
        assert_eq!(link.steps, []);
    }

    #[tokio::test]
    async fn slow_reads_nobody_is_short_of_never_ask_for_more() {
        let mut link = Link::new(750, 10);
        link.run(30, Demand::Steady);
        link.run(30, Demand::Short);
        assert_eq!(link.steps, []);
    }

    #[tokio::test]
    async fn plenty_lets_them_go_and_shortage_brings_the_proven_back() {
        let mut link = Link::new(750, 10);
        link.run(60, Demand::Starved);
        link.run(1, Demand::Sated);
        assert_eq!(link.policy.lanes(), 1);
        assert_eq!(link.steps.last(), Some(&Step::CloseExtra));
        link.due.truncate(1);
        link.run(5, Demand::Short);
        assert_eq!(link.policy.lanes(), MAX_LANES);
    }

    #[tokio::test]
    async fn a_lost_connection_is_not_replaced_at_once() {
        let mut link = Link::new(750, 10);
        link.run(60, Demand::Starved);
        link.policy.lost(link.now);
        link.due.truncate(3);
        assert_eq!(link.policy.lanes(), 3);
        assert_eq!(link.policy.step(link.now, Demand::Starved), None);
        link.run(8, Demand::Starved);
        assert_eq!(link.policy.lanes(), MAX_LANES);
    }

    #[test]
    fn turning_sated_tells_the_source_once() {
        let state = LinkState::new();
        let told = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&told);
        state.on_sated(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        state.set_demand(Demand::Sated);
        state.set_demand(Demand::Sated);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        assert_eq!(state.demand(), Demand::Sated);
    }
}
