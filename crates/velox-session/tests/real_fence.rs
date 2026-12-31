//! Real-player fence and descriptor-ownership checks.
//!
//! The core uses the fence for exactly one decision: whether a replaced entry
//! ever started. If it started, its `StartFile` arrives before the fence; if
//! not, it never starts later. `EndFile` from the stop or replacement is
//! asynchronous and deliberately not part of this contract.

#[path = "support/real_mpv.rs"]
mod support;

use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::{FromRawFd, IntoRawFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use support::{require_libmpv, write_wav, EventSink, RealMpvBridge, TestDir};
use velox_player::{MpvBridge, PlayerEvent, PropertyFormat, PropertyValue};
use velox_session::core::bridge::FENCE_PROPERTY;

#[derive(Debug, Clone)]
enum Record {
    Event(PlayerEvent),
    Fence(u64),
}

struct Sink {
    records: Mutex<Vec<Record>>,
    wake: Condvar,
}

impl Sink {
    fn new() -> Self {
        Self {
            records: Mutex::new(Vec::new()),
            wake: Condvar::new(),
        }
    }

    fn push(&self, record: Record) {
        self.records.lock().unwrap().push(record);
        self.wake.notify_all();
    }

    fn wait_fence(&self, number: u64) -> usize {
        let start = Instant::now();
        let mut records = self.records.lock().unwrap();
        loop {
            if let Some(index) = records
                .iter()
                .position(|record| matches!(record, Record::Fence(value) if *value == number))
            {
                return index;
            }
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "fence {number} never arrived; records: {records:?}"
            );
            let (guard, _) = self
                .wake
                .wait_timeout(records, Duration::from_millis(20))
                .unwrap();
            records = guard;
        }
    }

    fn wait_end(&self, entry: i64) {
        let start = Instant::now();
        let mut records = self.records.lock().unwrap();
        while !records.iter().any(|record| {
            matches!(record, Record::Event(PlayerEvent::EndFile { entry_id, .. }) if *entry_id == entry)
        }) {
            assert!(
                start.elapsed() < Duration::from_secs(3),
                "entry {entry} never ended; records: {records:?}"
            );
            let (guard, _) = self
                .wake
                .wait_timeout(records, Duration::from_millis(20))
                .unwrap();
            records = guard;
        }
    }

    fn snapshot(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }
}

impl EventSink for Sink {
    fn on_event(&self, event: PlayerEvent) {
        self.push(Record::Event(event));
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        if name == FENCE_PROPERTY {
            match value {
                PropertyValue::Int64(number) => self.push(Record::Fence(number as u64)),
                PropertyValue::Text(text) => {
                    if let Ok(number) = text.trim_matches('"').parse() {
                        self.push(Record::Fence(number));
                    }
                }
                _ => {}
            }
        }
    }
}

fn start_of(record: &Record) -> Option<i64> {
    match record {
        Record::Event(PlayerEvent::StartFile { entry_id }) => Some(*entry_id),
        _ => None,
    }
}

fn fence(bridge: &RealMpvBridge, number: u64) {
    bridge
        .command(&["set".into(), FENCE_PROPERTY.into(), number.to_string()])
        .expect("write fence");
}

fn load(bridge: &RealMpvBridge, path: &Path) -> i64 {
    load_url(bridge, &path.to_string_lossy())
}

fn load_url(bridge: &RealMpvBridge, url: &str) -> i64 {
    bridge
        .load_file(&[
            "loadfile".into(),
            url.to_string(),
            "replace".into(),
            "-1".into(),
        ])
        .expect("load file")
}

/// The two properties the core relies on for a replaced entry.
fn check_replaced(records: &[Record], entry: i64, fence_at: usize) -> bool {
    let started_before = records[..=fence_at]
        .iter()
        .any(|record| start_of(record) == Some(entry));
    let started_after = records[fence_at + 1..]
        .iter()
        .any(|record| start_of(record) == Some(entry));
    assert!(
        !started_after,
        "entry {entry} started after its fence at {fence_at}; around: {:?}",
        &records[fence_at.saturating_sub(5)..(fence_at + 8).min(records.len())]
    );
    started_before
}

struct Harness {
    _dir: TestDir,
    bridge: Arc<RealMpvBridge>,
    sink: Arc<Sink>,
    pump: Option<std::thread::JoinHandle<()>>,
    first: PathBuf,
    second: PathBuf,
    number: u64,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.finish();
    }
}

impl Harness {
    fn new(lib: &Path, name: &str) -> Self {
        let dir = TestDir::new(name);
        let first = dir.path().join("first.wav");
        let second = dir.path().join("second.wav");
        write_wav(&first, 600);
        write_wav(&second, 600);
        let bridge = Arc::new(RealMpvBridge::new(lib).expect("create real mpv"));
        bridge.set_option("mute", "yes").expect("mute");
        bridge.initialize().expect("initialize");
        bridge
            .observe_property(FENCE_PROPERTY, PropertyFormat::String)
            .expect("observe fence");
        let sink = Arc::new(Sink::new());
        let pump = bridge.spawn_pump(sink.clone());
        Self {
            _dir: dir,
            bridge,
            sink,
            pump: Some(pump),
            first,
            second,
            number: 0,
        }
    }

    fn next_fence(&mut self, superseded: &[i64]) -> (u64, Vec<bool>) {
        self.number += 1;
        let number = self.number;
        fence(&self.bridge, number);
        let at = self.sink.wait_fence(number);
        let records = self.sink.snapshot();
        let started = superseded
            .iter()
            .map(|entry| check_replaced(&records, *entry, at))
            .collect();
        (number, started)
    }

    fn finish(&mut self) {
        self.bridge.quit();
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

fn run_fence_scenarios(lib: &Path) {
    let mut h = Harness::new(lib, "real-fence");

    // 200 consecutive loads. A fence after load B decides entry A, which load
    // B replaced; entry B is decided by the following iteration's fence.
    let mut carried: Option<i64> = None;
    for _ in 0..200 {
        let a = load(&h.bridge, &h.first);
        let mut superseded: Vec<i64> = carried.take().into_iter().collect();
        superseded.push(a);
        let b = load(&h.bridge, &h.second);
        h.next_fence(&superseded);
        carried = Some(b);
    }
    h.bridge.command(&["stop".into()]).expect("stop");
    h.next_fence(&[carried.unwrap()]);
    eprintln!("consecutive loads: 200 checks passed");

    // 200 immediate stops, each followed by its fence.
    for _ in 0..200 {
        let entry = load(&h.bridge, &h.first);
        h.bridge.command(&["stop".into()]).expect("stop");
        h.next_fence(&[entry]);
    }
    eprintln!("immediate stop: 200 checks passed");

    // 200 replaced loads, waiting for the first entry to start so the
    // "started before the fence" half is exercised positively.
    carried = None;
    for _ in 0..200 {
        let a = load(&h.bridge, &h.first);
        let mut superseded: Vec<i64> = carried.take().into_iter().collect();
        superseded.push(a);
        let start = Instant::now();
        loop {
            if h.sink
                .snapshot()
                .iter()
                .any(|record| start_of(record) == Some(a))
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(2),
                "entry {a} never started"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let b = load(&h.bridge, &h.second);
        let (_, started) = h.next_fence(&superseded);
        assert!(
            started[superseded.len() - 1],
            "started entry {a} had no StartFile before fence"
        );
        carried = Some(b);
    }
    h.bridge.command(&["stop".into()]).expect("stop");
    h.next_fence(&[carried.unwrap()]);
    eprintln!("replaced load: 200 checks passed");

    // 500 random mixed histories.
    let mut rng = 0x5eed_1234_5678_9abcu64;
    let mut next = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        rng >> 16
    };
    carried = None;
    for _ in 0..500 {
        let mut superseded: Vec<i64> = carried.take().into_iter().collect();
        match next() % 4 {
            0 => {
                let a = load(&h.bridge, &h.first);
                carried = Some(a);
            }
            1 => {
                let a = load(&h.bridge, &h.first);
                let b = load(&h.bridge, &h.second);
                superseded.push(a);
                carried = Some(b);
            }
            2 => {
                let a = load(&h.bridge, &h.first);
                h.bridge.command(&["stop".into()]).expect("stop");
                superseded.push(a);
            }
            _ => {
                let a = load(&h.bridge, &h.first);
                let b = load(&h.bridge, &h.second);
                h.bridge.command(&["stop".into()]).expect("stop");
                superseded.extend([a, b]);
            }
        }
        h.next_fence(&superseded);
    }
    if let Some(entry) = carried {
        h.bridge.command(&["stop".into()]).expect("stop");
        h.next_fence(&[entry]);
    }
    eprintln!("random mix: 500 checks passed");
}

#[cfg(unix)]
fn open_fds_for_targets(targets: &[(u64, u64)]) -> usize {
    std::fs::read_dir("/dev/fd")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                        return false;
                    };
                    if name.parse::<i32>().is_err() {
                        return false;
                    }
                    std::fs::File::open(format!("/dev/fd/{name}"))
                        .and_then(|file| file.metadata())
                        .map(|meta| targets.contains(&(meta.dev(), meta.ino())))
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

struct PendingFd {
    entry: i64,
    raw: i32,
    expected: (u64, u64),
    fence: u64,
}

/// Closes a descriptor only after checking it still points to the original
/// file, so a wrong or duplicate close is caught.
fn close_ours(pending: PendingFd) {
    let file = unsafe { File::from_raw_fd(pending.raw) };
    let meta = file.metadata().expect("fstat before close");
    if (meta.dev(), meta.ino()) != pending.expected {
        std::mem::forget(file);
        panic!(
            "descriptor {} no longer points to the original file before fence {}",
            pending.raw, pending.fence
        );
    }
    drop(file);
}

fn open_fd_for(path: &Path) -> PendingFd {
    let file = File::open(path).expect("open fd");
    let meta = file.metadata().expect("metadata");
    let expected = (meta.dev(), meta.ino());
    let raw = file.into_raw_fd();
    PendingFd {
        entry: 0,
        raw,
        expected,
        fence: 0,
    }
}

/// 200 random "load, immediately replace, stop" histories with real
/// `fd://` descriptors, closed by the core's rule.
#[cfg(unix)]
fn run_descriptor_scenarios(lib: &Path) {
    let mut h = Harness::new(lib, "real-fence-fd");
    let paths = [h.first.clone(), h.second.clone()];
    let targets: Vec<(u64, u64)> = paths
        .iter()
        .map(|path| {
            let meta = std::fs::metadata(path).expect("metadata");
            (meta.dev(), meta.ino())
        })
        .collect();
    let baseline = open_fds_for_targets(&targets);
    let mut rng = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        rng >> 16
    };

    let mut active: Option<PendingFd> = None;
    for _ in 0..200 {
        h.number += 1;
        let fence_number = h.number;
        let mut current = open_fd_for(&h.first);
        let url = format!("fd://{}", current.raw);
        current.entry = load_url(&h.bridge, &url);
        let mut superseded: Vec<PendingFd> = Vec::new();
        if let Some(previous) = active.take() {
            superseded.push(previous);
        }
        match next() % 3 {
            0 => {
                // Immediately replaced by another descriptor.
                let mut replacement = open_fd_for(&h.second);
                let url = format!("fd://{}", replacement.raw);
                replacement.entry = load_url(&h.bridge, &url);
                superseded.push(current);
                active = Some(replacement);
            }
            1 => {
                // Immediately stopped.
                h.bridge.command(&["stop".into()]).expect("stop");
                superseded.push(current);
            }
            _ => {
                // Another load then stop.
                let mut replacement = open_fd_for(&h.second);
                let url = format!("fd://{}", replacement.raw);
                replacement.entry = load_url(&h.bridge, &url);
                superseded.push(current);
                h.bridge.command(&["stop".into()]).expect("stop");
                superseded.push(replacement);
            }
        }
        fence(&h.bridge, fence_number);
        let at = h.sink.wait_fence(fence_number);
        let records = h.sink.snapshot();
        for mut item in superseded {
            item.fence = fence_number;
            // A started entry is done with its descriptor once it has ended.
            if check_replaced(&records, item.entry, at) {
                h.sink.wait_end(item.entry);
            }
            close_ours(item);
        }
    }
    if let Some(item) = active.take() {
        // Resolve the last active entry with a final stop and fence.
        h.number += 1;
        let fence_number = h.number;
        h.bridge.command(&["stop".into()]).expect("stop");
        fence(&h.bridge, fence_number);
        let at = h.sink.wait_fence(fence_number);
        let records = h.sink.snapshot();
        if check_replaced(&records, item.entry, at) {
            h.sink.wait_end(item.entry);
        }
        close_ours(item);
    }
    eprintln!("descriptor ownership: 200 checks passed");
    h.finish();
    drop(h);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let open = open_fds_for_targets(&targets);
        if open == baseline {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "descriptor leak: {open} open, baseline {baseline}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn real_fence_decides_whether_replaced_entries_started() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    run_fence_scenarios(&lib);
}

#[cfg(unix)]
#[test]
fn real_fence_descriptor_ownership_has_no_leaks_or_wrong_closes() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    run_descriptor_scenarios(&lib);
}
