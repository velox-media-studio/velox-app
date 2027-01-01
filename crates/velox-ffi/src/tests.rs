use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

struct PanicOnceListener {
    calls: AtomicUsize,
}

impl FfiPlayerListener for PanicOnceListener {
    fn on_state_changed(&self, _state: FfiPlayerState) {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            panic!("native listener failure");
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

struct PanicBridge;

impl FfiMpvBridge for PanicBridge {
    fn set_option(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_string(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_double(&self, _name: String, _value: f64) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn command(&self, _args: Vec<String>) -> Result<(), VeloxFfiError> {
        panic!("native bridge failure");
    }
    fn initialize(&self) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn observe_property(
        &self,
        _name: String,
        _format: FfiPropertyFormat,
    ) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn load_file(&self, _args: Vec<String>) -> Result<i64, VeloxFfiError> {
        Ok(1)
    }
    fn get_property_string(&self, _name: String) -> Result<Option<String>, VeloxFfiError> {
        Ok(None)
    }
}

#[test]
fn listener_adapter_catches_panic_and_keeps_receiving() {
    let listener = Arc::new(PanicOnceListener {
        calls: AtomicUsize::new(0),
    });
    struct SharedListener(Arc<PanicOnceListener>);
    impl FfiPlayerListener for SharedListener {
        fn on_state_changed(&self, state: FfiPlayerState) {
            self.0.on_state_changed(state);
        }
        fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
            self.0
                .on_position_changed(position_ms, buffered_ms, open_id);
        }
    }
    let adapter = ListenerAdapter::new(Box::new(SharedListener(listener.clone())));
    let state = PlayerState::default();
    adapter.on_state_changed(&state);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while listener.calls.load(Ordering::SeqCst) < 1 {
        assert!(
            std::time::Instant::now() < deadline,
            "first callback stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    adapter.on_state_changed(&state);
    while listener.calls.load(Ordering::SeqCst) < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "listener stalled after panic"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(listener.calls.load(Ordering::SeqCst), 2);
}

#[test]
fn bridge_adapter_converts_callback_panic_to_error() {
    let adapter = BridgeAdapter(Box::new(PanicBridge));
    let error = adapter.command(&["stop".into()]).unwrap_err();
    assert!(error.contains("panicked"), "error: {error}");
}

struct BasicBridge {
    next_entry: AtomicUsize,
}

impl BasicBridge {
    fn new() -> Self {
        Self {
            next_entry: AtomicUsize::new(1),
        }
    }
}

impl FfiMpvBridge for BasicBridge {
    fn set_option(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_string(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_double(&self, _name: String, _value: f64) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn command(&self, _args: Vec<String>) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn initialize(&self) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn observe_property(
        &self,
        _name: String,
        _format: FfiPropertyFormat,
    ) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn load_file(&self, _args: Vec<String>) -> Result<i64, VeloxFfiError> {
        Ok(self.next_entry.fetch_add(1, Ordering::SeqCst) as i64)
    }
    fn get_property_string(&self, _name: String) -> Result<Option<String>, VeloxFfiError> {
        Ok(None)
    }
}

type SessionSlot = Arc<std::sync::Mutex<Option<Arc<FfiPlayerSession>>>>;
type ActionSender = std::sync::mpsc::Sender<(Result<(), String>, std::time::Duration)>;

struct ActionListener {
    slot: SessionSlot,
    action: &'static str,
    fired: std::sync::atomic::AtomicBool,
    tx: std::sync::Mutex<Option<ActionSender>>,
}

impl FfiPlayerListener for ActionListener {
    fn on_state_changed(&self, _state: FfiPlayerState) {
        if self.fired.swap(true, Ordering::SeqCst) {
            return;
        }
        let session = self.slot.lock().unwrap().clone();
        let tx = self.tx.lock().unwrap().take();
        let (Some(session), Some(tx)) = (session, tx) else {
            return;
        };
        let started = std::time::Instant::now();
        let action = self.action;
        let result = catch_unwind(AssertUnwindSafe(|| match action {
            "stop" => session.stop(),
            "open_local" => session
                .open_local(
                    std::env::temp_dir()
                        .join("velox-ffi-open-local.mkv")
                        .to_string_lossy()
                        .into_owned(),
                    None,
                    None,
                    FfiStartAt::Beginning,
                    false,
                )
                .map(|_| ()),
            "retry" => session.retry(),
            "shutdown" => session.shutdown(),
            _ => unreachable!(),
        }))
        .map_err(|_| "panicked".to_string())
        .and_then(|result| result.map_err(|error| error.to_string()));
        let _ = tx.send((result, started.elapsed()));
    }

    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

fn run_callback_action(action: &'static str) {
    let slot: SessionSlot = Arc::new(std::sync::Mutex::new(None));
    let (tx, rx) = std::sync::mpsc::channel();
    let listener = Box::new(ActionListener {
        slot: slot.clone(),
        action,
        fired: std::sync::atomic::AtomicBool::new(false),
        tx: std::sync::Mutex::new(Some(tx)),
    });
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(BasicBridge::new()),
        listener,
        std::env::temp_dir()
            .join(format!("velox-ffi-{}", std::process::id()))
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    *slot.lock().unwrap() = Some(session.clone());
    let worker_session = session.clone();
    let (open_tx, open_rx) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = worker_session.open_local(
            std::env::temp_dir()
                .join("velox-ffi-a.mkv")
                .to_string_lossy()
                .into_owned(),
            None,
            None,
            FfiStartAt::Beginning,
            false,
        );
        let _ = open_tx.send(result);
    });
    let result = rx.recv_timeout(std::time::Duration::from_secs(3));
    match result {
        Ok((Ok(()), elapsed)) => {
            assert!(
                elapsed < std::time::Duration::from_secs(1),
                "{action} took {elapsed:?}"
            );
        }
        Ok((Err(error), _)) => panic!("{action} callback failed: {error}"),
        Err(_) => {
            let _ = session.shutdown();
            let _ = worker;
            panic!("{action} callback did not fire or return");
        }
    }
    let _ = open_rx.recv_timeout(std::time::Duration::from_secs(1));
    let _ = worker.join();
    let _ = session.shutdown();
}

#[test]
fn callback_can_call_stop_open_local_retry_and_shutdown_without_deadlock() {
    for action in ["stop", "open_local", "retry", "shutdown"] {
        run_callback_action(action);
    }
}

struct SlowListener {
    entered: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    release: std::sync::Mutex<bool>,
    cv: std::sync::Condvar,
    slow: std::sync::atomic::AtomicBool,
}

impl FfiPlayerListener for SlowListener {
    fn on_state_changed(&self, _state: FfiPlayerState) {
        if !self.slow.load(Ordering::SeqCst) {
            return;
        }
        if let Some(tx) = self.entered.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let mut released = self.release.lock().unwrap();
        while !*released {
            released = self.cv.wait(released).unwrap();
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn blocked_native_callback_does_not_block_pause_or_property_change() {
    let entered = std::sync::Mutex::new(None);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    *entered.lock().unwrap() = Some(entered_tx);
    let listener = Arc::new(SlowListener {
        entered,
        release: std::sync::Mutex::new(false),
        cv: std::sync::Condvar::new(),
        slow: std::sync::atomic::AtomicBool::new(true),
    });
    struct SharedListener(Arc<SlowListener>);
    impl FfiPlayerListener for SharedListener {
        fn on_state_changed(&self, state: FfiPlayerState) {
            self.0.on_state_changed(state);
        }
        fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
            self.0
                .on_position_changed(position_ms, buffered_ms, open_id);
        }
    }
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(BasicBridge::new()),
        Box::new(SharedListener(listener.clone())),
        std::env::temp_dir()
            .join(format!("velox-ffi-slow-{}", std::process::id()))
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    let trigger_session = session.clone();
    let trigger = std::thread::spawn(move || {
        let _ = trigger_session.set_volume(50.0);
    });
    entered_rx
        .recv_timeout(std::time::Duration::from_secs(1))
        .expect("callback did not start");

    let measure = |name: &'static str, call: &(dyn Fn() + Sync)| -> Option<std::time::Duration> {
        let (tx, rx) = std::sync::mpsc::channel();
        let start = std::time::Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                call();
                let _ = tx.send(());
            });
            match rx.recv_timeout(std::time::Duration::from_millis(300)) {
                Ok(()) => Some(start.elapsed()),
                Err(_) => {
                    eprintln!("{name} blocked on native callback");
                    None
                }
            }
        })
    };
    let pause = {
        let s = session.clone();
        measure("pause", &move || {
            let _ = s.pause();
        })
    };
    let prop = {
        let s = session.clone();
        measure("on_property_changed", &move || {
            let _ = s.on_property_changed("time-pos".into(), FfiPropertyValue::Double(1.0));
        })
    };
    *listener.release.lock().unwrap() = true;
    listener.cv.notify_all();
    let _ = trigger.join();
    let _ = session.shutdown();
    assert!(
        pause.is_some(),
        "pause blocked while native callback was stuck"
    );
    assert!(
        prop.is_some(),
        "on_property_changed blocked while native callback was stuck"
    );
}

struct LastStateListener {
    last: std::sync::Mutex<Option<FfiPlayerState>>,
    cv: std::sync::Condvar,
    calls: std::sync::atomic::AtomicUsize,
}

impl FfiPlayerListener for LastStateListener {
    fn on_state_changed(&self, state: FfiPlayerState) {
        *self.last.lock().unwrap() = Some(state);
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.cv.notify_all();
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn ten_thousand_state_changes_deliver_final_state() {
    let listener = Arc::new(LastStateListener {
        last: std::sync::Mutex::new(None),
        cv: std::sync::Condvar::new(),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    struct Shared(Arc<LastStateListener>);
    impl FfiPlayerListener for Shared {
        fn on_state_changed(&self, state: FfiPlayerState) {
            self.0.on_state_changed(state);
        }
        fn on_position_changed(&self, position_ms: u64, buffered_ms: Option<u64>, open_id: u64) {
            self.0
                .on_position_changed(position_ms, buffered_ms, open_id);
        }
    }
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(BasicBridge::new()),
        Box::new(Shared(listener.clone())),
        std::env::temp_dir()
            .join(format!("velox-ffi-many-{}", std::process::id()))
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    for index in 0..10_000 {
        session.set_volume((index % 100) as f64).unwrap();
    }
    let final_value = 99.0;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut last = listener.last.lock().unwrap();
    loop {
        if last
            .as_ref()
            .is_some_and(|state| state.volume == final_value)
        {
            break;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            panic!(
                "final state not delivered: {:?}",
                last.as_ref().map(|s| s.volume)
            );
        }
        let (guard, _) = listener
            .cv
            .wait_timeout(last, deadline.saturating_duration_since(now))
            .unwrap();
        last = guard;
    }
    drop(last);
    let _ = session.shutdown();
}

struct RecordingBridge {
    props: std::sync::Mutex<Vec<(String, String)>>,
    commands: std::sync::Mutex<Vec<Vec<String>>>,
}

impl FfiMpvBridge for RecordingBridge {
    fn set_option(&self, _name: String, _value: String) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_string(&self, name: String, value: String) -> Result<(), VeloxFfiError> {
        self.props.lock().unwrap().push((name, value));
        Ok(())
    }
    fn set_property_bool(&self, _name: String, _value: bool) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn set_property_double(&self, _name: String, _value: f64) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn command(&self, args: Vec<String>) -> Result<(), VeloxFfiError> {
        self.commands.lock().unwrap().push(args);
        Ok(())
    }
    fn initialize(&self) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn observe_property(
        &self,
        _name: String,
        _format: FfiPropertyFormat,
    ) -> Result<(), VeloxFfiError> {
        Ok(())
    }
    fn load_file(&self, _args: Vec<String>) -> Result<i64, VeloxFfiError> {
        Ok(1)
    }
    fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError> {
        if name == "track-list" {
            Ok(Some(r#"[{"id":2,"type":"video","selected":true}]"#.into()))
        } else {
            Ok(None)
        }
    }
}

#[test]
fn video_enabled_and_audio_output_reload_ffi_methods() {
    let bridge = Arc::new(RecordingBridge {
        props: std::sync::Mutex::new(Vec::new()),
        commands: std::sync::Mutex::new(Vec::new()),
    });
    struct Adapter(Arc<RecordingBridge>);
    impl FfiMpvBridge for Adapter {
        fn set_option(&self, name: String, value: String) -> Result<(), VeloxFfiError> {
            self.0.set_option(name, value)
        }
        fn set_property_string(&self, name: String, value: String) -> Result<(), VeloxFfiError> {
            self.0.set_property_string(name, value)
        }
        fn set_property_bool(&self, name: String, value: bool) -> Result<(), VeloxFfiError> {
            self.0.set_property_bool(name, value)
        }
        fn set_property_double(&self, name: String, value: f64) -> Result<(), VeloxFfiError> {
            self.0.set_property_double(name, value)
        }
        fn command(&self, args: Vec<String>) -> Result<(), VeloxFfiError> {
            self.0.command(args)
        }
        fn initialize(&self) -> Result<(), VeloxFfiError> {
            self.0.initialize()
        }
        fn observe_property(
            &self,
            name: String,
            format: FfiPropertyFormat,
        ) -> Result<(), VeloxFfiError> {
            self.0.observe_property(name, format)
        }
        fn load_file(&self, args: Vec<String>) -> Result<i64, VeloxFfiError> {
            self.0.load_file(args)
        }
        fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError> {
            self.0.get_property_string(name)
        }
    }
    let cache = std::env::temp_dir()
        .join(format!("velox-ffi-extra-{}", std::process::id()))
        .to_string_lossy()
        .into_owned();
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(Adapter(bridge.clone())),
        Box::new(NoopFfiListener),
        cache,
    )
    .unwrap();
    // Idle: succeeds without issuing ao-reload.
    session.reload_audio_output().unwrap();
    session.flush().unwrap();
    assert!(bridge.commands.lock().unwrap().is_empty());

    let media = std::env::temp_dir().join(format!("velox-ffi-media-{}.mkv", std::process::id()));
    std::fs::write(&media, b"media").unwrap();
    session
        .open_local(
            media.to_string_lossy().into_owned(),
            None,
            None,
            FfiStartAt::Beginning,
            false,
        )
        .unwrap();
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let vid = |off: bool| {
        let props = bridge.props.lock().unwrap();
        let last = props.iter().rev().find(|(name, _)| name == "vid");
        last.is_some_and(|(_, value)| (value == "no") == off)
    };
    // The URL is published once the file is being loaded.
    wait("never loading", &|| session.state().current_url.is_some());
    session
        .on_event(FfiPlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    session.on_event(FfiPlayerEvent::FileLoaded).unwrap();
    session.set_video_enabled(false).unwrap();
    wait("vid=no never sent", &|| vid(true));
    session.set_video_enabled(true).unwrap();
    wait("video never restored", &|| vid(false));
    session.reload_audio_output().unwrap();
    wait("ao-reload never sent", &|| {
        let commands = bridge.commands.lock().unwrap();
        commands
            .iter()
            .any(|args| args.first().map(String::as_str) == Some("ao-reload"))
    });
    let _ = session.shutdown();
    let _ = std::fs::remove_file(media);
}

#[cfg(unix)]
#[test]
fn descriptor_numbers_that_are_not_open_are_errors() {
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(BasicBridge::new()),
        Box::new(NoopFfiListener),
        std::env::temp_dir()
            .join(format!("velox-ffi-fd-{}", std::process::id()))
            .to_string_lossy()
            .into_owned(),
    )
    .unwrap();
    // Negative, and a number far above anything this process has open.
    for fd in [-1, 987_654] {
        let opened = session.open_fd(fd, None, None, FfiStartAt::Beginning, false);
        assert!(opened.is_err(), "open_fd({fd}): {opened:?}");
        let added = session.add_subtitle_fd(fd, Some("a.srt".into()), None, None, true);
        assert!(added.is_err(), "add_subtitle_fd({fd}): {added:?}");
    }
    session.shutdown().unwrap();
}

struct NoopFfiListener;

impl FfiPlayerListener for NoopFfiListener {
    fn on_state_changed(&self, _state: FfiPlayerState) {}
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn unexpected_callback_error_converts_to_ffi_error() {
    fn assert_from<T: From<uniffi::UnexpectedUniFFICallbackError>>() {}
    assert_from::<VeloxFfiError>();
}

#[cfg(unix)]
#[test]
fn a_session_without_a_library_searches_for_black_bars() {
    let cache = std::env::temp_dir().join(format!("velox-bars-{}", std::process::id()));
    let session = FfiPlayerSession::new(
        default_player_config(FfiPlayerPlatform::Macos),
        Box::new(BasicBridge::new()),
        Box::new(PanicOnceListener {
            calls: AtomicUsize::new(1),
        }),
        cache.to_string_lossy().into_owned(),
    )
    .expect("session");
    assert!(session.inner.searches_for_bars());
    session.shutdown().expect("shutdown");
    let _ = std::fs::remove_dir_all(cache);
}
