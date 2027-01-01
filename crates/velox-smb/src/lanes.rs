//! Connections beside the first, for a link that gives each one little.
//!
//! [`LanePolicy`] says how many to have. They are only ever a bonus: one that
//! fails in any way is dropped and its read goes back to the first connection,
//! which alone handles reconnecting and reports the state of the source.

use smb2::FileReader;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::time::Instant;
use velox_protocol::{LanePolicy, LinkState, Step};

use crate::pool::Live;
use crate::source::read_all_with_reader;

/// An extra connection that brings nothing for this long is given up.
const EXTRA_SILENCE: Duration = Duration::from_secs(5);
const WATCH_TICK: Duration = Duration::from_millis(500);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// One connection beside the first, with the file open on it.
pub(crate) struct Lane {
    live: Arc<Live>,
    reader: Arc<FileReader>,
    /// 1 upwards; the first connection is 0.
    slot: usize,
    outstanding: Arc<AtomicUsize>,
    last_data: Mutex<Instant>,
}

impl Lane {
    /// Any failure, silence included, ends the lane.
    pub async fn read(&self, offset: u64, len: usize) -> Option<Vec<u8>> {
        let started = Instant::now();
        let read = read_all_with_reader(&self.reader, self.live.max_read, offset, len);
        tokio::pin!(read);
        let mut tick = tokio::time::interval(WATCH_TICK);
        loop {
            tokio::select! {
                biased;
                result = &mut read => {
                    let data = result.ok().filter(|data| data.len() == len)?;
                    *locked(&self.last_data) = Instant::now();
                    return Some(data);
                }
                _ = tick.tick() => {
                    if locked(&self.last_data).max(started).elapsed() >= EXTRA_SILENCE {
                        return None;
                    }
                }
            }
        }
    }
}

/// A read counted against its connection until dropped, however it ends.
pub(crate) struct Ticket<'a> {
    lanes: &'a Lanes,
    outstanding: Arc<AtomicUsize>,
    slot: usize,
    len: usize,
    since: Instant,
    brought: usize,
}

impl Ticket<'_> {
    pub fn brought(mut self, bytes: usize) {
        self.brought = bytes;
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.outstanding.fetch_sub(self.len, Ordering::SeqCst);
        let now = Instant::now();
        locked(&self.lanes.policy).finished(
            now,
            self.slot,
            self.brought,
            now.duration_since(self.since),
        );
    }
}

pub(crate) struct Lanes {
    pub link: Arc<LinkState>,
    policy: Mutex<LanePolicy>,
    extra: Mutex<Vec<Arc<Lane>>>,
    first_outstanding: Arc<AtomicUsize>,
    rtt: Duration,
}

impl Lanes {
    pub fn new(rtt: Duration) -> Self {
        let lanes = Self {
            link: LinkState::new(),
            policy: Mutex::new(LanePolicy::default()),
            extra: Mutex::new(Vec::new()),
            first_outstanding: Arc::new(AtomicUsize::new(0)),
            rtt,
        };
        lanes.publish();
        lanes
    }

    fn publish(&self) {
        let report = locked(&self.policy).report(Instant::now(), self.rtt);
        self.link.publish(report);
    }

    /// The connection with the fewest bytes outstanding for the next read of
    /// `len` bytes; `None` is the first.
    pub fn pick(&self, len: usize) -> (Option<Arc<Lane>>, Ticket<'_>) {
        let lane = {
            let extra = locked(&self.extra);
            let first = self.first_outstanding.load(Ordering::SeqCst);
            extra
                .iter()
                .min_by_key(|lane| lane.outstanding.load(Ordering::SeqCst))
                .filter(|lane| lane.outstanding.load(Ordering::SeqCst) < first)
                .cloned()
        };
        let ticket = self.ticket(lane.as_deref(), len);
        (lane, ticket)
    }

    /// A read of `len` bytes on `lane`, or on the first connection.
    pub fn ticket(&self, lane: Option<&Lane>, len: usize) -> Ticket<'_> {
        let (outstanding, slot) = match lane {
            Some(lane) => (Arc::clone(&lane.outstanding), lane.slot),
            None => (Arc::clone(&self.first_outstanding), 0),
        };
        outstanding.fetch_add(len, Ordering::SeqCst);
        let since = Instant::now();
        locked(&self.policy).started(since);
        Ticket {
            lanes: self,
            outstanding,
            slot,
            len,
            since,
            brought: 0,
        }
    }

    /// Lets the policy look again. `true` asks for one more connection, to be
    /// followed by [`Lanes::opened`] or [`Lanes::open_failed`].
    pub fn step(&self) -> bool {
        let step = locked(&self.policy).step(Instant::now(), self.link.demand());
        match step {
            Some(Step::CloseNewest) => {
                locked(&self.extra).pop();
            }
            // Reads still on them finish; the connections close after.
            Some(Step::CloseExtra) => locked(&self.extra).clear(),
            Some(Step::Open) | None => {}
        }
        self.publish();
        step == Some(Step::Open)
    }

    pub fn opened(&self, live: Arc<Live>, reader: Arc<FileReader>) {
        if locked(&self.policy).opened(Instant::now()) {
            let mut extra = locked(&self.extra);
            let slot = (1..)
                .find(|slot| extra.iter().all(|lane| lane.slot != *slot))
                .unwrap_or(1);
            extra.push(Arc::new(Lane {
                live,
                reader,
                slot,
                outstanding: Arc::new(AtomicUsize::new(0)),
                last_data: Mutex::new(Instant::now()),
            }));
        }
        self.publish();
    }

    pub fn open_failed(&self) {
        locked(&self.policy).open_failed(Instant::now());
    }

    pub fn lose(&self, lost: &Arc<Lane>) {
        let mut extra = locked(&self.extra);
        let before = extra.len();
        extra.retain(|lane| !Arc::ptr_eq(lane, lost));
        // Several reads of one dead connection report it; count it once.
        if extra.len() < before {
            locked(&self.policy).lost(Instant::now());
        }
        drop(extra);
        self.publish();
    }

    /// Every extra connection is suspect, as after a change of network.
    pub fn abandon(&self) {
        let lanes: Vec<_> = locked(&self.extra).clone();
        for lane in lanes {
            self.lose(&lane);
        }
    }
}
