mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{fixture, fixture_names, MemSource};
use velox_probe::{probe_media, ProbeLimits};

#[test]
fn every_fixture_survives_truncation_and_mutation_quickly() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let names = fixture_names();
    assert!(!names.is_empty());
    let mut worst = Duration::ZERO;
    let mut worst_case = String::new();

    fn timed_probe(rt: &tokio::runtime::Runtime, name: &str, data: Arc<Vec<u8>>) -> Duration {
        let src = MemSource::shared(data);
        let start = Instant::now();
        let _ = rt.block_on(probe_media(&src, name, &ProbeLimits::default()));
        start.elapsed()
    }

    for name in &names {
        let orig = fixture(name);
        let mut seed = 0x1234_5678_9abc_def0u64 ^ (name.len() as u64).rotate_left(17);
        // 20,000 byte mutations with a fixed seed.
        for iter in 0..20_000u32 {
            let mut data = orig.clone();
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let count = (seed % 4 + 1) as usize;
            for _ in 0..count {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let idx = (seed as usize) % data.len();
                seed >>= 16;
                data[idx] = (seed & 0xff) as u8;
            }
            let shared = Arc::new(data);
            let mut elapsed = timed_probe(&rt, name, Arc::clone(&shared));
            if elapsed > Duration::from_millis(100) {
                // Retry once to separate a real parser slowdown from a host
                // scheduling hiccup while other jobs run.
                elapsed = timed_probe(&rt, name, shared);
            }
            if elapsed > worst {
                worst = elapsed;
                worst_case = format!("{name} mutation {iter}");
            }
            assert!(
                elapsed <= Duration::from_millis(100),
                "{name} mutation {iter} took {elapsed:?}"
            );
        }
        // Truncate at every byte boundary in the first 64 KiB (or the whole
        // sample when it is shorter), including the empty and full prefixes.
        let limit = orig.len().min(64 * 1024);
        for pos in 0..=limit {
            let shared = Arc::new(orig[..pos].to_vec());
            let mut elapsed = timed_probe(&rt, name, Arc::clone(&shared));
            if elapsed > Duration::from_millis(100) {
                elapsed = timed_probe(&rt, name, shared);
            }
            if elapsed > worst {
                worst = elapsed;
                worst_case = format!("{name} truncation {pos}");
            }
            assert!(
                elapsed <= Duration::from_millis(100),
                "{name} truncation at {pos} took {elapsed:?}"
            );
        }
    }
    eprintln!("worst single bad-file probe: {worst:?} ({worst_case})");
}
