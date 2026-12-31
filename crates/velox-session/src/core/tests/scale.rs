//! Queue operations stay fast with thousands of items: eight times the items
//! may cost about eight times as much, never the sixty-four of a quadratic step.
//! Only a ratio is judged, so a slow or busy machine changes nothing. Time is
//! the CPU time of the calling thread, and the best of a few runs.

use super::super::*;
use crate::queue::QueueStart;
use crate::session::StartAt;
use std::time::Duration;
use velox_player::{PlayerConfig, PlayerPlatform, QueueMode};

const SMALL: u64 = 1000;
const LARGE: u64 = 8 * SMALL;
/// Room for the larger queue falling out of the caches.
const GROWTH: u32 = 24;
/// Below this a time is mostly the clock's own grain.
const NOISE: Duration = Duration::from_micros(100);

#[cfg(unix)]
fn thread_cpu_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid place for the clock to write to.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(status, 0);
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[cfg(not(unix))]
fn thread_cpu_time() -> Duration {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed()
}

fn items(count: u64) -> Vec<CoreItem<u32>> {
    (0..count)
        .map(|index| CoreItem {
            key: format!("k{index}"),
            title: format!("Title {index}"),
            file_id: Some(index + 1),
            plays_on_its_own: crate::PlaysOnItsOwn::Always,
            source: 0,
        })
        .collect()
}

const RUNS: usize = 3;

/// The quickest CPU time seen for each operation.
#[derive(Default)]
struct Best(Vec<(&'static str, Duration)>);

impl Best {
    fn run(&mut self, core: &mut SessionCore<u32>, name: &'static str, command: Command<u32>) {
        let started = thread_cpu_time();
        let effects = core.command(1, command).unwrap();
        let spent = thread_cpu_time() - started;
        drop(effects);
        match self.0.iter_mut().find(|(seen, _)| *seen == name) {
            Some((_, best)) => *best = (*best).min(spent),
            None => self.0.push((name, spent)),
        }
    }
}

fn exercise(best: &mut Best, count: u64) {
    let config = PlayerConfig::for_platform(PlayerPlatform::Linux);
    let mut core = SessionCore::new(config, CoreOptions::default());
    let core = &mut core;
    let open = Command::OpenQueue {
        items: items(count),
        start: QueueStart::Index(count as usize / 2),
        start_at: StartAt::Beginning,
        paused: false,
    };
    best.run(core, "open", open);
    best.run(core, "jump", Command::Jump(format!("k{}", count - 1)));
    let moving = |to| Command::MoveItem {
        key: "k10".into(),
        to,
    };
    best.run(core, "move", moving(count as usize - 100));
    best.run(core, "shuffle", Command::SetQueueMode(QueueMode::Shuffle));
    best.run(core, "shuffled next", Command::Next);
    best.run(core, "replace", Command::ReplaceQueue(items(count)));
    best.run(core, "shuffled move", moving(100));
    best.run(core, "shuffled next again", Command::Next);
    best.run(core, "previous", Command::Previous);
}

#[test]
fn queue_operations_grow_no_faster_than_the_queue() {
    let (mut small, mut large) = (Best::default(), Best::default());
    for _ in 0..RUNS {
        exercise(&mut small, SMALL);
        exercise(&mut large, LARGE);
    }
    for ((name, small), (_, large)) in small.0.into_iter().zip(large.0) {
        eprintln!("{name}: {small:?} for {SMALL}, {large:?} for {LARGE}");
        assert!(
            large <= small.max(NOISE) * GROWTH,
            "{name} took {small:?} for {SMALL} items and {large:?} for {LARGE}"
        );
    }
}
