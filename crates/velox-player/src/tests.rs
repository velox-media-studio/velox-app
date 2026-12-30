use crate::config::{
    platform_defaults, AudioOutputMode, HwDecodeMode, PlayerConfig, PlayerPlatform,
};
use crate::controller::*;
use crate::state::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

type LoadHook = Arc<dyn Fn(i64) + Send + Sync>;

struct MockBridge {
    log: Mutex<Vec<String>>,
    options: Mutex<Vec<(String, String)>>,
    properties_set: Mutex<Vec<(String, String)>>,
    bool_props: Mutex<Vec<(String, bool)>>,
    double_props: Mutex<Vec<(String, f64)>>,
    commands: Mutex<Vec<Vec<String>>>,
    observed: Mutex<Vec<(String, PropertyFormat)>>,
    load_args: Mutex<Vec<Vec<String>>>,
    next_entry_id: AtomicI64,
    load_hook: Mutex<Option<LoadHook>>,
    property_values: Mutex<HashMap<String, String>>,
    fail_initialize: AtomicBool,
    fail_next_command: AtomicBool,
}

impl Default for MockBridge {
    fn default() -> Self {
        Self {
            log: Mutex::new(Vec::new()),
            options: Mutex::new(Vec::new()),
            properties_set: Mutex::new(Vec::new()),
            bool_props: Mutex::new(Vec::new()),
            double_props: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
            observed: Mutex::new(Vec::new()),
            load_args: Mutex::new(Vec::new()),
            next_entry_id: AtomicI64::new(1),
            load_hook: Mutex::new(None),
            property_values: Mutex::new(HashMap::new()),
            fail_initialize: AtomicBool::new(false),
            fail_next_command: AtomicBool::new(false),
        }
    }
}

impl MockBridge {
    fn clear_records(&self) {
        self.properties_set.lock().unwrap().clear();
        self.bool_props.lock().unwrap().clear();
        self.double_props.lock().unwrap().clear();
        self.commands.lock().unwrap().clear();
        self.load_args.lock().unwrap().clear();
    }

    fn set_load_hook(&self, hook: LoadHook) {
        *self.load_hook.lock().unwrap() = Some(hook);
    }

    fn make_next_command_fail(&self) {
        self.fail_next_command.store(true, Ordering::SeqCst);
    }

    fn last_command(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn last_load_args(&self) -> Vec<String> {
        self.load_args
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn options_map(&self) -> BTreeMap<String, String> {
        self.options
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect::<BTreeMap<_, _>>()
    }
}

impl MpvBridge for MockBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("option:{name}={value}"));
        self.options
            .lock()
            .unwrap()
            .push((name.to_string(), value.to_string()));
        Ok(())
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_str:{name}={value}"));
        self.properties_set
            .lock()
            .unwrap()
            .push((name.to_string(), value.to_string()));
        self.property_values
            .lock()
            .unwrap()
            .insert(name.to_string(), value.to_string());
        Ok(())
    }

    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_bool:{name}={value}"));
        self.bool_props
            .lock()
            .unwrap()
            .push((name.to_string(), value));
        Ok(())
    }

    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_double:{name}={value}"));
        self.double_props
            .lock()
            .unwrap()
            .push((name.to_string(), value));
        Ok(())
    }

    fn command(&self, args: &[String]) -> Result<(), String> {
        if self.fail_next_command.swap(false, Ordering::SeqCst) {
            return Err("command failed".to_string());
        }
        self.log.lock().unwrap().push(format!("command:{args:?}"));
        self.commands.lock().unwrap().push(args.to_vec());
        Ok(())
    }

    fn initialize(&self) -> Result<(), String> {
        self.log.lock().unwrap().push("initialize".into());
        if self.fail_initialize.load(Ordering::SeqCst) {
            Err("initialize failed".into())
        } else {
            Ok(())
        }
    }

    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("observe:{name}:{format:?}"));
        self.observed
            .lock()
            .unwrap()
            .push((name.to_string(), format));
        Ok(())
    }

    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        self.log.lock().unwrap().push(format!("load_file:{args:?}"));
        self.load_args.lock().unwrap().push(args.to_vec());
        let id = self.next_entry_id.fetch_add(1, Ordering::SeqCst);
        if let Some(hook) = self.load_hook.lock().unwrap().clone() {
            hook(id);
        }
        Ok(id)
    }

    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.property_values.lock().unwrap().get(name).cloned())
    }
}

#[derive(Debug, Clone, PartialEq)]
enum ListenerEvent {
    State(Box<PlayerState>),
    Position(u64, Option<u64>),
}

struct MockListener {
    events: Mutex<Vec<ListenerEvent>>,
    reentrant: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    reentrant_fired: AtomicBool,
    last_thread: Mutex<Option<thread::ThreadId>>,
}

impl MockListener {
    fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            reentrant: Mutex::new(None),
            reentrant_fired: AtomicBool::new(false),
            last_thread: Mutex::new(None),
        }
    }

    fn clear(&self) {
        self.events.lock().unwrap().clear();
    }

    fn state_count(&self) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ListenerEvent::State(_)))
            .count()
    }

    fn position_count(&self) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| matches!(e, ListenerEvent::Position(..)))
            .count()
    }

    fn last_state(&self) -> Option<PlayerState> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|e| match e {
                ListenerEvent::State(s) => Some((**s).clone()),
                _ => None,
            })
    }

    fn last_position(&self) -> Option<(u64, Option<u64>)> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|e| match e {
                ListenerEvent::Position(p, b) => Some((*p, *b)),
                _ => None,
            })
    }

    fn set_reentrant(&self, action: Arc<dyn Fn() + Send + Sync>) {
        *self.reentrant.lock().unwrap() = Some(action);
    }
}

impl PlayerListener for MockListener {
    fn on_state_changed(&self, state: &PlayerState) {
        *self.last_thread.lock().unwrap() = Some(thread::current().id());
        self.events
            .lock()
            .unwrap()
            .push(ListenerEvent::State(Box::new(state.clone())));
        let action = self.reentrant.lock().unwrap().clone();
        if let Some(action) = action {
            if !self.reentrant_fired.swap(true, Ordering::SeqCst) {
                action();
            }
        }
    }

    fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, _open_id: u64) {
        *self.last_thread.lock().unwrap() = Some(thread::current().id());
        self.events
            .lock()
            .unwrap()
            .push(ListenerEvent::Position(position_ms, buffered_ms));
    }
}

struct Harness {
    bridge: Arc<MockBridge>,
    listener: Arc<MockListener>,
    controller: Arc<PlaybackController>,
}

fn harness_with_config(config: PlayerConfig) -> Harness {
    let bridge = Arc::new(MockBridge::default());
    let listener = Arc::new(MockListener::new());
    let controller = PlaybackController::new(bridge.clone(), config, listener.clone())
        .expect("controller construction");
    Harness {
        bridge,
        listener,
        controller: Arc::new(controller),
    }
}

fn harness() -> Harness {
    harness_with_config(PlayerConfig::for_platform(PlayerPlatform::Linux))
}

fn load_and_file_loaded(h: &Harness, url: &str, start: Option<u64>) {
    h.controller
        .load(&LoadRequest {
            url: url.to_string(),
            start_position_ms: start,
            paused: false,
        })
        .unwrap();
    let id = h.bridge.next_entry_id.load(Ordering::SeqCst) - 1;
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
}

fn change(h: &Harness, name: &str, value: PropertyValue) -> Result<(), PlayerError> {
    h.controller.on_property_changed(name, value)
}

#[test]
fn initializes_options_then_initialize_then_observe() {
    let h = harness();
    let log = h.bridge.log.lock().unwrap().clone();
    let init = log.iter().position(|e| e == "initialize").unwrap();
    assert!(init > 0);
    assert!(log[..init].iter().all(|e| e.starts_with("option:")));
    assert!(log[init + 1..].iter().all(|e| e.starts_with("observe:")));
    assert!(!log.iter().any(|e| e.contains("start")));
    assert!(h
        .bridge
        .observed
        .lock()
        .unwrap()
        .iter()
        .any(|(name, format)| name == "track-list" && *format == PropertyFormat::String));
}

#[test]
fn platform_defaults_cover_all_platforms() {
    let ios = platform_defaults(PlayerPlatform::Ios);
    assert_eq!(ios.get("gpu-api").map(String::as_str), Some("vulkan"));
    assert_eq!(ios.get("gpu-context").map(String::as_str), Some("moltenvk"));
    assert_eq!(ios.get("hwdec").map(String::as_str), Some("videotoolbox"));
    assert_eq!(ios.get("ao").map(String::as_str), Some("audiounit"));
    assert_eq!(ios.get("audio-exclusive").map(String::as_str), Some("yes"));
    assert_eq!(ios.get("config").map(String::as_str), Some("no"));
    assert_eq!(ios.get("terminal").map(String::as_str), Some("no"));
    assert_eq!(ios.get("idle").map(String::as_str), Some("yes"));
    assert_eq!(ios.get("force-window").map(String::as_str), Some("yes"));
    assert_eq!(
        ios.get("sub-font").map(String::as_str),
        Some(if cfg!(target_env = "sim") {
            "Hiragino Sans"
        } else {
            "PingFang SC"
        })
    );

    let mac = platform_defaults(PlayerPlatform::Macos);
    assert_eq!(mac.get("ao").map(String::as_str), Some("coreaudio"));
    assert_eq!(mac.get("gpu-context").map(String::as_str), Some("moltenvk"));
    assert!(!mac.contains_key("audio-exclusive"));

    let android = platform_defaults(PlayerPlatform::Android);
    assert_eq!(
        android.get("gpu-context").map(String::as_str),
        Some("android")
    );
    assert_eq!(
        android.get("hwdec").map(String::as_str),
        Some("mediacodec,mediacodec-copy")
    );
    assert_eq!(android.get("ao").map(String::as_str), Some("audiotrack"));
    assert_eq!(
        android.get("sub-font").map(String::as_str),
        Some("Noto Sans CJK SC")
    );

    let windows = platform_defaults(PlayerPlatform::Windows);
    assert_eq!(windows.get("gpu-api").map(String::as_str), Some("d3d11"));
    assert_eq!(windows.get("hwdec").map(String::as_str), Some("d3d11va"));
    assert_eq!(windows.get("ao").map(String::as_str), Some("wasapi"));
    assert_eq!(
        windows.get("sub-font").map(String::as_str),
        Some("Microsoft YaHei UI")
    );

    let linux = platform_defaults(PlayerPlatform::Linux);
    assert_eq!(linux.get("hwdec").map(String::as_str), Some("auto-safe"));
    assert!(!linux.contains_key("ao"));
    assert!(!linux.contains_key("gpu-api"));

    for platform in [
        PlayerPlatform::Ios,
        PlayerPlatform::Macos,
        PlayerPlatform::Android,
        PlayerPlatform::Windows,
        PlayerPlatform::Linux,
    ] {
        let cfg = PlayerConfig::for_platform(platform);
        let opts = cfg.to_mpv_options();
        assert_eq!(opts.get("vo").map(String::as_str), Some("gpu-next"));
        assert_eq!(opts.get("cache").map(String::as_str), Some("auto"));
        assert_eq!(opts.get("keep-open").map(String::as_str), Some("yes"));
        assert_eq!(opts.get("keep-open-pause").map(String::as_str), Some("no"));
        assert_eq!(
            opts.get("reset-on-next-file").map(String::as_str),
            Some("audio-delay,sub-delay,secondary-sid,aid,sid")
        );
        assert_eq!(opts.get("alang").map(String::as_str), Some(""));
        assert_eq!(opts.get("slang").map(String::as_str), Some(""));
        assert_eq!(
            opts.get("audio-channels").map(String::as_str),
            Some("auto-safe")
        );
    }
}

#[test]
fn audio_modes_and_update_config_use_properties() {
    let h = harness();
    let mut cfg = PlayerConfig::for_platform(PlayerPlatform::Android);
    cfg.audio_mode = AudioOutputMode::Stereo;
    cfg.hwdec = Some(HwDecodeMode::SoftwareOnly);
    let opts = cfg.to_mpv_options();
    assert_eq!(
        opts.get("audio-channels").map(String::as_str),
        Some("stereo")
    );
    assert_eq!(
        opts.get("audio-normalize-downmix").map(String::as_str),
        Some("yes")
    );
    assert_eq!(opts.get("hwdec").map(String::as_str), Some("no"));

    cfg.audio_mode = AudioOutputMode::Passthrough;
    cfg.preferred_audio_languages = vec!["jpn".into()];
    cfg.subtitle.font_family = "Custom Font".into();
    let opts = cfg.to_mpv_options();
    assert_eq!(
        opts.get("audio-spdif").map(String::as_str),
        Some("ac3,eac3,dts,dts-hd,truehd")
    );
    assert_eq!(opts.get("alang").map(String::as_str), Some("jpn"));
    assert_eq!(
        opts.get("sub-font").map(String::as_str),
        Some("Custom Font")
    );

    h.bridge.clear_records();
    let option_count_before = h.bridge.options.lock().unwrap().len();
    h.controller.update_config(cfg).unwrap();
    let props = h.bridge.properties_set.lock().unwrap();
    assert!(props
        .iter()
        .any(|(k, v)| k == "audio-spdif" && v.contains("truehd")));
    assert_eq!(h.bridge.options.lock().unwrap().len(), option_count_before);
}

#[test]
fn raw_properties_survive_load_except_eof() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "duration", PropertyValue::Double(100.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(99.0)).unwrap();
    change(&h, "demuxer-cache-time", PropertyValue::Double(42.0)).unwrap();
    change(&h, "media-title", PropertyValue::Text("A title".into())).unwrap();
    change(
        &h,
        "track-list",
        PropertyValue::Text(
            r#"[{"id":1,"type":"audio","lang":"eng","selected":true,"default":true}]"#.into(),
        ),
    )
    .unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Ended);

    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: Some(5_000),
            paused: false,
        })
        .unwrap();
    let loading = h.controller.state().unwrap();
    assert_eq!(loading.status, PlaybackStatus::Loading);
    assert_eq!(loading.position_ms, 5_000);
    assert_eq!(loading.duration_ms, None);
    assert_eq!(loading.buffered_ms, None);
    assert!(loading.tracks.is_empty());
    assert_eq!(loading.title, None);

    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    let loaded = h.controller.state().unwrap();
    assert_eq!(loaded.status, PlaybackStatus::Playing);
    assert_eq!(loaded.duration_ms, Some(100_000));
    assert_eq!(loaded.buffered_ms, None);
    assert_eq!(loaded.title.as_deref(), Some("A title"));
    assert_eq!(loaded.tracks.len(), 1);
    assert_eq!(loaded.tracks[0].lang.as_deref(), Some("eng"));
}

#[test]
fn stale_entry_events_are_ignored() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    let id_a = 1;

    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    let id_b = 2;
    // Stale events for A arrive after load(B).
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: id_a })
        .unwrap();
    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: id_a,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Loading
    );
    assert_eq!(h.controller.state().unwrap().error, None);

    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: id_b })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Playing
    );

    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: id_b,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(
        state.error.unwrap().kind,
        PlayerErrorKind::SourceUnavailable
    );
}

#[test]
fn start_file_before_load_returns_is_accepted_without_deadlock() {
    let h = harness();
    let weak = Arc::downgrade(&h.controller);
    h.bridge.set_load_hook(Arc::new(move |id| {
        if let Some(controller) = weak.upgrade() {
            controller
                .on_event(PlayerEvent::StartFile { entry_id: id })
                .unwrap();
            controller.on_event(PlayerEvent::FileLoaded).unwrap();
        }
    }));
    h.controller
        .load(&LoadRequest {
            url: "file:///a.mp4".into(),
            start_position_ms: Some(2_000),
            paused: false,
        })
        .unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert_eq!(state.current_url.as_deref(), Some("file:///a.mp4"));

    // A later load must treat the event accepted during the previous call as seen.
    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_ne!(h.controller.state().unwrap().status, PlaybackStatus::Error);
}

#[test]
fn end_file_stop_quit_redirect_do_not_end_or_error() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    for reason in [
        EndFileReason::Stop,
        EndFileReason::Quit,
        EndFileReason::Redirect,
    ] {
        h.controller
            .on_event(PlayerEvent::EndFile {
                entry_id: 1,
                reason,
                error_code: 0,
            })
            .unwrap();
        let state = h.controller.state().unwrap();
        assert_eq!(state.status, PlaybackStatus::Playing);
        assert_eq!(state.error, None);
    }
}

#[test]
fn pause_is_independent_and_toggle_uses_paused_flag() {
    let h = harness();
    h.controller
        .load(&LoadRequest {
            url: "file:///a.mp4".into(),
            start_position_ms: Some(1_000),
            paused: false,
        })
        .unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Loading
    );
    h.bridge.bool_props.lock().unwrap().clear();

    h.controller.toggle_play_pause().unwrap();
    assert_eq!(
        h.bridge.bool_props.lock().unwrap().last().cloned(),
        Some(("pause".into(), true))
    );
    change(&h, "pause", PropertyValue::Flag(true)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Loading);
    assert!(state.paused);

    h.bridge.bool_props.lock().unwrap().clear();
    h.controller.toggle_play_pause().unwrap();
    assert_eq!(
        h.bridge.bool_props.lock().unwrap().last().cloned(),
        Some(("pause".into(), false))
    );

    // Buffering still allows toggling by the pause boolean.
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    change(&h, "paused-for-cache", PropertyValue::Flag(true)).unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Buffering
    );
    h.controller.toggle_play_pause().unwrap();
    change(&h, "pause", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Paused);
}

#[test]
fn opening_new_file_plays_even_if_previous_paused() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "pause", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Paused);

    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: Some(1_500),
            paused: false,
        })
        .unwrap();
    let args = h.bridge.last_load_args();
    assert_eq!(args[0], "loadfile");
    assert_eq!(args[1], "file:///b.mp4");
    assert_eq!(args[2], "replace");
    assert_eq!(args[3], "-1");
    assert!(args[4].contains("start=1.500"));
    assert!(args[4].contains("pause=no"));
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert!(!state.paused);
}

#[test]
fn ended_restarts_from_beginning_on_play() {
    let h = harness();
    let opts = h.bridge.options_map();
    assert_eq!(opts.get("keep-open").map(String::as_str), Some("yes"));
    assert_eq!(opts.get("keep-open-pause").map(String::as_str), Some("no"));

    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(&h, "duration", PropertyValue::Double(2.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(2.0)).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Ended);

    h.bridge.clear_records();
    h.controller.play().unwrap();
    assert_eq!(
        h.bridge.last_command().first().map(String::as_str),
        Some("seek")
    );
    let cmd = h.bridge.last_command();
    assert_eq!(cmd[1], "0.000");
    assert_eq!(cmd[2], "absolute+exact");
    assert_eq!(
        h.bridge.bool_props.lock().unwrap().last().cloned(),
        Some(("pause".into(), false))
    );
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    change(&h, "time-pos", PropertyValue::Double(0.0)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert_eq!(state.position_ms, 0);
}

#[test]
fn seek_target_stays_until_playback_restart() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(10.0)).unwrap();
    assert_eq!(h.controller.state().unwrap().position_ms, 10_000);

    h.bridge.clear_records();
    h.controller.seek_to(50_000, SeekMode::Exact).unwrap();
    h.controller.on_event(PlayerEvent::Seek).unwrap();
    assert_eq!(
        h.bridge.last_command(),
        vec![
            "seek".to_string(),
            "50.000".to_string(),
            "absolute+exact".to_string()
        ]
    );
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 50_000);
    assert!(state.seeking);

    change(&h, "time-pos", PropertyValue::Double(12.0)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 50_000);
    assert!(state.seeking);

    h.listener.clear();
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 50_000);
    assert!(!state.seeking);
    assert_eq!(h.listener.last_position(), Some((50_000, None)));

    change(&h, "time-pos", PropertyValue::Double(50.25)).unwrap();
    assert_eq!(h.controller.state().unwrap().position_ms, 50_250);
}

#[test]
fn interrupted_eof_becomes_structured_error() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "duration", PropertyValue::Double(100.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(40.0)).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 40_000);
    let error = state.error.unwrap();
    assert_eq!(error.kind, PlayerErrorKind::Interrupted);
    assert!(error.message.contains("interrupted"));

    // 2% threshold dominates for long files.
    let h = harness();
    load_and_file_loaded(&h, "file:///long.mp4", None);
    change(&h, "duration", PropertyValue::Double(1_000.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(975.0)).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Error);
    let h = harness();
    load_and_file_loaded(&h, "file:///long.mp4", None);
    change(&h, "duration", PropertyValue::Double(1_000.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(985.0)).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Ended);

    // EndFile(eof) also detects a truncated stream.
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "duration", PropertyValue::Double(100.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(30.0)).unwrap();
    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.error.unwrap().kind, PlayerErrorKind::Interrupted);
    assert_eq!(state.position_ms, 30_000);

    // Retry reopens at the retained position.
    h.bridge.clear_records();
    h.controller.retry().unwrap();
    let args = h.bridge.last_load_args();
    assert_eq!(args[1], "file:///a.mp4");
    assert!(args[4].contains("start=30.000"));
}

#[test]
fn error_codes_map_to_categories_and_keep_text() {
    let cases = [
        (-13, PlayerErrorKind::SourceUnavailable),
        (-17, PlayerErrorKind::UnsupportedFormat),
        (-16, PlayerErrorKind::UnsupportedFormat),
        (-14, PlayerErrorKind::AudioOutput),
        (-15, PlayerErrorKind::VideoOutput),
        (-2, PlayerErrorKind::Other),
        (-1, PlayerErrorKind::Other),
    ];
    for (index, (code, kind)) in cases.into_iter().enumerate() {
        let h = harness();
        load_and_file_loaded(&h, "file:///a.mp4", None);
        h.controller
            .on_event(PlayerEvent::EndFile {
                entry_id: 1,
                reason: EndFileReason::Error,
                error_code: code,
            })
            .unwrap();
        let state = h.controller.state().unwrap();
        assert_eq!(state.status, PlaybackStatus::Error, "case {index}");
        let error = state.error.unwrap();
        assert_eq!(error.kind, kind);
        assert_eq!(error.code, code);
        assert!(!error.message.is_empty());
    }
}

const TRACK_JSON: &str = r#"[
  {"id":1,"type":"video","codec":"hevc","codec-profile":"Main 10","selected":true,
   "demux-w":3840,"demux-h":2160,"demux-fps":23.976,"demux-rotation":90,
   "dolby-vision-profile":5},
  {"id":2,"type":"audio","lang":"eng","title":"Atmos","codec":"truehd",
   "codec-profile":"Atmos","demux-channel-count":8,"demux-channels":"7.1","selected":true,"default":true},
  {"id":3,"type":"sub","lang":"zho","title":"Chinese","codec":"subrip",
   "external":true,"selected":true,"main-selection":0,"hearing-impaired":true},
  {"id":4,"type":"sub","lang":"eng","title":"English","codec":"subrip",
   "external":true,"selected":true,"main-selection":1}
]"#;

#[test]
fn parses_metadata_tracks_chapters_video_and_secondary_subtitle() {
    let h = harness();
    load_and_file_loaded(&h, "file:///movie.mkv", None);
    change(&h, "duration", PropertyValue::Double(3600.0)).unwrap();
    change(
        &h,
        "chapter-list",
        PropertyValue::Text(
            r#"[{"title":"Intro","time":0.0},{"title":"Part 1","time":90.5}]"#.into(),
        ),
    )
    .unwrap();
    change(&h, "chapter", PropertyValue::Int64(1)).unwrap();
    change(
        &h,
        "video-params",
        PropertyValue::Text(
            r#"{"w":3840,"h":2160,"rotate":90,"gamma":"pq","primaries":"bt.2020"}"#.into(),
        ),
    )
    .unwrap();
    change(&h, "container-fps", PropertyValue::Double(23.976)).unwrap();
    change(&h, "track-list", PropertyValue::Text(TRACK_JSON.into())).unwrap();
    change(
        &h,
        "media-title",
        PropertyValue::Text("Example Movie".into()),
    )
    .unwrap();
    change(&h, "audio-delay", PropertyValue::Double(0.125)).unwrap();
    change(&h, "sub-delay", PropertyValue::Double(-0.25)).unwrap();
    change(
        &h,
        "hwdec-current",
        PropertyValue::Text("videotoolbox".into()),
    )
    .unwrap();

    let state = h.controller.state().unwrap();
    assert_eq!(state.title.as_deref(), Some("Example Movie"));
    assert_eq!(
        state.chapters,
        vec![
            Chapter {
                title: Some("Intro".into()),
                start_ms: 0
            },
            Chapter {
                title: Some("Part 1".into()),
                start_ms: 90_500
            }
        ]
    );
    assert_eq!(state.current_chapter, Some(1));
    assert_eq!(state.video.width, 3840);
    assert_eq!(state.video.height, 2160);
    assert_eq!(state.video.rotation, 90);
    assert_eq!(state.video.fps, Some(23.976));
    assert_eq!(state.video.hdr, HdrType::DolbyVision);
    assert_eq!(state.audio_delay_ms, 125);
    assert_eq!(state.subtitle_delay_ms, -250);
    assert_eq!(state.hwdec_active.as_deref(), Some("videotoolbox"));
    assert_eq!(state.active_audio_track_id, Some(2));
    assert_eq!(state.active_subtitle_track_id, Some(3));
    assert_eq!(state.secondary_subtitle_track_id, Some(4));

    let video = &state.tracks[0];
    assert_eq!(video.codec_profile.as_deref(), Some("Main 10"));
    assert_eq!(video.width, Some(3840));
    assert_eq!(video.height, Some(2160));
    assert_eq!(video.fps, Some(23.976));
    assert_eq!(video.dolby_vision_profile, Some(5));

    let audio = &state.tracks[1];
    assert_eq!(audio.channels, Some(8));
    assert_eq!(audio.channel_layout.as_deref(), Some("7.1"));

    let sub = &state.tracks[2];
    assert!(sub.is_external);
    assert!(sub.hearing_impaired);
    assert_eq!(sub.subtitle_role, Some(SubtitleRole::Primary));
    assert_eq!(state.tracks[3].subtitle_role, Some(SubtitleRole::Secondary));

    // HDR7 falls back to HDR10, HLG maps to HLG, invalid JSON is ignored.
    change(
        &h,
        "track-list",
        PropertyValue::Text(
            r#"[{"id":1,"type":"video","selected":true,"dolby-vision-profile":7}]"#.into(),
        ),
    )
    .unwrap();
    assert_eq!(h.controller.state().unwrap().video.hdr, HdrType::Hdr10);
    change(
        &h,
        "video-params",
        PropertyValue::Text(r#"{"w":1920,"h":1080,"gamma":"hlg","primaries":"bt.2020"}"#.into()),
    )
    .unwrap();
    assert_eq!(h.controller.state().unwrap().video.hdr, HdrType::Hlg);
    change(&h, "track-list", PropertyValue::Text("not json".into())).unwrap();
    assert_eq!(h.controller.state().unwrap().tracks.len(), 1);
}

#[test]
fn state_notifications_exclude_progress_and_position_is_throttled() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "duration", PropertyValue::Double(100.0)).unwrap();
    let initial_states = h.listener.state_count();
    thread::sleep(Duration::from_millis(260));
    h.listener.clear();

    change(&h, "time-pos", PropertyValue::Double(1.0)).unwrap();
    assert_eq!(h.listener.state_count(), 0);
    assert_eq!(h.listener.position_count(), 1);

    change(&h, "time-pos", PropertyValue::Double(2.0)).unwrap();
    change(&h, "demuxer-cache-time", PropertyValue::Double(20.0)).unwrap();
    assert_eq!(h.listener.state_count(), 0);
    assert_eq!(h.listener.position_count(), 1);

    thread::sleep(Duration::from_millis(260));
    change(&h, "time-pos", PropertyValue::Double(3.0)).unwrap();
    assert_eq!(h.listener.position_count(), 2);
    assert_eq!(h.listener.last_position(), Some((3_000, Some(20_000))));

    // Pause change emits state and an immediate position update even inside the throttle window.
    change(&h, "pause", PropertyValue::Flag(true)).unwrap();
    assert!(h.listener.state_count() >= 1);
    assert_eq!(
        h.listener.last_state().unwrap().status,
        PlaybackStatus::Paused
    );
    assert_eq!(h.listener.last_position(), Some((3_000, Some(20_000))));

    // Seek completion only forces a position notification.
    h.listener.clear();
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    h.controller.seek_to(10_000, SeekMode::Fast).unwrap();
    assert_eq!(
        h.bridge.last_command(),
        vec![
            "seek".to_string(),
            "10.000".to_string(),
            "absolute+keyframes".to_string()
        ]
    );
    h.listener.clear();
    change(&h, "time-pos", PropertyValue::Double(99.0)).unwrap();
    h.controller.on_event(PlayerEvent::Seek).unwrap();
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    let state_events = h.listener.state_count();
    assert!(state_events >= 1); // seeking true -> false
    assert_eq!(h.listener.last_position(), Some((10_000, Some(20_000))));
    assert!(initial_states <= 10);

    // Title update triggers state but not an extra immediate position callback.
    h.listener.clear();
    change(&h, "media-title", PropertyValue::Text("New".into())).unwrap();
    assert!(h.listener.state_count() >= 1);
    assert_eq!(h.listener.position_count(), 0);
}

#[test]
fn callbacks_run_on_event_thread_and_can_reenter_controls_without_deadlock() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    let weak = Arc::downgrade(&h.controller);
    h.listener.set_reentrant(Arc::new(move || {
        if let Some(controller) = weak.upgrade() {
            controller.pause().unwrap();
            controller
                .load(&LoadRequest {
                    url: "file:///next.mp4".into(),
                    start_position_ms: Some(25),
                    paused: false,
                })
                .unwrap();
        }
    }));

    let (tx, rx) = mpsc::channel();
    let controller = h.controller.clone();
    let listener = h.listener.clone();
    let thread_id = thread::spawn(move || {
        let id = thread::current().id();
        controller
            .on_property_changed("pause", PropertyValue::Flag(true))
            .unwrap();
        let _ = tx.send((id, controller.state().unwrap()));
        id
    })
    .join()
    .unwrap();
    let (callback_thread, state) = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("callback re-entry deadlocked");
    assert_eq!(callback_thread, thread_id);
    assert_eq!(*listener.last_thread.lock().unwrap(), Some(thread_id));
    assert_eq!(state.current_url.as_deref(), Some("file:///next.mp4"));
}

#[test]
fn controls_issue_expected_bridge_calls() {
    let h = harness();
    load_and_file_loaded(&h, "file:///movie.mkv", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(
        &h,
        "chapter-list",
        PropertyValue::Text(r#"[{"title":"A","time":12.5}]"#.into()),
    )
    .unwrap();
    h.bridge.clear_records();

    h.controller.seek_relative(-1_500, SeekMode::Fast).unwrap();
    assert_eq!(
        h.bridge.last_command(),
        vec![
            "seek".to_string(),
            "-1.500".to_string(),
            "relative+keyframes".to_string()
        ]
    );
    h.controller.seek_to_chapter(0).unwrap();
    assert_eq!(h.bridge.last_command()[1], "12.500");
    h.controller.stop().unwrap();
    assert_eq!(h.bridge.last_command(), vec!["stop".to_string()]);
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Idle);

    h.bridge.clear_records();
    h.controller.set_speed(10.0).unwrap();
    assert_eq!(
        h.bridge.double_props.lock().unwrap().last().cloned(),
        Some(("speed".into(), 4.0))
    );
    h.controller.set_volume(50.0).unwrap();
    assert_eq!(h.controller.state().unwrap().volume, 50.0);
    h.controller.set_muted(true).unwrap();
    assert_eq!(
        h.bridge.bool_props.lock().unwrap().last().cloned(),
        Some(("mute".into(), true))
    );
    h.controller.set_audio_delay(250).unwrap();
    assert_eq!(
        h.bridge.double_props.lock().unwrap().last().cloned(),
        Some(("audio-delay".into(), 0.25))
    );
    h.controller.set_subtitle_delay(-125).unwrap();
    assert_eq!(
        h.bridge.double_props.lock().unwrap().last().cloned(),
        Some(("sub-delay".into(), -0.125))
    );
    h.controller.select_audio_track(2).unwrap();
    assert_eq!(
        h.bridge.properties_set.lock().unwrap().last().cloned(),
        Some(("aid".into(), "2".into()))
    );
    h.controller.select_subtitle_track(Some(3)).unwrap();
    assert_eq!(
        h.bridge.properties_set.lock().unwrap().last().cloned(),
        Some(("sid".into(), "3".into()))
    );
    h.controller.select_subtitle_track(None).unwrap();
    assert_eq!(
        h.bridge.properties_set.lock().unwrap().last().cloned(),
        Some(("sid".into(), "no".into()))
    );
    h.controller.select_secondary_subtitle(Some(4)).unwrap();
    assert_eq!(
        h.bridge.properties_set.lock().unwrap().last().cloned(),
        Some(("secondary-sid".into(), "4".into()))
    );
    h.controller
        .add_external_subtitle("file:///sub.srt", "Sub", "zho", true)
        .unwrap();
    assert_eq!(
        h.bridge.last_command(),
        vec!["sub-add", "file:///sub.srt", "select", "Sub", "zho"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
    );
    h.controller
        .add_external_subtitle("file:///sub.srt", "Sub", "zho", false)
        .unwrap();
    assert_eq!(h.bridge.last_command()[2], "auto");

    h.bridge
        .property_values
        .lock()
        .unwrap()
        .insert("media-title".into(), "Title".into());
    assert_eq!(
        h.controller
            .get_property_string("media-title")
            .unwrap()
            .as_deref(),
        Some("Title")
    );
}

#[test]
fn invalid_inputs_return_errors_without_corrupting_state() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    assert!(matches!(
        h.controller.seek_to_chapter(9),
        Err(PlayerError::InvalidArgument(_))
    ));
    assert!(matches!(
        h.controller.set_speed(f64::NAN),
        Err(PlayerError::InvalidArgument(_))
    ));
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Playing
    );

    let empty = harness();
    assert!(matches!(
        empty.controller.retry(),
        Err(PlayerError::InvalidState(_))
    ));
}

struct BlockingListener {
    block_next: AtomicBool,
    block_started: Mutex<bool>,
    block_cv: Condvar,
    release: Mutex<bool>,
    release_cv: Condvar,
    active: AtomicUsize,
    max_active: AtomicUsize,
    states: Mutex<Vec<PlayerState>>,
}

impl BlockingListener {
    fn new() -> Self {
        Self {
            block_next: AtomicBool::new(false),
            block_started: Mutex::new(false),
            block_cv: Condvar::new(),
            release: Mutex::new(false),
            release_cv: Condvar::new(),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            states: Mutex::new(Vec::new()),
        }
    }

    fn enter(&self) -> ActiveGuard<'_> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        ActiveGuard(self)
    }

    fn wait_until_blocked(&self) {
        let mut started = self.block_started.lock().unwrap();
        while !*started {
            started = self.block_cv.wait(started).unwrap();
        }
    }

    fn release(&self) {
        *self.release.lock().unwrap() = true;
        self.release_cv.notify_all();
    }
}

struct ActiveGuard<'a>(&'a BlockingListener);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PlayerListener for BlockingListener {
    fn on_state_changed(&self, state: &PlayerState) {
        let _guard = self.enter();
        self.states.lock().unwrap().push(state.clone());
        if self.block_next.swap(false, Ordering::SeqCst) {
            {
                let mut started = self.block_started.lock().unwrap();
                *started = true;
                self.block_cv.notify_all();
            }
            let mut released = self.release.lock().unwrap();
            while !*released {
                released = self.release_cv.wait(released).unwrap();
            }
        }
    }

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        let _guard = self.enter();
    }
}

#[test]
fn stale_file_loaded_and_unnumbered_events_are_ignored() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "duration", PropertyValue::Double(10.0)).unwrap();

    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: Some(3_000),
            paused: false,
        })
        .unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Loading
    );

    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    h.controller.on_event(PlayerEvent::Seek).unwrap();
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Loading);
    assert_eq!(state.current_url.as_deref(), Some("file:///b.mp4"));
    assert!(!state.seeking);
    assert_eq!(state.error, None);

    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    assert_eq!(
        h.controller.state().unwrap().status,
        PlaybackStatus::Playing
    );
}

#[test]
fn file_loaded_after_stop_is_ignored() {
    let h = harness();
    h.controller
        .load(&LoadRequest {
            url: "file:///a.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    h.controller.stop().unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Idle);
    assert_eq!(state.current_url, None);

    let h = harness();
    h.controller
        .load(&LoadRequest {
            url: "file:///late.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    h.controller.stop().unwrap();
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Idle);
}

#[test]
fn file_loaded_uses_requested_start_and_clears_buffer() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "time-pos", PropertyValue::Double(30.0)).unwrap();
    change(&h, "demuxer-cache-time", PropertyValue::Double(42.0)).unwrap();

    h.controller
        .load(&LoadRequest {
            url: "file:///b.mp4".into(),
            start_position_ms: Some(5_000),
            paused: false,
        })
        .unwrap();
    change(&h, "time-pos", PropertyValue::Double(30.0)).unwrap();
    change(&h, "demuxer-cache-time", PropertyValue::Double(42.0)).unwrap();
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Playing);
    assert_eq!(state.position_ms, 5_000);
    assert_eq!(state.buffered_ms, None);
}

#[test]
fn error_preserves_position_and_ignores_unavailable_media_properties() {
    let h = harness();
    load_and_file_loaded(&h, "file:///movie.mkv", None);
    change(&h, "duration", PropertyValue::Double(3_600.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(600.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Unavailable).unwrap();
    assert_eq!(h.controller.state().unwrap().position_ms, 600_000);

    change(&h, "time-pos", PropertyValue::Double(1_800.0)).unwrap();
    change(&h, "demuxer-cache-time", PropertyValue::Double(2_000.0)).unwrap();
    change(&h, "media-title", PropertyValue::Text("Movie".into())).unwrap();
    change(
        &h,
        "track-list",
        PropertyValue::Text(r#"[{"id":1,"type":"audio","lang":"eng","selected":true}]"#.into()),
    )
    .unwrap();
    change(
        &h,
        "chapter-list",
        PropertyValue::Text(r#"[{"title":"Start","time":0.0}]"#.into()),
    )
    .unwrap();
    change(&h, "chapter", PropertyValue::Int64(0)).unwrap();
    change(
        &h,
        "video-params",
        PropertyValue::Text(
            r#"{"w":1920,"h":1080,"rotate":0,"gamma":"pq","primaries":"bt.2020"}"#.into(),
        ),
    )
    .unwrap();
    change(&h, "container-fps", PropertyValue::Double(24.0)).unwrap();
    change(&h, "audio-delay", PropertyValue::Double(0.1)).unwrap();
    change(&h, "sub-delay", PropertyValue::Double(-0.2)).unwrap();
    change(
        &h,
        "hwdec-current",
        PropertyValue::Text("videotoolbox".into()),
    )
    .unwrap();

    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 1_800_000);

    for name in [
        "time-pos",
        "duration",
        "demuxer-cache-time",
        "track-list",
        "chapter-list",
        "video-params",
        "media-title",
        "container-fps",
        "chapter",
        "hwdec-current",
        "audio-delay",
        "sub-delay",
    ] {
        change(&h, name, PropertyValue::Unavailable).unwrap();
    }
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 1_800_000);
    assert_eq!(state.duration_ms, Some(3_600_000));
    assert_eq!(state.buffered_ms, Some(2_000_000));
    assert_eq!(state.title.as_deref(), Some("Movie"));
    assert_eq!(state.tracks.len(), 1);
    assert_eq!(state.chapters.len(), 1);
    assert_eq!(state.video.width, 1920);
    assert_eq!(state.audio_delay_ms, 100);
    assert_eq!(state.subtitle_delay_ms, -200);
    let error = state.error.unwrap();
    assert_eq!(error.kind, PlayerErrorKind::SourceUnavailable);
    assert_eq!(error.code, -13);

    h.bridge.clear_records();
    h.controller.retry().unwrap();
    let args = h.bridge.last_load_args();
    assert_eq!(args[1], "file:///movie.mkv");
    assert!(args[4].contains("start=1800.000"));
}

#[test]
fn seek_rejected_when_not_seekable() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "time-pos", PropertyValue::Double(5.0)).unwrap();
    h.bridge.clear_records();

    assert!(matches!(
        h.controller.seek_to(20_000, SeekMode::Fast),
        Err(PlayerError::InvalidState(_))
    ));
    assert!(matches!(
        h.controller.seek_relative(5_000, SeekMode::Exact),
        Err(PlayerError::InvalidState(_))
    ));
    assert!(h.bridge.commands.lock().unwrap().is_empty());
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 5_000);
    assert!(!state.seeking);
}

#[test]
fn seek_without_seek_event_abandons_target_after_timeout() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(10.0)).unwrap();
    h.controller.seek_to(50_000, SeekMode::Fast).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 50_000);
    assert!(state.seeking);

    change(&h, "time-pos", PropertyValue::Double(11.0)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 50_000);
    assert!(state.seeking);

    thread::sleep(Duration::from_millis(1_100));
    change(&h, "time-pos", PropertyValue::Double(12.0)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 12_000);
    assert!(!state.seeking);
}

#[test]
fn stale_playback_restart_keeps_newer_seek_target() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(10.0)).unwrap();

    h.controller.seek_to(20_000, SeekMode::Fast).unwrap();
    h.controller.on_event(PlayerEvent::Seek).unwrap();
    h.controller.seek_to(80_000, SeekMode::Fast).unwrap();
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    change(&h, "time-pos", PropertyValue::Double(25.0)).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 80_000);
    assert!(state.seeking);

    h.controller.on_event(PlayerEvent::Seek).unwrap();
    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.position_ms, 80_000);
    assert!(!state.seeking);
}

#[test]
fn failed_seek_restores_eof_reached() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    change(&h, "seekable", PropertyValue::Flag(true)).unwrap();
    change(&h, "duration", PropertyValue::Double(100.0)).unwrap();
    change(&h, "time-pos", PropertyValue::Double(100.0)).unwrap();
    change(&h, "eof-reached", PropertyValue::Flag(true)).unwrap();
    assert_eq!(h.controller.state().unwrap().status, PlaybackStatus::Ended);

    h.bridge.make_next_command_fail();
    let result = h.controller.seek_to(0, SeekMode::Exact);
    assert!(matches!(result, Err(PlayerError::Bridge(_))), "{result:?}");
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Ended);
    assert_eq!(state.position_ms, 100_000);
    assert!(!state.seeking);
}

#[test]
fn notifications_are_serialized_and_keep_latest_state() {
    let bridge = Arc::new(MockBridge::default());
    let listener = Arc::new(BlockingListener::new());
    let controller = Arc::new(
        PlaybackController::new(
            bridge,
            PlayerConfig::for_platform(PlayerPlatform::Linux),
            listener.clone(),
        )
        .unwrap(),
    );
    controller
        .load(&LoadRequest {
            url: "file:///a.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    controller.on_event(PlayerEvent::FileLoaded).unwrap();

    listener.block_next.store(true, Ordering::SeqCst);
    let pause_controller = controller.clone();
    let pause_thread = thread::spawn(move || pause_controller.pause().unwrap());
    listener.wait_until_blocked();

    controller
        .on_property_changed("media-title", PropertyValue::Text("v1".into()))
        .unwrap();
    controller
        .on_property_changed("media-title", PropertyValue::Text("v2".into()))
        .unwrap();
    controller
        .on_property_changed("pause", PropertyValue::Flag(false))
        .unwrap();
    controller
        .on_property_changed("media-title", PropertyValue::Text("v3".into()))
        .unwrap();

    listener.release();
    pause_thread.join().unwrap();
    assert_eq!(listener.max_active.load(Ordering::SeqCst), 1);
    assert_eq!(listener.active.load(Ordering::SeqCst), 0);
    let states = listener.states.lock().unwrap();
    let last = states.last().unwrap();
    assert_eq!(last.title.as_deref(), Some("v3"));
    assert_eq!(last.status, PlaybackStatus::Playing);
    assert!(!last.paused);
}

#[test]
fn subtitle_languages_default_empty() {
    let cfg = PlayerConfig::for_platform(PlayerPlatform::Linux);
    assert!(cfg.subtitle.preferred_languages.is_empty());
    let opts = cfg.to_mpv_options();
    assert_eq!(opts.get("slang").map(String::as_str), Some(""));
}

#[test]
fn update_config_only_sends_changed_options() {
    let cfg = PlayerConfig::for_platform(PlayerPlatform::Linux);
    let h = harness_with_config(cfg.clone());
    h.bridge.clear_records();
    h.controller.update_config(cfg.clone()).unwrap();
    assert!(h.bridge.properties_set.lock().unwrap().is_empty());

    let mut changed = cfg.clone();
    changed.subtitle.font_size += 1;
    h.controller.update_config(changed.clone()).unwrap();
    {
        let props = h.bridge.properties_set.lock().unwrap();
        assert_eq!(props.len(), 1);
        assert_eq!(
            props[0],
            (
                "sub-font-size".to_string(),
                changed.subtitle.font_size.to_string()
            )
        );
    }

    h.bridge.clear_records();
    let mut languages = changed.clone();
    languages.preferred_audio_languages = vec!["eng".into()];
    languages.subtitle.preferred_languages = vec!["zho".into()];
    h.controller.update_config(languages.clone()).unwrap();
    {
        let props = h.bridge.properties_set.lock().unwrap();
        assert_eq!(props.len(), 2);
        assert!(props.contains(&("alang".to_string(), "eng".to_string())));
        assert!(props.contains(&("slang".to_string(), "zho".to_string())));
    }

    h.bridge.clear_records();
    let mut cleared = languages.clone();
    cleared.preferred_audio_languages.clear();
    cleared.subtitle.preferred_languages.clear();
    h.controller.update_config(cleared).unwrap();
    {
        let props = h.bridge.properties_set.lock().unwrap();
        assert_eq!(props.len(), 2);
        assert!(props.contains(&("alang".to_string(), String::new())));
        assert!(props.contains(&("slang".to_string(), String::new())));
    }
}

#[test]
fn end_file_unknown_reason_is_error_other() {
    let h = harness();
    load_and_file_loaded(&h, "file:///a.mp4", None);
    h.controller
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Unknown,
            error_code: 0,
        })
        .unwrap();
    let state = h.controller.state().unwrap();
    assert_eq!(state.status, PlaybackStatus::Error);
    let error = state.error.unwrap();
    assert_eq!(error.kind, PlayerErrorKind::Other);
    assert!(!error.message.is_empty());
}

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
}

#[test]
fn random_event_sequences_preserve_invariants() {
    let mut rng = XorShift(0x9e37_79b9_7f4a_7c15);
    for round in 0..120 {
        let h = harness();
        let mut current_id = 0i64;
        for step in 0..80 {
            let action = rng.below(18);
            match action {
                0 => {
                    let url = format!("file:///r{round}_{step}.mp4");
                    let start = if rng.below(2) == 0 {
                        Some(rng.below(120_000))
                    } else {
                        None
                    };
                    h.controller
                        .load(&LoadRequest {
                            url,
                            start_position_ms: start,
                            paused: false,
                        })
                        .unwrap();
                    current_id = h.bridge.next_entry_id.load(Ordering::SeqCst) - 1;
                }
                1 => {
                    let id = if current_id == 0 { 1 } else { current_id };
                    h.controller
                        .on_event(PlayerEvent::StartFile { entry_id: id })
                        .unwrap();
                }
                2 => {
                    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
                }
                3 => {
                    h.controller.on_event(PlayerEvent::Seek).unwrap();
                }
                4 => {
                    h.controller.on_event(PlayerEvent::PlaybackRestart).unwrap();
                }
                5 => {
                    let id = if rng.below(2) == 0 {
                        current_id.saturating_sub(1).max(1)
                    } else {
                        current_id.max(1)
                    };
                    let reason = match rng.below(5) {
                        0 => EndFileReason::Eof,
                        1 => EndFileReason::Stop,
                        2 => EndFileReason::Quit,
                        3 => EndFileReason::Error,
                        _ => EndFileReason::Redirect,
                    };
                    let error_code = [-13, -17, -14, -15][rng.below(4) as usize];
                    h.controller
                        .on_event(PlayerEvent::EndFile {
                            entry_id: id,
                            reason,
                            error_code,
                        })
                        .unwrap();
                }
                6 => {
                    change(&h, "pause", PropertyValue::Flag(rng.below(2) == 0)).unwrap();
                }
                7 => {
                    change(&h, "eof-reached", PropertyValue::Flag(rng.below(2) == 0)).unwrap();
                }
                8 => {
                    change(
                        &h,
                        "paused-for-cache",
                        PropertyValue::Flag(rng.below(2) == 0),
                    )
                    .unwrap();
                    change(&h, "seekable", PropertyValue::Flag(rng.below(2) == 0)).unwrap();
                }
                9 => {
                    let secs = if rng.below(5) == 0 {
                        0.0
                    } else {
                        (rng.below(3600) as f64) + (rng.below(1000) as f64) / 1000.0
                    };
                    change(&h, "duration", PropertyValue::Double(secs)).unwrap();
                }
                10 => {
                    let secs = (rng.below(7200) as f64) + (rng.below(1000) as f64) / 1000.0;
                    change(&h, "time-pos", PropertyValue::Double(secs)).unwrap();
                }
                11 => {
                    let secs = (rng.below(7200) as f64) + (rng.below(1000) as f64) / 1000.0;
                    change(&h, "demuxer-cache-time", PropertyValue::Double(secs)).unwrap();
                }
                12 => {
                    let pause = rng.below(2) == 0;
                    if pause {
                        let _ = h.controller.pause();
                    } else {
                        let _ = h.controller.play();
                    }
                }
                13 => {
                    let pos = rng.below(7200) * 1000;
                    let mode = if rng.below(2) == 0 {
                        SeekMode::Fast
                    } else {
                        SeekMode::Exact
                    };
                    let _ = h.controller.seek_to(pos, mode);
                }
                14 => {
                    let delta = (rng.below(20_000) as i64) - 10_000;
                    let _ = h.controller.seek_relative(delta, SeekMode::Fast);
                }
                15 => {
                    h.controller.stop().unwrap();
                    let state = h.controller.state().unwrap();
                    assert_eq!(state.status, PlaybackStatus::Idle);
                    // An end-file stop event must not turn Idle into Ended.
                    h.controller
                        .on_event(PlayerEvent::EndFile {
                            entry_id: current_id.max(1),
                            reason: EndFileReason::Stop,
                            error_code: 0,
                        })
                        .unwrap();
                    assert_ne!(h.controller.state().unwrap().status, PlaybackStatus::Ended);
                }
                16 => {
                    let status = h.controller.state().unwrap();
                    if status.status == PlaybackStatus::Error && status.current_url.is_some() {
                        h.controller.retry().unwrap();
                    }
                }
                _ => {
                    change(
                        &h,
                        "media-title",
                        PropertyValue::Text(format!("title {round}-{step}")),
                    )
                    .unwrap();
                }
            }

            let state = h.controller.state().unwrap();
            if state.status == PlaybackStatus::Loading {
                assert_eq!(state.duration_ms, None, "Loading must hide duration");
                assert_eq!(state.buffered_ms, None, "Loading must hide buffer");
                assert!(state.tracks.is_empty(), "Loading must hide tracks");
            }
            if let Some(duration) = state.duration_ms {
                assert!(state.position_ms <= duration, "position exceeded duration");
            }
            if state.status == PlaybackStatus::Error {
                assert!(
                    state.error.is_some(),
                    "Error status requires structured error"
                );
            } else {
                assert!(
                    state.error.is_none(),
                    "non-Error status must not carry error"
                );
            }
            if h.listener.last_position().is_some() && state.duration_ms.is_none() {
                // Buffered/position callbacks are still allowed without duration.
                let _ = Instant::now();
            }
        }
    }
}

#[test]
fn loadfile_paused_option_is_written() {
    let h = harness();
    h.controller
        .load(&LoadRequest {
            url: "file:///paused.mp4".into(),
            start_position_ms: Some(2_000),
            paused: true,
        })
        .unwrap();
    let args = h.bridge.last_load_args();
    assert_eq!(args[0], "loadfile");
    assert_eq!(args[2], "replace");
    assert!(args[4].contains("start=2.000"));
    assert!(args[4].contains("pause=yes"));

    h.controller
        .load(&LoadRequest {
            url: "file:///playing.mp4".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    let args = h.bridge.last_load_args();
    assert_eq!(args[4], "pause=no");
}

#[test]
fn panicking_listener_does_not_wedge_notification_dispatch() {
    struct PanicOnceListener {
        panicked: AtomicBool,
        count: AtomicUsize,
    }
    impl PlayerListener for PanicOnceListener {
        fn on_state_changed(&self, _state: &PlayerState) {
            if !self.panicked.swap(true, Ordering::SeqCst) {
                panic!("listener failure");
            }
            self.count.fetch_add(1, Ordering::SeqCst);
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }

    let listener = Arc::new(PanicOnceListener {
        panicked: AtomicBool::new(false),
        count: AtomicUsize::new(0),
    });
    let bridge = Arc::new(MockBridge::default());
    let controller =
        PlaybackController::new(bridge, PlayerConfig::default(), listener.clone()).unwrap();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        controller
            .on_property_changed("volume", PropertyValue::Double(55.0))
            .unwrap();
    }));
    assert!(panicked.is_err());
    assert!(!controller.state().unwrap().volume.eq(&100.0));
    controller
        .on_property_changed("volume", PropertyValue::Double(42.0))
        .unwrap();
    assert!(listener.count.load(Ordering::SeqCst) >= 1);
    assert!((controller.state().unwrap().volume - 42.0).abs() < 0.01);
}

#[test]
fn sub_auto_is_disabled_in_config_options() {
    let options = PlayerConfig::default().to_mpv_options();
    assert_eq!(options.get("sub-auto").map(String::as_str), Some("no"));
}

#[test]
fn notification_dispatch_does_not_lose_last_state_after_empty_race() {
    use std::sync::mpsc;

    let bridge = Arc::new(MockBridge::default());
    let listener = Arc::new(MockListener::new());
    let controller = Arc::new(
        PlaybackController::new(bridge, PlayerConfig::default(), listener.clone()).unwrap(),
    );
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let fired = Arc::new(AtomicBool::new(false));
    let fired_hook = fired.clone();
    controller.set_after_drain_hook(Some(Box::new(move || {
        if !fired_hook.swap(true, Ordering::SeqCst) {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
        }
    })));
    let first_controller = controller.clone();
    let first = thread::spawn(move || {
        first_controller
            .on_property_changed("volume", PropertyValue::Double(10.0))
            .unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    let second_controller = controller.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let second = thread::spawn(move || {
        second_controller
            .on_property_changed("volume", PropertyValue::Double(20.0))
            .unwrap();
        let _ = done_tx.send(());
    });
    done_rx.recv_timeout(Duration::from_secs(1)).unwrap();
    let _ = release_tx.send(());
    first.join().unwrap();
    second.join().unwrap();
    let expected = controller.state().unwrap();
    assert_eq!(
        listener.last_state().as_ref(),
        Some(&expected),
        "last notification was lost"
    );

    // Stress two threads mutating state many times.
    struct LastListener(Mutex<Option<PlayerState>>);
    impl PlayerListener for LastListener {
        fn on_state_changed(&self, state: &PlayerState) {
            *self.0.lock().unwrap() = Some(state.clone());
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }
    let last = Arc::new(LastListener(Mutex::new(None)));
    let stress_bridge = Arc::new(MockBridge::default());
    let stress = Arc::new(
        PlaybackController::new(stress_bridge, PlayerConfig::default(), last.clone()).unwrap(),
    );
    let mut workers = Vec::new();
    for worker in 0..2 {
        let controller = stress.clone();
        workers.push(thread::spawn(move || {
            for index in 0..20_000u32 {
                let value = 1.0 + ((index * 2 + worker) as f64) * 0.0001;
                controller
                    .on_property_changed("volume", PropertyValue::Double(value))
                    .unwrap();
            }
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    let expected = stress.state().unwrap();
    let matched = (0..1000).any(|_| {
        if last.0.lock().unwrap().as_ref() == Some(&expected) {
            true
        } else {
            thread::sleep(Duration::from_millis(1));
            false
        }
    });
    assert!(matched, "final state notification did not converge");
}

#[test]
fn reset_on_next_file_resets_aid_and_sid() {
    let opts = PlayerConfig::for_platform(PlayerPlatform::Linux).to_mpv_options();
    assert_eq!(
        opts.get("reset-on-next-file").map(String::as_str),
        Some("audio-delay,sub-delay,secondary-sid,aid,sid")
    );
}

#[test]
fn lightweight_snapshot_matches_full_state_fields() {
    let h = harness();
    let check = |h: &Harness| {
        let full = h.controller.state().unwrap();
        let snap = h.controller.snapshot().unwrap();
        assert_eq!(snap.status, full.status);
        assert_eq!(snap.position_ms, full.position_ms);
        assert_eq!(snap.duration_ms, full.duration_ms);
        assert_eq!(snap.paused, full.paused);
        assert_eq!(snap.seeking, full.seeking);
    };
    check(&h);
    h.controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    h.controller
        .on_property_changed("duration", PropertyValue::Double(120.0))
        .unwrap();
    h.controller
        .on_property_changed("time-pos", PropertyValue::Double(30.0))
        .unwrap();
    check(&h);
    h.controller.on_event(PlayerEvent::FileLoaded).unwrap();
    check(&h);
    h.controller
        .on_property_changed("pause", PropertyValue::Flag(true))
        .unwrap();
    check(&h);
    h.controller
        .on_property_changed("eof-reached", PropertyValue::Flag(true))
        .unwrap();
    check(&h);
}

#[test]
fn progress_property_updates_do_not_derive_full_state() {
    let bridge = Arc::new(MockBridge::default());
    let listener = Arc::new(MockListener::new());
    let controller = PlaybackController::new(
        bridge,
        PlayerConfig::for_platform(PlayerPlatform::Linux),
        listener.clone(),
    )
    .unwrap();
    controller
        .load(&LoadRequest {
            url: "/tmp/movie.mkv".into(),
            start_position_ms: None,
            paused: false,
        })
        .unwrap();
    controller
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    controller.on_event(PlayerEvent::FileLoaded).unwrap();
    let before = derive_state_call_count();
    for index in 0..1000 {
        controller
            .on_property_changed("time-pos", PropertyValue::Double(index as f64 / 100.0))
            .unwrap();
    }
    assert_eq!(
        derive_state_call_count(),
        before,
        "1000 time-pos updates derived the full state"
    );
    let before_cache = derive_state_call_count();
    for index in 0..1000 {
        controller
            .on_property_changed(
                "demuxer-cache-time",
                PropertyValue::Double(index as f64 / 100.0),
            )
            .unwrap();
    }
    assert_eq!(
        derive_state_call_count(),
        before_cache,
        "1000 demuxer-cache-time updates derived the full state"
    );
    let state = controller.state().unwrap();
    assert_eq!(state.position_ms, 9_990);
    assert_eq!(state.buffered_ms, Some(9_990));
    assert!(!state.seeking);
}
