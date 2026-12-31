//! Seek bar pictures and the life of the current item.

use super::fakes::*;
use super::support::*;
use super::*;
use crate::{
    CFrameGrabberFactory, FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame,
    GrabberFactory, GrabberInfo, PreviewEvent, PreviewInput, PreviewListener, PreviewSetup,
    UnavailableReason,
};

#[derive(Default)]
struct Fake {
    opened: AtomicUsize,
    closed: AtomicUsize,
}

struct FakeFactory(Arc<Fake>);

impl GrabberFactory for FakeFactory {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError> {
        Ok(Arc::new(FakeGrabber(self.0.clone())))
    }
}

struct FakeGrabber(Arc<Fake>);

impl FrameGrabber for FakeGrabber {
    fn open(&self, _: Arc<PreviewInput>, _: GrabOptions) -> Result<GrabberInfo, GrabError> {
        self.0.opened.fetch_add(1, Ordering::SeqCst);
        Ok(GrabberInfo::default())
    }
    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        Ok(GrabbedFrame {
            time_ms: request.ms(),
            width: 8,
            height: 8,
            bgra: vec![128; 8 * 8 * 4],
        })
    }
    fn close(&self) {
        self.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Events(Mutex<Vec<PreviewEvent>>);

impl PreviewListener for Events {
    fn on_preview(&self, event: PreviewEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Events {
    fn any(&self, matches: impl Fn(&PreviewEvent) -> bool) -> bool {
        wait_until(Duration::from_secs(3), || {
            self.0.lock().unwrap().iter().any(&matches)
        })
    }
}

fn set_preview(env: &TestEnv, factory: Arc<dyn GrabberFactory>) -> Arc<Events> {
    let events = Arc::new(Events::default());
    env.session
        .set_preview(Some(PreviewSetup {
            factory,
            listener: events.clone(),
            options: GrabOptions::default(),
        }))
        .unwrap();
    events
}

/// Brings the item that is loading up to its first frame.
fn start(env: &TestEnv, name: &str, track: &str) {
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .last_load()
        .get(1)
        .is_some_and(|url| url.ends_with(name))));
    finish_open(env, name);
    set_duration(env, 100.0);
    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    let tracks = format!(r#"[{{"id":1,"type":"{track}"}}]"#);
    env.session
        .on_property_changed("track-list", PropertyValue::Text(tracks))
        .unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_settle();
}

fn open_two(env: &TestEnv) {
    let (a, _) = spill_queue_item(&env.dir, "a", 9140);
    let (b, _) = spill_queue_item(&env.dir, "b", 9141);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
}

fn picture_of(event: &PreviewEvent, at: u64) -> bool {
    matches!(event, PreviewEvent::Picture { for_ms, .. } if *for_ms == at)
}

#[test]
fn the_decoder_follows_the_item_and_leaves_no_old_pictures() {
    let env = test_env();
    let fake = Arc::new(Fake::default());
    let events = set_preview(&env, Arc::new(FakeFactory(fake.clone())));
    open_two(&env);
    start(&env, "a.mkv", "video");
    // Opened after the first frame, before any drag.
    assert!(wait_until(Duration::from_secs(3), || fake
        .opened
        .load(Ordering::SeqCst)
        == 1));
    env.session.preview_at(30_000);
    assert!(events.any(|event| picture_of(event, 30_000)));
    env.session.preview_end();
    env.session.next().unwrap();
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
    let seen = events.0.lock().unwrap().len();
    start(&env, "b.mkv", "video");
    env.session.preview_at(60_000);
    assert!(events.any(|event| picture_of(event, 60_000)));
    // The next item of a list has the same `open_id`; nothing of the one
    // before arrives after the switch all the same.
    assert!(events.0.lock().unwrap()[seen..]
        .iter()
        .all(|event| picture_of(event, 60_000)));
    env.session.close().unwrap();
    assert_eq!(fake.closed.load(Ordering::SeqCst), 2);
}

#[test]
fn background_releases_the_decoder_until_it_is_asked_for() {
    let env = test_env();
    let fake = Arc::new(Fake::default());
    let events = set_preview(&env, Arc::new(FakeFactory(fake.clone())));
    open_two(&env);
    start(&env, "a.mkv", "video");
    assert!(wait_until(Duration::from_secs(3), || fake
        .opened
        .load(Ordering::SeqCst)
        == 1));

    env.session.on_background().unwrap();
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.opened.load(Ordering::SeqCst), 1);

    env.session.preview_at(10_000);
    assert!(events.any(|event| picture_of(event, 10_000)));
    assert_eq!(fake.opened.load(Ordering::SeqCst), 2);
    env.session.close().unwrap();
}

#[test]
fn a_playback_library_without_the_functions_only_means_no_pictures() {
    let env = test_env();
    let events = set_preview(&env, Arc::new(CFrameGrabberFactory::new()));
    open_two(&env);
    start(&env, "a.mkv", "video");
    env.session.preview_at(10_000);
    assert!(events.any(|event| matches!(
        event,
        PreviewEvent::Unavailable {
            reason: UnavailableReason::Unsupported,
            ..
        }
    )));
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);
    env.session.close().unwrap();
}

#[test]
fn sound_alone_has_no_pictures() {
    let env = test_env();
    let fake = Arc::new(Fake::default());
    let events = set_preview(&env, Arc::new(FakeFactory(fake.clone())));
    open_two(&env);
    start(&env, "a.mkv", "audio");
    env.session.preview_at(10_000);
    assert!(events.any(|event| matches!(
        event,
        PreviewEvent::Unavailable {
            reason: UnavailableReason::AudioOnly,
            ..
        }
    )));
    assert_eq!(fake.opened.load(Ordering::SeqCst), 0);
    env.session.close().unwrap();
}
