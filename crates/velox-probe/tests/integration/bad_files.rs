use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::{fixture, fixture_names, MemSource};
use velox_probe::{probe_media, ProbeLimits};

/// CPU time used by the calling thread, so that a busy machine which leaves the
/// thread waiting for a core does not count against the parser.
#[cfg(unix)]
fn thread_cpu_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, writable timespec for the duration of the call.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(rc, 0, "clock_gettime failed");
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[cfg(windows)]
fn thread_cpu_time() -> Duration {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn GetThreadTimes(
            thread: *mut c_void,
            creation: *mut [u32; 2],
            exit: *mut [u32; 2],
            kernel: *mut [u32; 2],
            user: *mut [u32; 2],
        ) -> i32;
    }

    let [mut creation, mut exit, mut kernel, mut user] = [[0u32; 2]; 4];
    // SAFETY: the pseudo handle is always valid for the current thread, and the
    // four pointers each refer to a writable FILETIME (two 32-bit words).
    let ok = unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    assert_ne!(ok, 0, "GetThreadTimes failed");
    // FILETIME counts 100 ns units, low word first.
    let ticks = |[low, high]: [u32; 2]| u64::from(high) << 32 | u64::from(low);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
}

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
        // The current-thread runtime runs the whole probe on this thread.
        let start = thread_cpu_time();
        let _ = rt.block_on(probe_media(&src, name, &ProbeLimits::default()));
        thread_cpu_time() - start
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
            let elapsed = timed_probe(&rt, name, Arc::new(data));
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
            let elapsed = timed_probe(&rt, name, Arc::new(orig[..pos].to_vec()));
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
