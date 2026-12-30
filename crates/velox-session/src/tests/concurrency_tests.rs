use super::fakes::*;
use super::support::*;
use super::*;
use crate::core::bridge::FENCE_PROPERTY;

#[derive(Clone, Copy)]
struct ThreadedFakeConfig {
    loaded_delay_ms: (u64, u64),
    end_chance_percent: u64,
    error_chance_percent: u64,
    disconnect_chance_percent: u64,
    auto_eof_ms: Option<u64>,
}

impl Default for ThreadedFakeConfig {
    fn default() -> Self {
        Self {
            loaded_delay_ms: (5, 25),
            end_chance_percent: 4,
            error_chance_percent: 2,
            disconnect_chance_percent: 1,
            auto_eof_ms: None,
        }
    }
}

struct ThreadedFakeCurrent {
    entry_id: i64,
    key_index: usize,
    load_time: std::time::Instant,
    loaded_delay_ms: u64,
    started: bool,
    loaded: bool,
    paused: bool,
    ended: bool,
    tick: u64,
    next_emit: std::time::Instant,
    next_decision: std::time::Instant,
    position: f64,
    /// Named by the load. The player owns it only once the entry starts.
    #[cfg(unix)]
    pending_fd: Option<i32>,
}

struct ThreadedFakeState {
    next_entry: i64,
    current: Option<ThreadedFakeCurrent>,
    #[cfg(unix)]
    current_fd: Option<std::os::unix::io::OwnedFd>,
    pause_calls: usize,
    stop_calls: usize,
    load_log: Vec<(i64, String, String)>,
    /// Entries a `StartFile` was reported for.
    started: Vec<i64>,
    pending_title: Option<String>,
    current_key: Option<String>,
    rng: u64,
    fence: Option<String>,
}

struct ThreadedFakeBridge {
    state: Arc<Mutex<ThreadedFakeState>>,
    stop: Arc<AtomicBool>,
    config: ThreadedFakeConfig,
}

impl ThreadedFakeBridge {
    fn new(config: ThreadedFakeConfig) -> Self {
        Self {
            state: Arc::new(Mutex::new(ThreadedFakeState {
                next_entry: 0,
                current: None,
                #[cfg(unix)]
                current_fd: None,
                pause_calls: 0,
                stop_calls: 0,
                fence: None,
                load_log: Vec::new(),
                started: Vec::new(),
                pending_title: None,
                current_key: None,
                rng: 0x5eed_1234_abcd_ef01,
            })),
            stop: Arc::new(AtomicBool::new(false)),
            config,
        }
    }

    fn is_audible(&self) -> bool {
        let state = self.state.lock().unwrap();
        state
            .current
            .as_ref()
            .is_some_and(|current| !current.paused && !current.ended)
    }

    fn pause_calls(&self) -> usize {
        self.state.lock().unwrap().pause_calls
    }

    fn stop_calls(&self) -> usize {
        self.state.lock().unwrap().stop_calls
    }

    fn load_log(&self) -> Vec<(i64, String, String)> {
        self.state.lock().unwrap().load_log.clone()
    }

    fn current_key(&self) -> Option<String> {
        self.state.lock().unwrap().current_key.clone()
    }

    /// An entry that started earlier. A player never reports the start of one
    /// it dropped before opening it.
    fn previous_started_entry_id(&self) -> Option<i64> {
        let state = self.state.lock().unwrap();
        state.started.iter().rev().nth(1).copied()
    }

    fn spawn_events(self: &Arc<Self>, session: Arc<PlayerSession>) -> std::thread::JoinHandle<()> {
        let bridge = Arc::clone(self);
        std::thread::Builder::new()
            .name("velox-threaded-fake".into())
            .spawn(move || {
                enum Action {
                    Event(PlayerEvent),
                    Property(&'static str, PropertyValue),
                    Disconnect,
                }
                let mut local_rng = 0x9e37_79b9_7f4a_7c15u64;
                loop {
                    if bridge.stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let now = std::time::Instant::now();
                    let mut actions = Vec::new();
                    {
                        let mut state = bridge.state.lock().unwrap();
                        if let Some(fence) = state.fence.take() {
                            actions
                                .push(Action::Property(FENCE_PROPERTY, PropertyValue::Text(fence)));
                        }
                        local_rng = local_rng
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        #[cfg(unix)]
                        if let Some(raw) = state
                            .current
                            .as_mut()
                            .filter(|current| now >= current.load_time)
                            .and_then(|current| current.pending_fd.take())
                        {
                            use std::os::unix::io::{FromRawFd, OwnedFd};
                            state.current_fd = Some(unsafe { OwnedFd::from_raw_fd(raw) });
                        }
                        // Reported below, in this same iteration.
                        if let Some(entry) = state
                            .current
                            .as_ref()
                            .filter(|current| !current.started && now >= current.load_time)
                            .map(|current| current.entry_id)
                        {
                            state.started.push(entry);
                        }
                        if let Some(current) = state.current.as_mut() {
                            let delay = Duration::from_millis(current.loaded_delay_ms);
                            if !current.started && now >= current.load_time {
                                current.started = true;
                                actions.push(Action::Event(PlayerEvent::StartFile {
                                    entry_id: current.entry_id,
                                }));
                            }
                            if current.started
                                && !current.loaded
                                && now >= current.load_time + delay
                            {
                                current.loaded = true;
                                let index = current.key_index;
                                actions.push(Action::Event(PlayerEvent::FileLoaded));
                                actions.push(Action::Property(
                                    "duration",
                                    PropertyValue::Double((index as f64) * 1000.0 + 300.0),
                                ));
                                actions
                                    .push(Action::Property("seekable", PropertyValue::Flag(true)));
                                actions.push(Action::Event(PlayerEvent::PlaybackRestart));
                            } else if current.loaded && !current.ended {
                                if !current.paused && now >= current.next_emit {
                                    let pos = (current.key_index as f64) * 1000.0
                                        + (current.tick as f64) * 0.1;
                                    current.position = pos;
                                    current.tick += 1;
                                    current.next_emit = now + Duration::from_millis(4);
                                    actions.push(Action::Property(
                                        "time-pos",
                                        PropertyValue::Double(pos),
                                    ));
                                }
                                let end_now = bridge.config.auto_eof_ms.is_some_and(|delay_ms| {
                                    now >= current.load_time
                                        + delay
                                        + Duration::from_millis(delay_ms)
                                });
                                let random_decision = bridge.config.auto_eof_ms.is_none()
                                    && !current.paused
                                    && now >= current.next_decision;
                                if end_now || random_decision {
                                    let roll = if random_decision {
                                        current.next_decision = now + Duration::from_millis(18);
                                        local_rng % 100
                                    } else {
                                        0
                                    };
                                    let end_pct = bridge.config.end_chance_percent;
                                    let err_pct = end_pct + bridge.config.error_chance_percent;
                                    let disc_pct =
                                        err_pct + bridge.config.disconnect_chance_percent;
                                    if roll < end_pct || end_now {
                                        // The last frame stays open, as with keep-open.
                                        current.ended = true;
                                        current.position =
                                            (current.key_index as f64) * 1000.0 + 299.0;
                                        actions.push(Action::Property(
                                            "time-pos",
                                            PropertyValue::Double(current.position),
                                        ));
                                        actions.push(Action::Property(
                                            "eof-reached",
                                            PropertyValue::Flag(true),
                                        ));
                                    } else if roll < err_pct {
                                        current.ended = true;
                                        let entry_id = current.entry_id;
                                        actions.push(Action::Event(PlayerEvent::EndFile {
                                            entry_id,
                                            reason: EndFileReason::Error,
                                            error_code: -13,
                                        }));
                                    } else if roll < disc_pct {
                                        actions.push(Action::Disconnect);
                                    }
                                }
                            }
                        }
                    }
                    for action in actions {
                        match action {
                            Action::Event(event) => {
                                let _ = session.on_event(event);
                            }
                            Action::Property(name, value) => {
                                let _ = session.on_property_changed(name, value);
                            }
                            Action::Disconnect => {
                                session.test_fail_current_health_with(ErrorCategory::Unreachable);
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
            .unwrap()
    }
}

impl MpvBridge for ThreadedFakeBridge {
    fn set_option(&self, _name: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_property_string(&self, _name: &str, value: &str) -> Result<(), String> {
        if _name == FENCE_PROPERTY {
            self.state.lock().unwrap().fence = Some(value.to_string());
        }
        if _name == "force-media-title" {
            self.state.lock().unwrap().pending_title = Some(value.to_string());
        }
        Ok(())
    }
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        if name == "pause" {
            let mut state = self.state.lock().unwrap();
            if value {
                state.pause_calls += 1;
            }
            if let Some(current) = state.current.as_mut() {
                current.paused = value;
            }
        }
        Ok(())
    }
    fn set_property_double(&self, _name: &str, _value: f64) -> Result<(), String> {
        Ok(())
    }
    fn command(&self, args: &[String]) -> Result<(), String> {
        if args.first().map(String::as_str) == Some("stop") {
            let mut state = self.state.lock().unwrap();
            state.stop_calls += 1;
            state.current = None;
            state.current_key = None;
            #[cfg(unix)]
            {
                state.current_fd = None;
            }
        }
        Ok(())
    }
    fn initialize(&self) -> Result<(), String> {
        Ok(())
    }
    fn observe_property(&self, _name: &str, _format: PropertyFormat) -> Result<(), String> {
        Ok(())
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        let url = args.get(1).cloned().unwrap_or_default();
        let options = args.get(4).cloned().unwrap_or_default();
        let filename = url.rsplit('/').next().unwrap_or(&url);
        let mut state = self.state.lock().unwrap();
        let key_from_title = state
            .pending_title
            .as_deref()
            .and_then(|title| title.strip_prefix("Title k"))
            .and_then(|rest| rest.parse::<usize>().ok());
        let key_from_url = filename
            .trim_start_matches('k')
            .split('.')
            .next()
            .and_then(|value| value.parse::<usize>().ok());
        let key_index = key_from_title.or(key_from_url).unwrap_or(0);
        state.current_key = Some(format!("k{key_index}"));
        // The previous file is closed; the new one is not open yet.
        #[cfg(unix)]
        {
            state.current_fd = None;
        }
        state.next_entry += 1;
        let entry_id = state.next_entry;
        state.rng = state
            .rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let (lo, hi) = self.config.loaded_delay_ms;
        let delay_ms = lo + (state.rng % (hi.saturating_sub(lo).max(1)));
        let now = std::time::Instant::now();
        state.current = Some(ThreadedFakeCurrent {
            entry_id,
            key_index,
            load_time: now,
            loaded_delay_ms: delay_ms,
            started: false,
            loaded: false,
            paused: options.contains("pause=yes"),
            ended: false,
            position: (key_index as f64) * 1000.0,
            tick: 0,
            next_emit: now,
            next_decision: now + Duration::from_millis(25),
            #[cfg(unix)]
            pending_fd: url
                .strip_prefix("fdclose://")
                .and_then(|raw| raw.parse().ok()),
        });
        state
            .load_log
            .push((entry_id, url.clone(), options.clone()));
        Ok(entry_id)
    }
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        let state = self.state.lock().unwrap();
        let Some(current) = state.current.as_ref() else {
            return Ok(None);
        };
        Ok(match name {
            "time-pos" => Some(current.position.to_string()),
            "duration" => Some(((current.key_index as f64) * 1000.0 + 300.0).to_string()),
            "eof-reached" => Some(if current.ended { "yes" } else { "no" }.into()),
            "seekable" => Some("yes".into()),
            "seeking" => Some("no".into()),
            _ => None,
        })
    }
}

struct ChaosResolver {
    path: PathBuf,
    filename: String,
    seed: Arc<AtomicU64>,
    allow_fail: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
}

impl ChaosResolver {
    fn new(dir: &TempDir, key: &str, seed: u64, allow_fail: Arc<AtomicBool>) -> Self {
        Self {
            path: dir.path().join(format!("{key}.mkv")),
            filename: format!("{key}.mkv"),
            seed: Arc::new(AtomicU64::new(seed)),
            allow_fail,
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl MediaResolver for ChaosResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let old = self.seed.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::SeqCst);
        let mut x = old.wrapping_mul(6364136223846793005).wrapping_add(1);
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        let delay_ms = x % 31;
        let fail_roll = (x >> 8) % 100;
        let fail = self.allow_fail.load(Ordering::SeqCst) && fail_roll < 15;
        let path = self.path.clone();
        let filename = self.filename.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if fail {
                return Err(SessionError::Protocol(ProtocolError::Unreachable(
                    "chaos".into(),
                )));
            }
            Ok(ResolvedMedia::new(MediaLocation::LocalPath(path), filename))
        })
    }
}

fn wait_thread_quiet(session: &PlayerSession, timeout: Duration) -> PlayerState {
    let start = Instant::now();
    loop {
        let state = session.state();
        let opening = session.state().status == PlaybackStatus::Opening;
        if !opening
            && state.status != PlaybackStatus::Loading
            && start.elapsed() >= Duration::from_millis(30)
        {
            return state;
        }
        if start.elapsed() > timeout {
            return state;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
struct FdChaosResolver {
    path: PathBuf,
    seed: Arc<AtomicU64>,
    allow_fail: Arc<AtomicBool>,
}

#[cfg(unix)]
impl FdChaosResolver {
    fn new(path: PathBuf, seed: u64, allow_fail: Arc<AtomicBool>) -> Self {
        Self {
            path,
            seed: Arc::new(AtomicU64::new(seed)),
            allow_fail,
        }
    }
}

#[cfg(unix)]
impl MediaResolver for FdChaosResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let old = self.seed.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::SeqCst);
        let mut x = old.wrapping_mul(6364136223846793005).wrapping_add(1);
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        let delay_ms = x % 31;
        let fail = self.allow_fail.load(Ordering::SeqCst) && ((x >> 8) % 100) < 15;
        let path = self.path.clone();
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            if fail {
                return Err(SessionError::Protocol(ProtocolError::Unreachable(
                    "chaos".into(),
                )));
            }
            let file = File::open(&path).map_err(|error| SessionError::Io(error.to_string()))?;
            use std::os::unix::io::OwnedFd;
            let owned: OwnedFd = file.into();
            Ok(ResolvedMedia::new(
                MediaLocation::Fd {
                    fd: owned,
                    filename: None,
                },
                "fd-media.mkv",
            ))
        })
    }
}

struct ThreadedFakeHarness {
    dir: TempDir,
    bridge: Arc<ThreadedFakeBridge>,
    session: Arc<PlayerSession>,
    pump: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ThreadedFakeHarness {
    fn drop(&mut self) {
        self.bridge.stop.store(true, Ordering::SeqCst);
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
        let _ = self.session.close();
    }
}

#[test]
fn threaded_fake_player_auto_advance_plays_every_item_in_order() {
    let dir = TempDir::new();
    let allow_fail = Arc::new(AtomicBool::new(false));
    let bridge = Arc::new(ThreadedFakeBridge::new(ThreadedFakeConfig {
        loaded_delay_ms: (2, 5),
        end_chance_percent: 0,
        error_chance_percent: 0,
        disconnect_chance_percent: 0,
        auto_eof_ms: Some(30),
    }));
    let store = Arc::new(RecordingStore::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    let clock = Arc::new(ManualClock::new());
    options.clock = clock.clone();
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let pump = bridge.spawn_events(session.clone());
    let items: Vec<QueueItem> = (0..8)
        .map(|i| {
            let key = format!("k{i}");
            QueueItem {
                key: key.clone(),
                title: format!("Title {key}"),
                subtitle: None,
                file_id: Some(i + 1),
                resolver: Arc::new(ChaosResolver::new(&dir, &key, i + 1, allow_fail.clone())),
            }
        })
        .collect();
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    session.test_settle();
    assert!(wait_until(Duration::from_secs(6), || {
        // Automatic advances are spaced a second apart.
        clock.advance(Duration::from_millis(100));
        session
            .state()
            .queue
            .as_ref()
            .is_some_and(|queue| queue.finished)
    }));
    let loads = bridge.load_log();
    let urls: Vec<String> = loads.iter().map(|(_, url, _)| url.clone()).collect();
    assert!(urls.len() >= 8, "loads: {urls:?}");
    for (index, url) in urls.iter().take(8).enumerate() {
        assert!(
            url.ends_with(&format!("k{index}.mkv")),
            "item {index} skipped/reordered: {urls:?}"
        );
    }
    assert!(wait_until(Duration::from_secs(2), || {
        store.saves().len() >= 8
    }));
    bridge.stop.store(true, Ordering::SeqCst);
    pump.join().unwrap();
    session.close().unwrap();
}

#[test]
fn threaded_fake_player_opening_pauses_old_audio_and_hides_old_positions() {
    let dir = TempDir::new();
    let allow_fail = Arc::new(AtomicBool::new(false));
    let bridge = Arc::new(ThreadedFakeBridge::new(ThreadedFakeConfig {
        loaded_delay_ms: (2, 5),
        end_chance_percent: 0,
        error_chance_percent: 0,
        disconnect_chance_percent: 0,
        auto_eof_ms: None,
    }));
    let store = Arc::new(RecordingStore::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let pump = bridge.spawn_events(session.clone());
    // Held until the old file is silent, so the open cannot finish first.
    let next = Arc::new(GatedResolver::new(dir.path().join("k1.mkv"), "k1.mkv"));
    let items = vec![
        QueueItem {
            key: "k0".into(),
            title: "Title k0".into(),
            subtitle: None,
            file_id: Some(1),
            resolver: Arc::new(ChaosResolver::new(&dir, "k0", 11, allow_fail.clone())),
        },
        QueueItem {
            key: "k1".into(),
            title: "Title k1".into(),
            subtitle: None,
            file_id: Some(2),
            resolver: next.clone(),
        },
    ];
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        let state = session.state();
        state.status == PlaybackStatus::Playing && state.current_url.is_some()
    }));
    assert!(wait_until(Duration::from_secs(1), || bridge.is_audible()));
    let pauses_before = bridge.pause_calls();
    let opener = {
        let session = session.clone();
        std::thread::spawn(move || session.next())
    };
    assert!(wait_until(Duration::from_secs(1), || {
        session.state().status == PlaybackStatus::Opening
    }));
    // The pause is carried out by the player thread.
    assert!(
        wait_until(Duration::from_secs(1), || !bridge.is_audible()),
        "old playback stayed audible during open"
    );
    assert!(bridge.pause_calls() > pauses_before);
    assert_eq!(session.state().status, PlaybackStatus::Opening);
    opener.join().unwrap().unwrap();
    next.release.notify_one();
    assert!(wait_until(Duration::from_secs(2), || {
        let state = session.state();
        state.status == PlaybackStatus::Playing
            && state
                .current_url
                .as_deref()
                .is_some_and(|url| url.ends_with("k1.mkv"))
    }));
    let stops_before = bridge.stop_calls();
    bridge.stop.store(true, Ordering::SeqCst);
    pump.join().unwrap();
    session.close().unwrap();
    assert!(bridge.stop_calls() > stops_before);
}

fn state_matches_listener(a: &PlayerState, b: &PlayerState) -> bool {
    let mut a = a.clone();
    let mut b = b.clone();
    a.position_ms = 0;
    b.position_ms = 0;
    a.buffered_ms = None;
    b.buffered_ms = None;
    a == b
}

#[test]
fn concurrent_three_threads_2000_steps_keep_invariants() {
    let seeds: [u64; 5] = [
        0x1234_5678_9abc_def0,
        0x0bad_f00d_cafe_beef,
        0x1111_2222_3333_4444,
        0xdead_beef_1234_5678,
        0x5eed_5eed_5eed_5eed,
    ];
    let test_started = Instant::now();
    for seed_base in seeds {
        let seed_started = Instant::now();
        let dir = TempDir::new();
        let allow_fail = Arc::new(AtomicBool::new(true));
        let bridge = Arc::new(ThreadedFakeBridge::new(ThreadedFakeConfig::default()));
        let store = Arc::new(RecordingStore::new());
        let clock = Arc::new(ManualClock::new());
        let listener = Arc::new(CapturingListener::default());
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store.clone();
        options.clock = clock.clone();
        let session =
            PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
        let pump = bridge.spawn_events(session.clone());
        let mut harness = ThreadedFakeHarness {
            dir,
            bridge: bridge.clone(),
            session: session.clone(),
            pump: Some(pump),
        };
        let dir = &harness.dir;
        for i in 0..6 {
            fs::write(dir.path().join(format!("k{i}.mkv")), b"media").unwrap();
        }
        #[cfg(unix)]
        let fd_before: usize = (0..6)
            .map(|i| open_fd_count_for_path(&dir.path().join(format!("k{i}.mkv"))))
            .sum();
        #[cfg(not(unix))]
        let fd_before = 0usize;
        assert_eq!(fd_before, 0);
        let shared_items: Vec<Arc<dyn MediaResolver>> = (0..6)
            .map(|i| {
                let seed = seed_base.wrapping_add((i as u64 + 1) * 1000 + 17);
                #[cfg(unix)]
                if i < 2 {
                    return Arc::new(FdChaosResolver::new(
                        dir.path().join(format!("k{i}.mkv")),
                        seed,
                        allow_fail.clone(),
                    )) as Arc<dyn MediaResolver>;
                }
                if i == 2 || i == 4 {
                    return Arc::new(SwitchableSourceResolver::new(
                        Arc::new(FakeSource::new(vec![b'x'; 4096])),
                        &format!("k{i}.mkv"),
                    )) as Arc<dyn MediaResolver>;
                }
                Arc::new(ChaosResolver::new(
                    dir,
                    &format!("k{i}"),
                    seed,
                    allow_fail.clone(),
                )) as Arc<dyn MediaResolver>
            })
            .collect();
        let item_for = |index: usize| QueueItem {
            key: format!("k{index}"),
            title: format!("Title k{index}"),
            subtitle: None,
            file_id: Some(index as u64 + 1),
            resolver: shared_items[index].clone(),
        };
        let last_pause_request = Arc::new(Mutex::new(None::<bool>));
        let op_log = Arc::new(Mutex::new(Vec::<String>::new()));
        let stop_observer = Arc::new(AtomicBool::new(false));
        let violation = Arc::new(Mutex::new(Option::<String>::None));
        let observer = {
            let session = session.clone();
            let bridge = harness.bridge.clone();
            let stop = stop_observer.clone();
            let violation = violation.clone();
            std::thread::spawn(move || {
                let mut bad_since: Option<Instant> = None;
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let state = session.state();
                    let must_be_silent =
                        state.status == PlaybackStatus::Opening || state.open_error.is_some();
                    if must_be_silent && bridge.is_audible() {
                        let since = *bad_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_millis(50) {
                            *violation.lock().unwrap() = Some(format!(
                                "audible while opening/error for {:?}: state={state:?}",
                                since.elapsed()
                            ));
                            break;
                        }
                    } else {
                        bad_since = None;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        std::thread::scope(|scope| {
            for thread_index in 0..3usize {
                let session = session.clone();
                let last_pause = last_pause_request.clone();
                let log = op_log.clone();
                let bridge = harness.bridge.clone();
                let item_for = &item_for;
                scope.spawn(move || {
                    let mut rng = seed_base.wrapping_add(thread_index as u64 * 0x9e37_79b9);
                    let mut next = || {
                        rng = rng
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        rng >> 16
                    };
                    for step in 0..700u32 {
                        let op = next() % 17;
                        let labels = [
                            "open_queue",
                            "next",
                            "previous",
                            "jump",
                            "replace",
                            "move",
                            "pause",
                            "play",
                            "stop",
                            "mode",
                            "video",
                            "sleep",
                            "open_one",
                            "foreground",
                            "disconnect",
                            "remove_current",
                            "late_old",
                        ];
                        log.lock().unwrap().push(format!(
                            "seed {seed_base:x} t{thread_index} step {step} op {}",
                            labels[op as usize]
                        ));
                        match op {
                            0 => {
                                let len = 1 + (next() % 6) as usize;
                                let mut chosen: Vec<usize> = (0..6).collect();
                                for i in (1..chosen.len()).rev() {
                                    let j = (next() as usize) % (i + 1);
                                    chosen.swap(i, j);
                                }
                                chosen.truncate(len);
                                let list: Vec<QueueItem> =
                                    chosen.iter().map(|i| item_for(*i)).collect();
                                let start = (next() as usize) % list.len();
                                let _ = session.open_queue(list, start, StartAt::Beginning, false);
                            }
                            1 => {
                                let _ = session.next();
                            }
                            2 => {
                                let _ = session.previous();
                            }
                            3 => {
                                let index = (next() % 6) as usize;
                                let _ = session.jump(format!("k{index}"));
                            }
                            4 => {
                                let len = 1 + (next() % 6) as usize;
                                let mut chosen: Vec<usize> = (0..6).collect();
                                for i in (1..chosen.len()).rev() {
                                    let j = (next() as usize) % (i + 1);
                                    chosen.swap(i, j);
                                }
                                chosen.truncate(len);
                                let list: Vec<QueueItem> =
                                    chosen.iter().map(|i| item_for(*i)).collect();
                                let _ = session.replace_queue(list);
                            }
                            5 => {
                                let index = (next() % 6) as usize;
                                let position = (next() % 6) as usize;
                                let _ = session.move_item(format!("k{index}"), position);
                            }
                            6 => {
                                *last_pause.lock().unwrap() = Some(true);
                                let _ = session.pause();
                            }
                            7 => {
                                *last_pause.lock().unwrap() = Some(false);
                                let _ = session.play();
                            }
                            8 => {
                                *last_pause.lock().unwrap() = None;
                                let _ = session.stop();
                            }
                            9 => {
                                let mode = match next() % 4 {
                                    0 => QueueMode::Sequential,
                                    1 => QueueMode::RepeatOne,
                                    2 => QueueMode::RepeatAll,
                                    _ => QueueMode::Shuffle,
                                };
                                let _ = session.set_queue_mode(mode);
                            }
                            10 => {
                                let enabled = next() % 2 == 0;
                                let _ = session.set_video_enabled(enabled);
                            }
                            11 => {
                                let timer = if next() % 2 == 0 {
                                    SleepTimer::Off
                                } else {
                                    SleepTimer::Minutes(5)
                                };
                                let _ = session.set_sleep_timer(timer);
                            }
                            12 => {
                                let index = (next() % 6) as usize;
                                let _ = session.open_queue(
                                    vec![item_for(index)],
                                    0usize,
                                    StartAt::Beginning,
                                    false,
                                );
                            }
                            13 => {
                                if let Some(proxy) = session.test_proxy_arc() {
                                    let old_addr = proxy.addr();
                                    let _ = session.test_block_on(proxy.test_pause_listener());
                                    let occupied = std::net::TcpListener::bind(old_addr).ok();
                                    let _ = session.on_foreground();
                                    drop(occupied);
                                } else {
                                    let _ = session.on_foreground();
                                }
                            }
                            14 => {
                                let category = if next() % 2 == 0 {
                                    ErrorCategory::Unreachable
                                } else {
                                    ErrorCategory::SourceChanged
                                };
                                session.test_fail_current_health_with(category);
                            }
                            15 => {
                                let current =
                                    session.state().queue.and_then(|queue| queue.current_key);
                                if let Some(current) = current {
                                    let kept: Vec<QueueItem> = (0..6)
                                        .filter(|index| format!("k{index}") != current)
                                        .map(item_for)
                                        .collect();
                                    let _ = session.replace_queue(kept);
                                }
                            }
                            _ => {
                                if let Some(old_entry) = bridge.previous_started_entry_id() {
                                    let _ = session.on_event(PlayerEvent::StartFile {
                                        entry_id: old_entry,
                                    });
                                    let _ = session.on_event(PlayerEvent::FileLoaded);
                                }
                            }
                        }
                        let _ = bridge.is_audible();
                    }
                });
            }
        });
        // Final recovery: disable random failures and let queues/events settle.
        allow_fail.store(false, Ordering::SeqCst);
        session.set_sleep_timer(SleepTimer::Off).unwrap();
        let mut quiet = wait_thread_quiet(&session, Duration::from_secs(2));
        if quiet.open_error.is_some() || quiet.status == PlaybackStatus::Error {
            let _ = session.retry();
            quiet = wait_thread_quiet(&session, Duration::from_secs(2));
        }
        if quiet
            .queue
            .as_ref()
            .and_then(|q| q.current_key.as_ref())
            .is_none()
        {
            let list: Vec<QueueItem> = (0..3).map(item_for).collect();
            let _ = session.open_queue(list, 0usize, StartAt::Beginning, false);
            quiet = wait_thread_quiet(&session, Duration::from_secs(2));
        }
        if quiet.open_error.is_some() || quiet.status == PlaybackStatus::Error {
            let _ = session.retry();
        }
        let _ = session.play();
        let settle_check = || {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && !state.paused
                && state.open_error.is_none()
                && state
                    .queue
                    .as_ref()
                    .and_then(|q| q.current_key.clone())
                    .is_some_and(|key| bridge.current_key().as_deref() == Some(key.as_str()))
        };
        let mut settled = wait_until(Duration::from_secs(2), settle_check);
        if !settled {
            let list: Vec<QueueItem> = (0..3).map(item_for).collect();
            let _ = session.open_queue(list, 0usize, StartAt::Beginning, false);
            let _ = session.play();
            settled = wait_until(Duration::from_secs(3), settle_check);
        }
        stop_observer.store(true, Ordering::SeqCst);
        observer.join().unwrap();
        if !settled {
            let log = op_log.lock().unwrap();
            let tail: Vec<String> = log.iter().rev().take(30).cloned().collect();
            panic!(
                "seed {seed_base:x} did not settle to playing matching queue current: state={:?}\nlast {} ops: {:#?}",
                session.state(),
                tail.len(),
                tail
            );
        }
        if let Some(message) = violation.lock().unwrap().take() {
            let log = op_log.lock().unwrap();
            let tail: Vec<String> = log.iter().rev().take(30).cloned().collect();
            panic!(
                "seed {seed_base:x} violated silence invariant: {message}\nlast {} ops: {:#?}",
                tail.len(),
                tail
            );
        }
        // Listeners run on their own thread; let it catch up.
        session.test_settle();
        let final_state = session.state();
        let last_listener = listener.states.lock().unwrap().last().cloned();
        let last_listener = match last_listener {
            Some(state) => state,
            None => panic!("seed {seed_base:x}: no listener state received"),
        };
        if !state_matches_listener(&final_state, &last_listener) {
            let log = op_log.lock().unwrap();
            let tail: Vec<String> = log.iter().rev().take(30).cloned().collect();
            panic!(
                "seed {seed_base:x}: state() and last listener state differ:\nstate={:?}\nlistener={:?}\nlast ops={:#?}",
                final_state, last_listener, tail
            );
        }
        // Every saved progress sample belongs to that file's position range.
        for sample in store.saves() {
            let index = (sample.file_id as usize).saturating_sub(1);
            let base_ms = index as u64 * 1000 * 1000;
            let max_ms = base_ms + 350 * 1000;
            let at_start = sample.position_ms == 0 && !sample.completed;
            if !at_start && (sample.position_ms < base_ms || sample.position_ms > max_ms) {
                let log = op_log.lock().unwrap();
                let tail: Vec<String> = log.iter().rev().take(30).cloned().collect();
                panic!(
                    "seed {seed_base:x}: progress sample attributed to wrong file: index={index} sample={sample:?} (range {base_ms}..={max_ms})\nlast ops: {:#?}",
                    tail
                );
            }
        }
        let start = Instant::now();
        session.close().unwrap();
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "seed {seed_base:x}: close took {:?}",
            start.elapsed()
        );
        harness.bridge.stop.store(true, Ordering::SeqCst);
        if let Some(pump) = harness.pump.take() {
            let _ = pump.join();
        }
        #[cfg(unix)]
        assert!(
            wait_until(Duration::from_secs(2), || {
                (0..6)
                    .map(|i| open_fd_count_for_path(&harness.dir.path().join(format!("k{i}.mkv"))))
                    .sum::<usize>()
                    == fd_before
            }),
            "seed {seed_base:x}: descriptors were not released after close"
        );
        let _ = fd_before;
        eprintln!(
            "concurrency seed {seed_base:x} finished in {:?}",
            seed_started.elapsed()
        );
        drop(harness);
    }
    let elapsed = test_started.elapsed();
    eprintln!("all five concurrency seeds finished in {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(60),
        "concurrency test took {elapsed:?}"
    );
}
