//! How the decoder's reads reach the source.

use crate::common;

use common::{byte_at, wait_until, FakeSource, MB};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use velox_preview::{GrabError, PreviewInput};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

fn input(source: &Arc<FakeSource>, runtime: &tokio::runtime::Runtime) -> PreviewInput {
    PreviewInput::new(
        Arc::clone(source) as _,
        runtime.handle().clone(),
        CancellationToken::new(),
    )
}

fn expected(offset: u64, len: usize) -> Vec<u8> {
    (offset..offset + len as u64).map(byte_at).collect()
}

#[test]
fn a_first_read_asks_for_64_kib_and_grows_while_reading_on() {
    let (runtime, source) = (runtime(), FakeSource::new(64 * MB));
    let input = input(&source, &runtime);
    let mut at = 1_000;
    while at < 1_000 + 1_200_000 {
        assert_eq!(input.read(at, 32_768).unwrap(), expected(at, 32_768));
        at += 32_768;
    }
    assert_eq!(
        source.sizes(),
        [65_536, 65_536, 131_072, 262_144, 524_288, 1_048_576]
    );
}

#[test]
fn a_jump_starts_small_again_and_kept_chunks_are_not_read_twice() {
    let (runtime, source) = (runtime(), FakeSource::new(64 * MB));
    let input = input(&source, &runtime);
    input.read(0, 100).unwrap();
    input.read(10 * MB, 100).unwrap();
    input.read(0, 65_536).unwrap();
    // Stops short of the chunk at the start.
    input.read(10 * MB - 1_000, 2_000).unwrap();
    assert_eq!(source.sizes(), [65_536, 65_536, 1_000]);
}

#[test]
fn one_large_read_is_one_request_and_more_is_fetched_when_short() {
    let (runtime, source) = (runtime(), FakeSource::new(64 * MB));
    let input = input(&source, &runtime);
    let len = 3 * MB as usize;
    assert_eq!(input.read(5, len).unwrap(), expected(5, len));
    assert_eq!(source.sizes(), [2 * MB as usize, MB as usize]);
}

#[test]
fn old_chunks_go_after_8_mib() {
    let (runtime, source) = (runtime(), FakeSource::new(64 * MB));
    let input = input(&source, &runtime);
    for i in 0..5 {
        input.read(i * 3 * MB, 2 * MB as usize).unwrap();
    }
    let before = source.sizes().len();
    input.read(4 * 3 * MB, 100).unwrap();
    assert_eq!(source.sizes().len(), before, "newest is kept");
    input.read(0, 100).unwrap();
    assert_eq!(source.sizes().len(), before + 1, "oldest was dropped");
}

#[test]
fn reads_stop_at_the_end_of_the_file() {
    let (runtime, source) = (runtime(), FakeSource::new(1_000));
    let input = input(&source, &runtime);
    assert_eq!(input.len(), 1_000);
    assert_eq!(input.read(900, 500).unwrap(), expected(900, 100));
    assert_eq!(input.read(1_000, 500).unwrap(), Vec::<u8>::new());
    assert_eq!(input.read(u64::MAX, 500).unwrap(), Vec::<u8>::new());
}

#[test]
fn a_file_that_got_shorter_gives_what_there_is_and_then_fails() {
    let (runtime, source) = (runtime(), FakeSource::new(MB));
    let input = input(&source, &runtime);
    source.real.store(100_000, Ordering::SeqCst);
    assert_eq!(input.read(0, 200_000).unwrap().len(), 100_000);
    assert_eq!(input.read(100_000, 10), Err(GrabError::Read));
}

#[test]
fn a_silent_source_cannot_be_read() {
    let (runtime, source) = (runtime(), FakeSource::new(MB));
    source.silent.store(true, Ordering::SeqCst);
    let input = PreviewInput::with_silence(
        Arc::clone(&source) as _,
        runtime.handle().clone(),
        CancellationToken::new(),
        Duration::from_millis(100),
    );
    let started = Instant::now();
    assert_eq!(input.read(0, 10), Err(GrabError::Read));
    assert!(started.elapsed() >= Duration::from_millis(100));
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn cancelling_ends_a_read_that_is_waiting_and_all_later_ones() {
    let (runtime, source) = (runtime(), FakeSource::new(MB));
    source.silent.store(true, Ordering::SeqCst);
    let cancel = CancellationToken::new();
    let input = Arc::new(PreviewInput::new(
        Arc::clone(&source) as _,
        runtime.handle().clone(),
        cancel.clone(),
    ));
    let reader = Arc::clone(&input);
    let read = std::thread::spawn(move || reader.read(0, 10));
    assert!(wait_until(Duration::from_secs(5), || !source
        .sizes()
        .is_empty()));
    cancel.cancel();
    assert_eq!(read.join().unwrap(), Err(GrabError::Cancelled));
    assert!(input.is_cancelled());
    assert_eq!(input.read(0, 10), Err(GrabError::Cancelled));
}
