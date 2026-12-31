//! Model tests: random histories against a fake world, checked after every
//! step. A failure prints its seed and the shortest history that still fails.

mod adjust;
mod behaviour;
mod fixes;
mod memory;
mod oracle;
mod playback;
mod player;
mod regression;
mod scale;
mod sources;
mod user;
mod world;

use sources::Rng;
use std::panic::{catch_unwind, AssertUnwindSafe};
use world::{Op, World};

const STEPS: usize = 400;

/// Runs one history; returns the failing step and what was wrong.
fn run(seed: u64, ops: &[Op], verbose: bool) -> Result<(), (usize, String, Vec<String>)> {
    let mut world = World::new(seed, !seed.is_multiple_of(4));
    world.verbose = verbose;
    let mut at = 0;
    let result = catch_unwind(AssertUnwindSafe(|| {
        for op in ops {
            world.step(*op)?;
            at += 1;
        }
        world.close()
    }));
    match result {
        Ok(Ok(())) => Ok(()),
        Ok(Err(message)) => Err((at, message, std::mem::take(&mut world.log))),
        Err(panic) => {
            let text = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(ToString::to_string));
            let message = format!("panicked: {}", text.unwrap_or_default());
            Err((at, message, std::mem::take(&mut world.log)))
        }
    }
}

fn history(seed: u64) -> Vec<Op> {
    let mut rng = Rng::new(seed);
    (0..STEPS).map(|_| Op::random(&mut rng)).collect()
}

/// What went wrong, without the numbers.
fn class(message: &str) -> String {
    let text = message.chars().filter(|c| !c.is_ascii_digit());
    text.take(48).collect()
}

/// Removes ever smaller pieces while the history keeps failing the same way.
fn shrink(seed: u64, mut ops: Vec<Op>, wanted: &str) -> Vec<Op> {
    let fails = |ops: &[Op]| match run(seed, ops, false) {
        Err((at, message, _)) if class(&message) == wanted => Some(at),
        _ => None,
    };
    let mut piece = ops.len().div_ceil(2);
    loop {
        let mut shorter = false;
        let mut start = 0;
        while start < ops.len() {
            let end = (start + piece).min(ops.len());
            let mut candidate = ops.clone();
            candidate.drain(start..end);
            match fails(&candidate) {
                Some(at) => {
                    candidate.truncate(at + 1);
                    ops = candidate;
                    shorter = true;
                }
                None => start = end,
            }
        }
        if piece == 1 && !shorter {
            break;
        }
        piece = piece.div_ceil(2);
    }
    for index in 0..ops.len() {
        if let Some(simpler) = ops[index].simpler() {
            let original = std::mem::replace(&mut ops[index], simpler);
            if fails(&ops).is_none() {
                ops[index] = original;
            }
        }
    }
    ops
}

fn check_seeds(seeds: impl Iterator<Item = u64>) {
    for seed in seeds {
        let ops = history(seed);
        if let Err((at, first, _)) = run(seed, &ops, false) {
            let short = shrink(
                seed,
                ops[..(at + 1).min(ops.len())].to_vec(),
                &class(&first),
            );
            let (_, message, log) = run(seed, &short, true).err().unwrap_or_default();
            panic!(
                "seed {seed}, step {at}: {first}\nshortest: {message}\n{short:?}\n{}",
                log.join("\n")
            );
        }
    }
}

#[test]
fn random_histories_keep_every_invariant() {
    check_seeds(0..500);
}

/// At least ten million steps. Run with `--release -- --ignored`; set
/// `VELOX_MODEL_SEED` to start somewhere else and `VELOX_MODEL_RUNS` to change
/// the number of histories.
#[test]
#[ignore = "long run"]
fn random_histories_long_run() {
    let number = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |value| value.parse().expect("a number"))
    };
    let first = number("VELOX_MODEL_SEED", 1_000);
    let runs = number("VELOX_MODEL_RUNS", 30_000);
    let workers = 4;
    std::thread::scope(|scope| {
        for worker in 0..workers {
            let seeds = (first + worker..first + runs).step_by(workers as usize);
            scope.spawn(move || check_seeds(seeds));
        }
    });
    println!("{runs} histories, {} steps", runs * STEPS as u64);
}
