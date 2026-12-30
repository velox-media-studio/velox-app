//! Queue operations stay fast with thousands of items. Time is the CPU time of
//! the calling thread, and the best of a few runs: what an operation costs, not
//! what else the machine was doing to its caches.

use super::super::*;
use crate::queue::QueueStart;
use crate::session::StartAt;
use std::time::Duration;
use velox_player::{PlayerConfig, PlayerPlatform, QueueMode};

const ITEMS: u64 = 5000;
const LIMIT: Duration = Duration::from_millis(5);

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

fn items() -> Vec<CoreItem<u32>> {
    (0..ITEMS)
        .map(|index| CoreItem {
            key: format!("k{index}"),
            title: format!("Title {index}"),
            file_id: Some(index + 1),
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

fn exercise(best: &mut Best) {
    let config = PlayerConfig::for_platform(PlayerPlatform::Linux);
    let mut core = SessionCore::new(config, CoreOptions::default());
    let core = &mut core;
    let open = Command::OpenQueue {
        items: items(),
        start: QueueStart::Index(2500),
        start_at: StartAt::Beginning,
        paused: false,
    };
    best.run(core, "open", open);
    best.run(core, "jump", Command::Jump("k4999".into()));
    let moving = |to| Command::MoveItem {
        key: "k10".into(),
        to,
    };
    best.run(core, "move", moving(4900));
    best.run(core, "shuffle", Command::SetQueueMode(QueueMode::Shuffle));
    best.run(core, "shuffled next", Command::Next);
    best.run(core, "replace", Command::ReplaceQueue(items()));
    best.run(core, "shuffled move", moving(100));
    best.run(core, "shuffled next again", Command::Next);
    best.run(core, "previous", Command::Previous);
}

#[test]
fn queue_operations_on_5000_items_stay_under_5ms() {
    let mut best = Best::default();
    for _ in 0..RUNS {
        exercise(&mut best);
    }
    for (name, spent) in best.0 {
        eprintln!("5000 items: {name} {spent:?}");
        assert!(spent <= LIMIT, "{name} took {spent:?}");
    }
}
