//! The engine with a fake decoder and a slow source.

use crate::common;

use common::{wait_until, Events, FakeFactory, FakeSource, Plan, MB};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use velox_preview::bars::{BarSurvey, BarsReport};
use velox_preview::{
    BarsJob, EngineConfig, GrabError, GrabOptions, GrabRequest, Opened, Opener, Outbox, Playback,
    PreviewCache, PreviewEngine, PreviewEvent, PreviewIdentity, UnavailableReason,
};

const LONG: Duration = Duration::from_secs(10);

struct Rig {
    runtime: tokio::runtime::Runtime,
    source: Arc<FakeSource>,
    factory: Arc<FakeFactory>,
    events: Arc<Events>,
    outbox: Outbox,
}

impl Rig {
    fn new(plan: Plan) -> Self {
        let events = Arc::new(Events::default());
        Self {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap(),
            source: FakeSource::new(64 * MB),
            factory: FakeFactory::new(plan),
            outbox: Outbox::new(Arc::clone(&events) as _),
            events,
        }
    }

    fn start(
        &self,
        local: bool,
        fetch_ahead: bool,
        cache: Option<Arc<PreviewCache>>,
    ) -> PreviewEngine {
        self.start_with(local, fetch_ahead, cache, None)
    }

    fn start_with(
        &self,
        local: bool,
        fetch_ahead: bool,
        cache: Option<Arc<PreviewCache>>,
        bars: Option<BarsJob>,
    ) -> PreviewEngine {
        let source = Arc::clone(&self.source);
        let opener: Opener = Box::new(move |_| {
            let source = Arc::clone(&source);
            Box::pin(async move {
                Ok(Opened {
                    identity: Some(PreviewIdentity {
                        source: "s1".into(),
                        path: "film".into(),
                        size: 64 * MB,
                        modified: None,
                    }),
                    source,
                    hold: None,
                    local,
                })
            })
        });
        PreviewEngine::start(
            EngineConfig {
                open_id: 7,
                duration_ms: 3_600_000,
                local,
                options: GrabOptions::default(),
                cache,
                fetch_ahead,
                bars,
            },
            Arc::clone(&self.factory) as _,
            opener,
            self.runtime.handle().clone(),
            self.outbox.sender(),
        )
    }

    fn grabs(&self) -> Vec<GrabRequest> {
        self.factory.log.grabs.lock().unwrap().clone()
    }

    fn shows(&self, for_ms: u64, time_ms: u64) -> bool {
        wait_until(LONG, || {
            self.events.pictures().last() == Some(&(for_ms, time_ms))
        })
    }
}

#[test]
fn a_drag_gives_a_jpeg_of_the_frame() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, None);
    engine.preview_at(41_000);
    assert!(rig.shows(41_000, 40_000));
    let PreviewEvent::Picture {
        open_id,
        jpeg,
        width,
        height,
        ..
    } = rig.events.all()[0].clone()
    else {
        panic!("not a picture");
    };
    assert_eq!((open_id, width, height), (7, 64, 36));
    assert_eq!(jpeg[..2], [0xFF, 0xD8]);
    assert_eq!(jpeg[jpeg.len() - 2..], [0xFF, 0xD9]);
}

#[test]
fn thirty_jumps_in_a_second_do_not_queue_thirty_frames() {
    let rig = Rig::new(Plan::default());
    rig.source.delay_ms.store(150, Ordering::SeqCst);
    let engine = rig.start(false, false, None);
    for i in 0..30u64 {
        engine.preview_at(100_000 * (i + 1));
        std::thread::sleep(Duration::from_millis(33));
    }
    let stopped = Instant::now();
    assert!(rig.shows(3_000_000, 3_000_000));
    // At most the frame under way and then the last one: 2 reads of 150 ms.
    assert!(
        stopped.elapsed() < Duration::from_millis(900),
        "{:?}",
        stopped.elapsed()
    );
    assert!(rig.grabs().len() <= 8, "{}", rig.grabs().len());
    assert_eq!(rig.factory.log.overlapped.load(Ordering::SeqCst), 0);
}

#[test]
fn a_resting_finger_on_a_local_file_ends_on_the_exact_frame() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(true, false, None);
    engine.preview_at(44_000);
    assert!(rig.shows(44_000, 44_000));
    assert_eq!(
        rig.grabs(),
        [
            GrabRequest::Keyframe { ms: 40_000 },
            GrabRequest::Exact { ms: 44_000 }
        ]
    );
}

fn exact_grabs(rig: &Rig) -> usize {
    rig.grabs()
        .iter()
        .filter(|grab| matches!(grab, GrabRequest::Exact { .. }))
        .count()
}

#[test]
fn a_resting_finger_on_a_network_file_ends_on_the_exact_frame() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, None);
    engine.preview_at(44_000);
    assert!(rig.shows(44_000, 44_000));
}

#[test]
fn lifting_gives_the_exact_frame_up_and_that_is_no_failure() {
    let rig = Rig::new(Plan {
        exact_decode: Duration::from_millis(1_500),
        ..Plan::default()
    });
    let engine = rig.start(false, false, None);
    // More often than the failures that give a file up.
    for round in 1..=12u64 {
        let target = round * 100_000 + 4_000;
        let away = target + 1_800_000;
        let before = exact_grabs(&rig);
        engine.preview_at(target);
        assert!(wait_until(LONG, || exact_grabs(&rig) > before));
        let lifted = Instant::now();
        engine.preview_end();
        engine.preview_at(away);
        assert!(rig.shows(away, away / 10_000 * 10_000));
        assert!(
            lifted.elapsed() < Duration::from_millis(500),
            "{:?}",
            lifted.elapsed()
        );
        engine.preview_end();
    }
    assert!(!rig
        .events
        .all()
        .iter()
        .any(|event| matches!(event, PreviewEvent::Unavailable { .. })));
}

#[test]
fn an_exact_frame_is_given_two_seconds_and_then_not_tried_again() {
    let rig = Rig::new(Plan {
        exact_decode: Duration::from_secs(60),
        ..Plan::default()
    });
    let engine = rig.start(false, false, None);
    engine.preview_at(44_000);
    assert!(wait_until(LONG, || exact_grabs(&rig) == 1));
    std::thread::sleep(Duration::from_millis(2_300));
    engine.preview_at(54_500);
    assert!(rig.shows(54_500, 50_000));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(exact_grabs(&rig), 1);
}

#[test]
fn a_read_that_hangs_is_given_up_with_the_exact_frame() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, None);
    engine.preview_at(40_000);
    assert!(rig.shows(40_000, 40_000));
    rig.source.delay_ms.store(5_000, Ordering::SeqCst);
    engine.preview_at(1_804_000);
    assert!(wait_until(LONG, || !rig.grabs().is_empty()));
    std::thread::sleep(Duration::from_millis(100));
    rig.source.delay_ms.store(0, Ordering::SeqCst);
    engine.preview_end();
    let lifted = Instant::now();
    engine.preview_at(40_000);
    engine.preview_at(900_000);
    assert!(rig.shows(900_000, 900_000));
    assert!(
        lifted.elapsed() < Duration::from_secs(6),
        "{:?}",
        lifted.elapsed()
    );
}

#[test]
fn stopping_ends_every_thread_within_a_second_even_mid_read() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, None);
    engine.preview_at(10_000);
    assert!(rig.shows(10_000, 10_000));
    rig.source.silent.store(true, Ordering::SeqCst);
    engine.preview_at(3_000_000);
    assert!(wait_until(LONG, || rig.grabs().len() == 2));
    let started = Instant::now();
    engine.stop();
    assert!(engine.wait_stopped(Duration::from_secs(1)));
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(rig.factory.log.closed.load(Ordering::SeqCst), 1);
}

#[test]
fn nothing_is_delivered_about_a_retired_file() {
    let rig = Rig::new(Plan {
        decode: Duration::from_millis(100),
        ..Plan::default()
    });
    let engine = rig.start(false, false, None);
    engine.preview_at(10_000);
    assert!(wait_until(LONG, || rig.grabs().len() == 1));
    rig.outbox.retire().wait(LONG);
    assert!(rig.events.all().is_empty());
    engine.preview_at(500_000);
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.events.all().is_empty());
}

#[test]
fn a_network_file_opens_once_enough_is_buffered() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, None);
    engine.set_playback(Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(9_000),
        buffered_to_end: false,
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(rig.factory.log.created.load(Ordering::SeqCst), 0);
    assert!(rig.source.sizes().is_empty());
    engine.set_playback(Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(10_000),
        buffered_to_end: false,
    });
    assert!(wait_until(LONG, || rig
        .factory
        .log
        .created
        .load(Ordering::SeqCst)
        == 1));
}

#[test]
fn kept_pictures_are_shown_without_fetching_again() {
    let scratch = std::env::temp_dir().join(format!("velox-preview-engine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let cache = PreviewCache::new(&scratch);
    let rig = Rig::new(Plan::default());
    let engine = rig.start(false, false, Some(Arc::clone(&cache)));
    engine.preview_at(40_000);
    assert!(rig.shows(40_000, 40_000));
    assert!(wait_until(LONG, || cache.size() > 0));
    engine.stop();
    assert!(engine.wait_stopped(LONG));

    let engine = rig.start(false, false, Some(Arc::clone(&cache)));
    engine.preview_at(41_000);
    assert!(rig.shows(41_000, 40_000));
    assert_eq!(rig.grabs().len(), 1);
    drop(engine);
    let _ = std::fs::remove_dir_all(&scratch);
}

#[test]
fn fetching_ahead_runs_without_a_finger_and_stops_when_told() {
    let rig = Rig::new(Plan::default());
    let engine = rig.start(true, true, None);
    assert!(wait_until(LONG, || rig.grabs().len() >= 100));
    engine.set_fetch_ahead(false);
    std::thread::sleep(Duration::from_millis(50));
    let after = rig.grabs().len();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(rig.grabs().len(), after);
    assert!(rig.events.all().is_empty());
}

fn unavailable(rig: &Rig, reason: UnavailableReason) -> bool {
    wait_until(LONG, || {
        rig.events
            .all()
            .contains(&PreviewEvent::Unavailable { open_id: 7, reason })
    })
}

#[test]
fn a_file_the_decoder_refuses_says_so_and_is_left_alone() {
    let rig = Rig::new(Plan {
        open_error: Some(GrabError::Unsupported),
        ..Plan::default()
    });
    let engine = rig.start(false, true, None);
    engine.preview_at(10_000);
    assert!(unavailable(&rig, UnavailableReason::Unsupported));
    engine.preview_end();
    engine.preview_at(20_000);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(rig.factory.log.created.load(Ordering::SeqCst), 1);
    assert_eq!(rig.factory.log.closed.load(Ordering::SeqCst), 1);
    assert_eq!(rig.events.all().len(), 2, "told once per drag");
}

#[test]
fn a_failed_open_is_tried_again_on_the_next_drag() {
    let rig = Rig::new(Plan {
        open_error: Some(GrabError::Read),
        ..Plan::default()
    });
    let engine = rig.start(false, false, None);
    engine.preview_at(10_000);
    assert!(unavailable(&rig, UnavailableReason::ReadFailed));
    rig.factory.plan.lock().unwrap().open_error = None;
    engine.preview_end();
    engine.preview_at(10_000);
    assert!(rig.shows(10_000, 10_000));
}

#[test]
fn a_decoder_that_panics_takes_nothing_down() {
    let rig = Rig::new(Plan {
        panics: true,
        ..Plan::default()
    });
    let engine = rig.start(false, true, None);
    engine.set_playback(Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(60_000),
        buffered_to_end: false,
    });
    for i in 1..10 {
        engine.preview_at(i * 100_000);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(unavailable(&rig, UnavailableReason::Unsupported));
    engine.stop();
    assert!(engine.wait_stopped(LONG));
}

/// Time from `preview_at` to the event, with a decoder that takes no time.
fn overhead(fetch_ahead: bool, kept: bool) -> (Duration, Duration) {
    let rig = Rig::new(Plan {
        size: (640, 360),
        ..Plan::default()
    });
    let engine = rig.start(false, fetch_ahead, None);
    engine.set_playback(Playback {
        position_ms: 0,
        buffered_ahead_ms: Some(60_000),
        buffered_to_end: false,
    });
    engine.preview_at(0);
    assert!(wait_until(LONG, || !rig.events.all().is_empty()));
    engine.preview_end();
    let mut times = Vec::new();
    for i in 1..=60u64 {
        // Far from anything fetched ahead, or back on the same few frames.
        let target = if kept { 0 } else { 1_000_000 + i * 30_000 };
        engine.preview_end();
        let seen = rig.events.all().len();
        let started = Instant::now();
        engine.preview_at(target);
        let arrived = || {
            rig.events
                .seen
                .lock()
                .unwrap()
                .iter()
                .skip(seen)
                .find_map(|(at, event)| {
                    matches!(event, PreviewEvent::Picture { time_ms, .. } if *time_ms == target)
                        .then(|| at.duration_since(started))
                })
        };
        assert!(wait_until(LONG, || arrived().is_some()));
        times.push(arrived().unwrap());
    }
    times.sort_unstable();
    (times[times.len() / 2], times[times.len() * 95 / 100])
}

#[test]
#[ignore = "a measurement; run with --release --ignored --nocapture"]
fn measure_overhead() {
    for fetch_ahead in [false, true] {
        for kept in [true, false] {
            let (median, p95) = overhead(fetch_ahead, kept);
            println!("fetch_ahead={fetch_ahead} kept={kept}: median {median:?}, 95% {p95:?}");
        }
    }
}

/// A survey of the rig's film, and what it reports.
fn survey(urgent: bool) -> (BarsJob, Arc<Mutex<Vec<BarsReport>>>) {
    let reports = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&reports);
    let job = BarsJob {
        survey: Arc::new(Mutex::new(BarSurvey::new(3_600_000))),
        report: Arc::new(move |report| told.lock().unwrap().push(report)),
        urgent,
    };
    (job, reports)
}

fn barred() -> Plan {
    Plan {
        bar: 6,
        ..Plan::default()
    }
}

#[test]
fn a_survey_fetches_eight_frames_and_reports_the_bars() {
    let rig = Rig::new(barred());
    let (job, reports) = survey(false);
    let engine = rig.start_with(true, false, None, Some(job));
    assert!(wait_until(LONG, || !reports.lock().unwrap().is_empty()));
    let report = reports.lock().unwrap()[0];
    assert_eq!((report.bars.top, report.bars.left), (7.0 / 36.0, 0.0));
    assert_eq!(report.bars.bottom, report.bars.top);
    assert_eq!(report.counted, 8);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(rig.grabs().len(), 8);
    assert_eq!(
        rig.grabs()[0],
        GrabRequest::Keyframe { ms: 290_000 },
        "the keyframe nearest 8%"
    );
    assert!(rig.events.all().is_empty());
    drop(engine);
}

#[test]
fn a_survey_of_a_network_file_waits_for_buffer_unless_urgent() {
    let rig = Rig::new(barred());
    let (job, reports) = survey(false);
    let engine = rig.start_with(false, false, None, Some(job.clone()));
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(rig.factory.log.created.load(Ordering::SeqCst), 0);
    engine.set_bars(Some(BarsJob {
        urgent: true,
        ..job
    }));
    assert!(wait_until(LONG, || !reports.lock().unwrap().is_empty()));
    assert_eq!(rig.grabs().len(), 8);
}

#[test]
fn a_file_the_decoder_cannot_do_has_no_bars() {
    let rig = Rig::new(Plan {
        open_error: Some(GrabError::Unsupported),
        ..barred()
    });
    let (job, reports) = survey(false);
    let _engine = rig.start_with(true, false, None, Some(job));
    assert!(wait_until(LONG, || !reports.lock().unwrap().is_empty()));
    let report = reports.lock().unwrap()[0];
    assert!(report.bars.is_none() && !report.keep);
}
