//! Cutting black bars while items come and go.

use super::fakes::*;
use super::support::*;
use super::*;
use crate::core::types::TrackWrite;
use crate::{
    BarsState, FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame, GrabberFactory,
    GrabberInfo, PictureSettings, PreviewEvent, PreviewInput, PreviewListener, PreviewPolicy,
    PreviewSetup, Recalled, SubtitlePlacement, SubtitleStyle, TrackMemory, UnavailableReason,
    VideoFit,
};
use velox_preview::bars::{Bars, FoundBars};

/// A decoder whose frames have a sixth of their height black, above and below.
#[derive(Default)]
struct Fake {
    grabs: AtomicUsize,
    closed: AtomicUsize,
    /// While set, a frame is not handed over.
    held: AtomicBool,
}

struct Factory(Arc<Fake>);

impl GrabberFactory for Factory {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError> {
        Ok(Arc::new(Grabber(self.0.clone())))
    }
}

struct Grabber(Arc<Fake>);

impl FrameGrabber for Grabber {
    fn open(&self, _: Arc<PreviewInput>, _: GrabOptions) -> Result<GrabberInfo, GrabError> {
        Ok(GrabberInfo::default())
    }
    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        self.0.grabs.fetch_add(1, Ordering::SeqCst);
        wait_until(Duration::from_secs(5), || {
            !self.0.held.load(Ordering::SeqCst)
        });
        let mut bgra = vec![200; 64 * 36 * 4];
        bgra[..64 * 6 * 4].fill(0);
        bgra[64 * 30 * 4..].fill(0);
        Ok(GrabbedFrame {
            time_ms: request.ms(),
            width: 64,
            height: 36,
            bgra,
        })
    }
    fn close(&self) {
        self.0.closed.fetch_add(1, Ordering::SeqCst);
    }
}

/// Seven of 36 rows, the bar and its pixel of margin, above and below.
const FOUND: BarsState = BarsState::Found {
    top: 7.0 / 36.0,
    bottom: 7.0 / 36.0,
    left: 0.0,
    right: 0.0,
};
const CROP: &str = "1920x660+0+210";

fn search(env: &TestEnv) -> Arc<Fake> {
    let fake = Arc::new(Fake::default());
    env.session.set_bar_search(Arc::new(Factory(fake.clone())));
    fake
}

fn crop(env: &TestEnv, on: bool) {
    let picture = PictureSettings {
        crop_bars: on,
        ..PictureSettings::default()
    };
    env.session.set_picture(picture).unwrap();
    env.session.test_settle();
}

/// Brings the item that is loading up to its first frame.
fn start(env: &TestEnv, name: &str) {
    start_unsized(env, name);
    tell_size(env);
}

fn tell_size(env: &TestEnv) {
    let params = PropertyValue::Text(r#"{"w":1920,"h":1080}"#.into());
    env.session
        .on_property_changed("video-params", params)
        .unwrap();
    env.session.test_settle();
}

/// Like `start`, with the picture's size still to come.
fn start_unsized(env: &TestEnv, name: &str) {
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .last_load()
        .get(1)
        .is_some_and(|url| url.ends_with(name))));
    finish_open(env, name);
    set_duration(env, 100.0);
    let properties = [
        ("seekable", PropertyValue::Flag(true)),
        (
            "track-list",
            PropertyValue::Text(r#"[{"id":1,"type":"video"}]"#.into()),
        ),
    ];
    for (property, value) in properties {
        env.session.on_property_changed(property, value).unwrap();
    }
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

fn bars(env: &TestEnv) -> BarsState {
    env.session.state().bars
}

fn settles_on(env: &TestEnv, wanted: BarsState) {
    assert!(
        wait_until(Duration::from_secs(3), || bars(env) == wanted),
        "{:?}",
        bars(env)
    );
}

/// Every `video-crop` written to the player, in order.
fn crops(env: &TestEnv) -> Vec<String> {
    let props = env.bridge.string_props.lock().unwrap();
    props
        .iter()
        .filter(|(name, _)| name == "video-crop")
        .map(|(_, value)| value.clone())
        .collect()
}

fn writes_crop(env: &TestEnv, wanted: &str) {
    assert!(
        wait_until(Duration::from_secs(3), || {
            env.clock.advance(Duration::from_millis(200));
            env.session.test_settle();
            crops(env).last().is_some_and(|value| value == wanted)
        }),
        "{:?}",
        crops(env)
    );
}

fn load_options(env: &TestEnv) -> String {
    env.bridge.last_load()[4].clone()
}

#[test]
fn switching_on_and_off_while_playing() {
    let env = test_env();
    let fake = search(&env);
    open_two(&env);
    start(&env, "a.mkv");
    // Switched off, not one frame is fetched.
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.grabs.load(Ordering::SeqCst), 0);
    assert_eq!(bars(&env), BarsState::Unknown);

    crop(&env, true);
    settles_on(&env, FOUND);
    writes_crop(&env, CROP);
    // Eight frames, then the decoder is let go.
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
    assert_eq!(fake.grabs.load(Ordering::SeqCst), 8);

    crop(&env, false);
    writes_crop(&env, "");
    assert_eq!(bars(&env), BarsState::Unknown);
    // What was found is still there.
    crop(&env, true);
    settles_on(&env, FOUND);
    writes_crop(&env, CROP);
    assert_eq!(fake.grabs.load(Ordering::SeqCst), 8);
    env.session.close().unwrap();
}

#[test]
fn switching_off_while_searching_stops_the_search() {
    let env = test_env();
    let fake = search(&env);
    fake.held.store(true, Ordering::SeqCst);
    crop(&env, true);
    open_two(&env);
    start(&env, "a.mkv");
    assert!(wait_until(Duration::from_secs(3), || fake
        .grabs
        .load(Ordering::SeqCst)
        == 1));
    assert_eq!(bars(&env), BarsState::Finding);
    crop(&env, false);
    fake.held.store(false, Ordering::SeqCst);
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
    assert_eq!(fake.grabs.load(Ordering::SeqCst), 1);
    assert_eq!(bars(&env), BarsState::Unknown);
    assert!(crops(&env).is_empty());
    env.session.close().unwrap();
}

#[test]
fn an_item_left_while_searching_leaves_nothing_behind() {
    let env = test_env();
    let fake = search(&env);
    fake.held.store(true, Ordering::SeqCst);
    crop(&env, true);
    open_two(&env);
    start(&env, "a.mkv");
    assert!(wait_until(Duration::from_secs(3), || fake
        .grabs
        .load(Ordering::SeqCst)
        == 1));
    env.session.next().unwrap();
    env.session.test_settle();
    fake.held.store(false, Ordering::SeqCst);
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .last_load()[1]
        .ends_with("b.mkv")));
    assert!(load_options(&env).contains("video-crop=,"));
    assert!(crops(&env).is_empty());
    start(&env, "b.mkv");
    settles_on(&env, FOUND);
    env.session.close().unwrap();
}

#[test]
fn a_result_of_this_session_is_there_before_the_first_frame() {
    let env = test_env();
    let fake = search(&env);
    crop(&env, true);
    open_two(&env);
    start(&env, "a.mkv");
    assert!(load_options(&env).contains("video-crop=,"));
    settles_on(&env, FOUND);
    env.session.next().unwrap();
    start(&env, "b.mkv");
    // Each load says what to cut, so nothing is carried over.
    assert!(load_options(&env).contains("video-crop=,"));
    settles_on(&env, FOUND);
    let grabbed = fake.grabs.load(Ordering::SeqCst);

    // These files are in no library that would keep it.
    env.session.previous().unwrap();
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .last_load()[1]
        .ends_with("a.mkv")));
    assert!(load_options(&env).contains(&format!("video-crop={CROP},")));
    start(&env, "a.mkv");
    assert_eq!(bars(&env), FOUND);
    assert_eq!(fake.grabs.load(Ordering::SeqCst), grabbed);
    env.session.close().unwrap();
}

#[derive(Default)]
struct Memory {
    bars: Option<FoundBars>,
    writes: Mutex<Vec<TrackWrite>>,
}

impl TrackMemory for Memory {
    fn recall(&self) -> Recalled {
        Recalled::default()
    }
    fn bars(&self) -> Option<FoundBars> {
        self.bars
    }
    fn write(&self, write: TrackWrite) -> Result<(), String> {
        self.writes.lock().unwrap().push(write);
        Ok(())
    }
}

fn open_remembering(env: &TestEnv, memory: Arc<Memory>) {
    let path = env.dir.path().join("a.mkv");
    std::fs::write(&path, b"video").unwrap();
    let mut resolver = TestResolver::local(path, "a.mkv");
    resolver.memory = Some(memory);
    let item = QueueItem {
        key: "a".into(),
        title: "a".into(),
        subtitle: None,
        file_id: Some(9140),
        resolver: Arc::new(resolver),
    };
    env.session
        .open_queue(vec![item], 0usize, StartAt::Beginning, false)
        .unwrap();
}

#[test]
fn a_kept_result_cuts_the_first_frame_without_a_search() {
    let env = test_env();
    let fake = search(&env);
    let kept = Bars {
        top: 0.1,
        bottom: 0.1,
        ..Bars::default()
    };
    let memory = Arc::new(Memory {
        bars: Some(FoundBars {
            bars: kept,
            rect: kept.crop(1920, 1080, 0),
        }),
        ..Memory::default()
    });
    crop(&env, true);
    open_remembering(&env, memory);
    assert!(wait_until(Duration::from_secs(3), || !env
        .bridge
        .last_load()
        .is_empty()));
    assert!(load_options(&env).contains("video-crop=1920x864+0+108,"));
    start(&env, "a.mkv");
    assert!(matches!(bars(&env), BarsState::Found { top, .. } if top == 0.1));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(fake.grabs.load(Ordering::SeqCst), 0);
    env.session.close().unwrap();
}

#[test]
fn a_new_result_is_handed_to_be_kept() {
    let env = test_env();
    let _fake = search(&env);
    let memory = Arc::new(Memory::default());
    crop(&env, true);
    open_remembering(&env, memory.clone());
    start(&env, "a.mkv");
    settles_on(&env, FOUND);
    assert!(wait_until(Duration::from_secs(3), || {
        memory.writes.lock().unwrap().iter().any(|write| {
            matches!(write, TrackWrite::Bars(found)
                if found.rect.is_some_and(|rect| rect.to_string() == CROP))
        })
    }));
    env.session.close().unwrap();
}

#[derive(Default)]
struct Pictures(Mutex<Vec<PreviewEvent>>);

impl PreviewListener for Pictures {
    fn on_preview(&self, event: PreviewEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Pictures {
    fn any(&self, matches: impl Fn(&PreviewEvent) -> bool) -> bool {
        wait_until(Duration::from_secs(3), || {
            self.0.lock().unwrap().iter().any(&matches)
        })
    }
}

fn pictures(env: &TestEnv, fake: &Arc<Fake>) -> Arc<Pictures> {
    let events = Arc::new(Pictures::default());
    env.session
        .set_preview(Some(PreviewSetup {
            factory: Arc::new(Factory(fake.clone())),
            listener: events.clone(),
            options: GrabOptions::default(),
        }))
        .unwrap();
    events
}

#[test]
fn a_finger_is_served_while_the_search_runs() {
    let env = test_env();
    let fake = Arc::new(Fake::default());
    let events = pictures(&env, &fake);
    fake.held.store(true, Ordering::SeqCst);
    crop(&env, true);
    open_two(&env);
    start(&env, "a.mkv");
    env.session.preview_at(30_000);
    fake.held.store(false, Ordering::SeqCst);
    assert!(events.any(|event| { matches!(event, PreviewEvent::Picture { for_ms: 30_000, .. }) }));
    settles_on(&env, FOUND);
    env.session.close().unwrap();
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
}

#[test]
fn with_pictures_switched_off_the_decoder_only_searches() {
    let env = test_env();
    let fake = Arc::new(Fake::default());
    let events = pictures(&env, &fake);
    env.session.set_preview_policy(PreviewPolicy {
        enabled: false,
        fetch_ahead: false,
    });
    fake.held.store(true, Ordering::SeqCst);
    crop(&env, true);
    open_two(&env);
    start(&env, "a.mkv");
    env.session.preview_at(30_000);
    assert!(events.any(|event| matches!(
        event,
        PreviewEvent::Unavailable {
            reason: UnavailableReason::Disabled,
            ..
        }
    )));
    fake.held.store(false, Ordering::SeqCst);
    settles_on(&env, FOUND);
    assert!(wait_until(Duration::from_secs(3), || fake
        .closed
        .load(Ordering::SeqCst)
        == 1));
    assert_eq!(events.0.lock().unwrap().len(), 1);
    env.session.close().unwrap();
}

/// The rectangles of the results handed to the memory, in order.
fn kept_rects(memory: &Memory) -> Vec<Option<String>> {
    let writes = memory.writes.lock().unwrap();
    writes
        .iter()
        .filter_map(|write| match write {
            TrackWrite::Bars(found) => Some(found.rect.map(|rect| rect.to_string())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_result_without_a_rectangle_gets_one_when_the_size_arrives() {
    let env = test_env();
    let _fake = search(&env);
    let memory = Arc::new(Memory::default());
    crop(&env, true);
    open_remembering(&env, memory.clone());
    start_unsized(&env, "a.mkv");
    settles_on(&env, FOUND);
    assert!(wait_until(Duration::from_secs(3), || kept_rects(&memory) == [None]));
    tell_size(&env);
    writes_crop(&env, CROP);
    let both = [None, Some(CROP.to_string())];
    assert!(
        wait_until(Duration::from_secs(3), || kept_rects(&memory) == both),
        "{:?}",
        kept_rects(&memory)
    );
    env.session.close().unwrap();
}

#[test]
fn a_result_kept_without_a_rectangle_is_completed() {
    let env = test_env();
    let _fake = search(&env);
    let bars = Bars {
        top: 0.1,
        bottom: 0.1,
        ..Bars::default()
    };
    let memory = Arc::new(Memory {
        bars: Some(FoundBars { bars, rect: None }),
        ..Memory::default()
    });
    crop(&env, true);
    open_remembering(&env, memory.clone());
    start(&env, "a.mkv");
    writes_crop(&env, "1920x864+0+108");
    let completed = [Some("1920x864+0+108".to_string())];
    assert!(wait_until(Duration::from_secs(3), || kept_rects(&memory) == completed));
    env.session.close().unwrap();
}

/// The `sub-scale` last written to the player.
fn writes_scale(env: &TestEnv, wanted: &str) {
    writes_property(env, "sub-scale", wanted);
}

fn writes_property(env: &TestEnv, property: &str, wanted: &str) {
    let last = || {
        let props = env.bridge.string_props.lock().unwrap();
        props
            .iter()
            .rev()
            .find(|(name, _)| name == property)
            .map(|(_, value)| value.clone())
    };
    assert!(
        wait_until(Duration::from_secs(3), || {
            env.clock.advance(Duration::from_millis(200));
            env.session.test_settle();
            last().as_deref() == Some(wanted)
        }),
        "wanted {wanted}, last {:?}",
        last()
    );
}

#[test]
fn text_is_drawn_larger_for_a_picture_cut_shorter() {
    let env = test_env();
    let _fake = search(&env);
    open_two(&env);
    start(&env, "a.mkv");
    let style = SubtitleStyle {
        size_percent: 120,
        ..SubtitleStyle::default()
    };
    env.session.set_subtitle_style(style).unwrap();
    writes_scale(&env, "1.20");

    // 660 of 1080 lines are kept.
    crop(&env, true);
    writes_crop(&env, CROP);
    writes_scale(&env, "1.96");

    // A filled window sizes the text itself.
    let filled = PictureSettings {
        fit: VideoFit::Fill,
        crop_bars: true,
        ..PictureSettings::default()
    };
    env.session.set_picture(filled).unwrap();
    writes_scale(&env, "1.20");
    crop(&env, true);
    writes_scale(&env, "1.96");
    // Below the picture the layout's own percentage is made up for as well.
    let below = SubtitlePlacement {
        below_picture: true,
        scale_percent: 150,
        ..SubtitlePlacement::default()
    };
    env.session.set_subtitle_placement(below).unwrap();
    writes_scale(&env, "2.95");
    crop(&env, false);
    writes_scale(&env, "1.80");
    crop(&env, true);
    writes_scale(&env, "2.95");
    env.session
        .set_subtitle_placement(SubtitlePlacement::default())
        .unwrap();
    writes_scale(&env, "1.96");

    // Subtitles made of pictures keep their size.
    let tracks = r#"[{"id":1,"type":"video"},
        {"id":1,"type":"sub","codec":"hdmv_pgs_subtitle","selected":true}]"#;
    env.session
        .on_property_changed("track-list", PropertyValue::Text(tracks.into()))
        .unwrap();
    writes_scale(&env, "1.20");
    env.session
        .on_property_changed(
            "track-list",
            PropertyValue::Text(tracks.replace("hdmv_pgs_subtitle", "subrip")),
        )
        .unwrap();
    writes_scale(&env, "1.96");

    crop(&env, false);
    writes_scale(&env, "1.20");
    env.session.close().unwrap();
}

#[test]
fn each_subtitle_is_made_up_for_by_its_own_format() {
    let env = test_env();
    let _fake = search(&env);
    open_two(&env);
    start(&env, "a.mkv");
    let style = SubtitleStyle {
        size_percent: 120,
        ..SubtitleStyle::default()
    };
    env.session.set_subtitle_style(style.clone()).unwrap();
    crop(&env, true);
    writes_crop(&env, CROP);
    writes_scale(&env, "1.96");
    let written = |name: &str| {
        let props = env.bridge.string_props.lock().unwrap();
        props.iter().any(|(property, _)| property == name)
    };
    assert!(!written("secondary-sub-scale"));

    let show = |first: &str, second: &str| {
        let tracks = format!(
            r#"[{{"id":1,"type":"video"}},
            {{"id":1,"type":"sub","codec":"{first}","selected":true,"main-selection":0}},
            {{"id":2,"type":"sub","codec":"{second}","selected":true,"main-selection":1}}]"#
        );
        env.session
            .on_property_changed("track-list", PropertyValue::Text(tracks))
            .unwrap();
    };
    let scales = |first: &str, second: &str| {
        writes_scale(&env, first);
        writes_property(&env, "secondary-sub-scale", second);
    };
    // The library lays styled subtitles out over the whole picture, and the
    // second subtitle keeps its styles too.
    for (first, second, wanted) in [
        ("subrip", "subrip", ["1.96", "1.96"]),
        ("ass", "subrip", ["1.20", "1.96"]),
        ("ssa", "ass", ["1.20", "1.20"]),
        ("subrip", "ssa", ["1.96", "1.20"]),
        ("hdmv_pgs_subtitle", "subrip", ["1.20", "1.96"]),
        ("ass", "hdmv_pgs_subtitle", ["1.20", "1.20"]),
    ] {
        show(first, second);
        scales(wanted[0], wanted[1]);
    }

    // The layout's percentage reaches both.
    show("ass", "subrip");
    let below = SubtitlePlacement {
        below_picture: true,
        scale_percent: 150,
        ..SubtitlePlacement::default()
    };
    env.session.set_subtitle_placement(below).unwrap();
    scales("1.80", "2.95");
    crop(&env, false);
    scales("1.80", "1.80");
    env.session.close().unwrap();
}

#[test]
fn overridden_styled_subtitles_are_not_made_up_for() {
    let env = test_env_with(|options| options.player.subtitle.ass_override = true);
    let _fake = search(&env);
    open_two(&env);
    start(&env, "a.mkv");
    let tracks = r#"[{"id":1,"type":"video"},
        {"id":1,"type":"sub","codec":"ass","selected":true}]"#;
    env.session
        .on_property_changed("track-list", PropertyValue::Text(tracks.into()))
        .unwrap();
    let style = SubtitleStyle {
        size_percent: 120,
        ..SubtitleStyle::default()
    };
    env.session.set_subtitle_style(style).unwrap();
    crop(&env, true);
    writes_crop(&env, CROP);
    writes_scale(&env, "1.20");
    // An overridden second subtitle is stripped to plain text.
    let tracks = r#"[{"id":1,"type":"video"},
        {"id":1,"type":"sub","codec":"ass","selected":true,"main-selection":0},
        {"id":2,"type":"sub","codec":"ass","selected":true,"main-selection":1}]"#;
    env.session
        .on_property_changed("track-list", PropertyValue::Text(tracks.into()))
        .unwrap();
    writes_property(&env, "secondary-sub-scale", "1.96");
    env.session.close().unwrap();
}
