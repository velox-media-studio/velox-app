use super::support::*;
use super::*;

struct ActionListener {
    slot: Mutex<Option<Arc<PlayerSession>>>,
    action: &'static str,
    fired: AtomicBool,
    tx: Mutex<Option<mpsc::Sender<Result<(), String>>>>,
}

impl PlayerListener for ActionListener {
    fn on_state_changed(&self, state: &PlayerState) {
        if !matches!(state.connection, ConnectionState::Lost { .. }) {
            return;
        }
        if self.fired.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(session) = self.slot.lock().unwrap().clone() else {
            return;
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match self.action {
            "stop" => session.stop().map_err(|e| e.to_string()),
            "retry" => session.retry().map_err(|e| e.to_string()),
            "close" => session.close().map_err(|e| e.to_string()),
            _ => unreachable!(),
        }))
        .unwrap_or_else(|_| Err("panic".into()));
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(result);
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

fn run_health_callback_action(action: &'static str) {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let (tx, rx) = mpsc::channel();
    let listener = Arc::new(ActionListener {
        slot: Mutex::new(None),
        action,
        fired: AtomicBool::new(false),
        tx: Mutex::new(Some(tx)),
    });
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    *listener.slot.lock().unwrap() = Some(session.clone());
    let source = Arc::new(FakeSource::new(vec![b'q'; 4096]));
    source.fail_always(FailKind::Unauthorized);
    session
        .open_source(source, "remote.mkv", open_request_id(60))
        .unwrap();
    session.test_settle();
    let id = session
        .state()
        .current_url
        .as_deref()
        .map(|_| 1i64)
        .unwrap_or(1);
    session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(20.0))
        .unwrap();
    let url = session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || {
        let _ = proxy_http_get(&url, Some("bytes=0-4095"));
    });
    let result = rx.recv_timeout(Duration::from_secs(3));
    let _ = fetch.join();
    assert!(
        matches!(result, Ok(Ok(()))),
        "listener calling {action} failed: {result:?}"
    );
}

pub(super) struct HungServer {
    pub(super) addr: std::net::SocketAddr,
    pub(super) accepted: Arc<AtomicBool>,
    /// Set once a client hangs up.
    pub(super) dropped: Arc<AtomicBool>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) thread: Option<std::thread::JoinHandle<()>>,
}

impl HungServer {
    pub(super) fn start() -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let accepted_thread = accepted.clone();
        let dropped = Arc::new(AtomicBool::new(false));
        let dropped_thread = dropped.clone();
        let stop_thread = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut streams = Vec::new();
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(true);
                        accepted_thread.store(true, Ordering::SeqCst);
                        streams.push(stream);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        let mut buffer = [0u8; 512];
                        for stream in &mut streams {
                            match std::io::Read::read(stream, &mut buffer) {
                                Ok(0) => dropped_thread.store(true, Ordering::SeqCst),
                                Err(error) if error.kind() != std::io::ErrorKind::WouldBlock => {
                                    dropped_thread.store(true, Ordering::SeqCst)
                                }
                                _ => {}
                            }
                        }
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            drop(streams);
        });
        Self {
            addr,
            accepted,
            dropped,
            stop,
            thread: Some(thread),
        }
    }
    pub(super) fn wait_accepted(&self) -> bool {
        wait_until(Duration::from_secs(2), || {
            self.accepted.load(Ordering::SeqCst)
        })
    }

    pub(super) fn wait_dropped(&self) -> bool {
        wait_until(Duration::from_secs(2), || {
            self.dropped.load(Ordering::SeqCst)
        })
    }
}

impl Drop for HungServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn assert_open_url_is_cancelled_by(server: &HungServer, action: &'static str) {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.connect(&session);
    let url = format!("http://{}/movie.mp4", server.addr);
    let opener_session = session.clone();
    let opener = std::thread::spawn(move || opener_session.open_url(&url, open_request_id(61)));
    assert!(server.wait_accepted(), "probe never connected");
    let (tx, rx) = mpsc::channel();
    let actor_session = session.clone();
    let dir_path = dir.path().join("local.mkv");
    let actor = std::thread::spawn(move || {
        let started = Instant::now();
        let result = match action {
            "stop" => actor_session.stop(),
            "close" => actor_session.close(),
            "local" => actor_session
                .open_local(&dir_path, open_request_id(62))
                .map(|_| ()),
            _ => unreachable!(),
        };
        let _ = tx.send((started.elapsed(), result));
    });
    let outcome = rx.recv_timeout(Duration::from_secs(5));
    let (elapsed, result) = match outcome {
        Ok(value) => value,
        Err(_) => {
            // Unblock the pre-fix probe so the test can fail quickly instead
            // of waiting for the HTTP timeout.
            server.stop.store(true, Ordering::SeqCst);
            rx.recv_timeout(Duration::from_secs(3))
                .expect("action did not finish")
        }
    };
    let open_result = opener.join().unwrap();
    actor.join().unwrap();
    let _ = result;
    assert!(
        elapsed < Duration::from_secs(5),
        "{action} took {elapsed:?} while open_url probe was pending"
    );
    // Opens are asynchronous, so the call itself succeeded. What has to stop is
    // the request behind it.
    assert!(open_result.is_ok(), "{open_result:?}");
    assert!(server.wait_dropped(), "{action} left the probe connected");
}

#[test]
fn local_path_is_passed_directly_without_proxy() {
    let env = test_env();
    let path = env.dir.path().join("movie with spaces.mkv");
    let request = OpenRequest {
        file_id: Some(1),
        title: None,
        start_at: StartAt::Beginning,
        paused: false,
    };
    env.session.open_local(&path, request).unwrap();
    env.session.test_settle();
    let load = env.bridge.last_load();
    assert_eq!(load[0], "loadfile");
    assert_eq!(load[1], path.to_string_lossy());
    assert_eq!(load[2], "replace");
    assert_eq!(load[4], "video-crop=,hr-seek-demuxer-offset=0,pause=no");
    assert!(!load[4].contains("start="));
    assert!(env.session.test_proxy_arc().is_none());
    assert_eq!(
        env.session.state().current_url,
        Some(path.to_string_lossy().into_owned())
    );

    let relative = PathBuf::from("relative.mkv");
    let err = env
        .session
        .open_local(relative, OpenRequest::default())
        .unwrap_err();
    assert!(matches!(
        err,
        SessionError::InvalidArgument { field: "path", .. }
    ));
}

#[cfg(unix)]
#[test]
fn fd_loads_use_fresh_duplicates_and_close_without_leak() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let media = env.dir.path().join("descriptor.mkv");
    fs::write(&media, b"descriptor-media").unwrap();
    let baseline = fd_count_for_path(&media);
    let file = File::open(&media).unwrap();
    let raw_fd = file.into_raw_fd();
    env.session
        .open_fd(
            raw_fd,
            OpenRequest {
                file_id: Some(3),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    let first = env.bridge.last_load();
    let first_url = first[1].clone();
    assert!(first_url.starts_with("fd://"));

    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_settle();
    set_duration(&env, 10.0);
    set_time_pos(&env, 3.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_eq!(env.session.state().position_ms, 3_000);
    env.session.retry().unwrap();
    env.session.test_settle();
    let second = env.bridge.last_load();
    let second_url = second[1].clone();
    assert!(second_url.starts_with("fd://"));
    assert!(second[4].contains("start=3.000"));

    assert_eq!(baseline, 0);
    let second_entry = env.bridge.last_entry_id();
    env.session.stop().unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: second_entry,
            reason: EndFileReason::Stop,
            error_code: 0,
        })
        .unwrap();
    env.session.test_settle();
    let after = fd_count_for_path(&media);
    assert_eq!(
        after, 0,
        "descriptor leaked: baseline={baseline}, after={after}"
    );
    env.session.close().unwrap();
    assert_eq!(fd_count_for_path(&media), 0);
}

#[test]
fn registry_single_token_across_switch_stop_close_and_drop() {
    let env = test_env();
    for index in 0..3 {
        let source = Arc::new(FakeSource::new(vec![b'x'; 1024]));
        env.session
            .open_source(source, format!("file{index}.mkv"), OpenRequest::default())
            .unwrap();
        env.session.test_settle();
        assert_eq!(env.session.test_proxy_count(), 1);
        assert!(env.session.test_token().is_some());
    }
    let old_token = env.session.test_token().unwrap();
    let proxy = env.session.test_proxy_arc().unwrap();
    assert!(proxy.url_for(&old_token).is_some());
    env.session.stop().unwrap();
    env.session.test_settle();
    assert_eq!(env.session.test_proxy_count(), 0);
    assert!(env.session.test_token().is_none());

    let source = Arc::new(FakeSource::new(vec![b'y'; 1024]));
    env.session
        .open_source(source.clone(), "again.mkv", OpenRequest::default())
        .unwrap();
    env.session.test_settle();
    assert_eq!(env.session.test_proxy_count(), 1);
    env.session.close().unwrap();
    assert_eq!(env.session.test_proxy_count(), 0);

    let dir = TempDir::new();
    let drop_bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    let drop_session =
        PlayerSession::with_options(drop_bridge.clone(), Arc::new(NoopListener), options).unwrap();
    drop_bridge.connect(&drop_session);
    drop_session
        .open_source(
            Arc::new(FakeSource::new(vec![b'z'; 512])),
            "drop.mkv",
            OpenRequest::default(),
        )
        .unwrap();
    drop_session.test_settle();
    let drop_proxy = drop_session.test_proxy_arc().unwrap();
    assert_eq!(drop_proxy.registration_count(), 1);
    drop(drop_session);
    // Closing on drop runs on a thread of its own.
    assert!(wait_until(Duration::from_secs(2), || {
        drop_proxy.registration_count() == 0
    }));
}

#[test]
fn start_positions_beginning_position_resume_and_paused() {
    let env = test_env();
    env.store.seed(77, 34_567);

    open_local_ready(
        &env,
        "a.mkv",
        OpenRequest {
            file_id: Some(7),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let beginning = env.bridge.last_load();
    assert_eq!(
        beginning[4],
        "video-crop=,hr-seek-demuxer-offset=0,pause=no"
    );
    assert!(!beginning[4].contains("start="));

    open_local_ready(
        &env,
        "b.mkv",
        OpenRequest {
            file_id: Some(8),
            title: None,
            start_at: StartAt::Position(12_345),
            paused: true,
        },
    );
    let position = env.bridge.last_load();
    assert!(position[4].contains("start=12.345"));
    assert!(position[4].contains("pause=yes"));

    // Loading state preserves the paused request flag too.
    env.session
        .open_local(
            env.dir.path().join("c.mkv"),
            OpenRequest {
                file_id: Some(9),
                title: None,
                start_at: StartAt::Position(2_000),
                paused: true,
            },
        )
        .unwrap();
    assert!(env.session.state().paused);
    open_local_ready(
        &env,
        "d.mkv",
        OpenRequest {
            file_id: Some(77),
            title: None,
            start_at: StartAt::Resume,
            paused: false,
        },
    );
    let resumed = env.bridge.last_load();
    assert!(resumed[4].contains("start=34.567"));
    assert!(resumed[4].contains("video-crop=,hr-seek-demuxer-offset=0,pause=no"));
}

#[test]
fn source_disconnect_premature_end_is_error_and_preserves_position() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    source.fail_always(FailKind::Unreachable);
    let source_arc: Arc<dyn MediaSource> = source.clone();
    let entry = open_source_ready(
        &env,
        source_arc,
        "remote.mkv",
        OpenRequest {
            file_id: Some(10),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 200.0);
    set_time_pos(&env, 80.0);
    set_buffered(&env, 90.0);
    let url = env.session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || proxy_http_get(&url, Some("bytes=0-4095")));
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Reconnecting { attempts, .. } if attempts >= 1
    )));
    match env.session.state().connection {
        ConnectionState::Reconnecting {
            buffered_left_ms, ..
        } => assert_eq!(buffered_left_ms, Some(10_000)),
        other => panic!("unexpected connection {other:?}"),
    }
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 80_000);
    assert_eq!(
        state.error.as_ref().map(|error| error.kind),
        Some(velox_player::PlayerErrorKind::SourceUnavailable)
    );
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let saved = env.store.saves().last().cloned().unwrap();
    assert_eq!(saved.file_id, 10);
    assert_eq!(saved.position_ms, 80_000);
    assert!(!saved.completed, "disconnect must not be marked completed");
    env.session.close().unwrap();
    let _ = fetch.join();
}

#[test]
fn source_failed_health_also_turns_premature_end_into_error() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'b'; 4096]));
    source.fail_always(FailKind::Unauthorized);
    let entry = open_source_ready(
        &env,
        source,
        "remote.mkv",
        OpenRequest {
            file_id: Some(16),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 120.0);
    set_time_pos(&env, 30.0);
    let url = env.session.state().current_url.unwrap();
    let (head, _) = proxy_http_get(&url, Some("bytes=0-4095")).unwrap();
    assert!(head.starts_with("HTTP/1.1 403"), "head: {head}");
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Lost {
            category: ConnectionLostKind::Unauthorized,
            ..
        }
    )));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 30_000);
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert!(!env.store.saves().last().unwrap().completed);
}

#[test]
fn reconnection_recovery_buffered_left_and_network_change() {
    let env = test_env();
    let payload = vec![7u8; 4096];
    let source = Arc::new(FakeSource::new(payload.clone()));
    source.fail_sequence([FailKind::Unreachable]);
    let source_arc: Arc<dyn MediaSource> = source.clone();
    open_source_ready(
        &env,
        source_arc,
        "remote.mkv",
        OpenRequest {
            file_id: Some(30),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 20.0);
    set_buffered(&env, 58.0);
    let url = env.session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || proxy_http_get(&url, Some("bytes=0-4095")));
    assert!(wait_until(Duration::from_secs(2), || {
        match env.session.state().connection {
            ConnectionState::Reconnecting {
                attempts,
                buffered_left_ms,
            } => attempts >= 1 && buffered_left_ms == Some(38_000),
            _ => false,
        }
    }));
    let loads_before = env.bridge.load_count();
    env.session.retry().unwrap();
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "retry while mpv is still playing must not reload"
    );
    let started = Instant::now();
    env.session.on_network_changed();
    let (head, body) = fetch.join().unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(head.starts_with("HTTP/1.1 206"), "head: {head}");
    assert_eq!(body, payload);
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().connection == ConnectionState::Ok
    }));
    assert!(source.calls() >= 2);
}

#[test]
fn complete_failure_and_retry_reload_from_preserved_position() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![9u8; 4096]));
    source.fail_always(FailKind::Unauthorized);
    let entry = open_source_ready(
        &env,
        source.clone(),
        "remote.mkv",
        OpenRequest {
            file_id: Some(31),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 25.0);
    env.session.pause().unwrap();
    let url = env.session.state().current_url.clone().unwrap();
    let (head, _) = proxy_http_get(&url, Some("bytes=0-4095")).unwrap();
    assert!(head.starts_with("HTTP/1.1 403"), "head: {head}");
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Lost {
            category: ConnectionLostKind::Unauthorized,
            ..
        }
    )));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_eq!(env.session.state().status, PlaybackStatus::Error);
    assert_eq!(env.session.state().position_ms, 25_000);
    source.set_healthy();
    let loads_before = env.bridge.load_count();
    env.session.retry().unwrap();
    env.session.test_settle();
    assert_eq!(env.bridge.load_count(), loads_before + 1);
    let load = env.bridge.last_load();
    assert_ne!(load[1], url, "retry opens the source again");
    assert!(load[4].contains("start=25.000"));
    assert!(load[4].contains("pause=yes"), "paused state is preserved");
    let loading = env.session.state();
    assert_eq!(loading.status, PlaybackStatus::Loading);
    assert_eq!(loading.position_ms, 25_000);
    assert!(loading.paused);
}

#[test]
fn foreground_rebind_reloads_same_token_position_and_paused_state() {
    let env = test_env();
    open_source_ready(
        &env,
        Arc::new(FakeSource::new(vec![3u8; 2048])),
        "remote.mkv",
        OpenRequest {
            file_id: Some(40),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let loads_before = env.bridge.load_count();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "unchanged proxy address must not reload"
    );

    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    let token = env.session.test_token().unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 12.0);
    env.session.pause().unwrap();
    let old_url = env.session.state().current_url.unwrap();
    let old_port = old_url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    drop(occupied);
    assert_ne!(proxy.addr(), old_addr);
    assert_eq!(env.bridge.load_count(), loads_before + 1);
    let load = env.bridge.last_load();
    let new_url = &load[1];
    assert!(new_url.contains(&token), "same token must be kept");
    assert!(new_url.contains(&format!("/stream/{token}/")));
    let new_host = new_url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    assert_ne!(new_host, old_port);
    assert!(load[4].contains("start=12.000"));
    assert!(load[4].contains("pause=yes"));
    let state = env.session.state();
    assert_eq!(state.current_url.as_deref(), Some(new_url.as_str()));
    assert_eq!(state.position_ms, 12_000);
    assert!(state.paused);

    // Local playback is a no-op for foreground handling.
    let local_dir = TempDir::new();
    let local = test_env_with(|options| {
        options.cache_dir = local_dir.path().join("cache");
    });
    open_local_ready(
        &local,
        "local.mkv",
        OpenRequest {
            file_id: Some(41),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let local_loads = local.bridge.load_count();
    local.session.on_foreground().unwrap();
    assert_eq!(local.bridge.load_count(), local_loads);
}

#[test]
fn callback_listener_can_call_pause_without_deadlock() {
    struct PauseListener {
        session: Mutex<Option<Arc<PlayerSession>>>,
        fired: AtomicBool,
        done: Mutex<Option<mpsc::Sender<()>>>,
    }
    impl PlayerListener for PauseListener {
        fn on_state_changed(&self, _state: &PlayerState) {
            if !self.fired.swap(true, Ordering::SeqCst) {
                if let Some(session) = self.session.lock().unwrap().clone() {
                    let _ = session.pause();
                    if let Some(tx) = self.done.lock().unwrap().clone() {
                        let _ = tx.send(());
                    }
                }
            }
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }
    let dir = TempDir::new();
    let (tx, rx) = mpsc::channel();
    let listener = Arc::new(PauseListener {
        session: Mutex::new(None),
        fired: AtomicBool::new(false),
        done: Mutex::new(Some(tx)),
    });
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    *listener.session.lock().unwrap() = Some(session.clone());
    let path = dir.path().join("film.mkv");
    let worker_session = session.clone();
    let worker = std::thread::spawn(move || {
        worker_session
            .open_local(path, OpenRequest::default())
            .unwrap();
    });
    rx.recv_timeout(Duration::from_secs(2))
        .expect("listener deadlocked while calling pause()");
    worker.join().unwrap();
    assert!(listener.fired.load(Ordering::SeqCst));
}

#[test]
fn rapid_twenty_opens_leave_single_registration() {
    let env = test_env();
    for index in 0..20 {
        env.session
            .open_source(
                Arc::new(FakeSource::new(vec![index as u8; 512])),
                format!("clip-{index}.mkv"),
                OpenRequest {
                    file_id: Some(index + 1),
                    title: None,
                    start_at: StartAt::Beginning,
                    paused: false,
                },
            )
            .unwrap();
        env.session.test_settle();
        assert_eq!(env.session.test_proxy_count(), 1);
    }
    assert_eq!(env.bridge.load_count(), 20);
    assert_eq!(env.session.test_proxy_count(), 1);
    let token = env.session.test_token().unwrap();
    let url = env
        .session
        .test_proxy_arc()
        .unwrap()
        .url_for(&token)
        .unwrap();
    assert!(url.contains("clip-19.mkv"), "url: {url}");
    assert_eq!(
        env.session.state().current_url.as_deref(),
        Some(url.as_str())
    );
}

#[test]
fn concurrent_open_and_stop_two_hundred_times_do_not_deadlock() {
    let env = test_env();
    let deadline = Instant::now() + Duration::from_secs(10);
    let open_session = env.session.clone();
    let stop_session = env.session.clone();
    let opener = std::thread::spawn(move || {
        for index in 0..200 {
            open_session
                .open_source(
                    Arc::new(FakeSource::new(vec![0u8; 128])),
                    format!("concurrent-{index}.mkv"),
                    OpenRequest {
                        file_id: Some(index),
                        title: None,
                        start_at: StartAt::Beginning,
                        paused: false,
                    },
                )
                .unwrap();
        }
    });
    let stopper = std::thread::spawn(move || {
        for _ in 0..200 {
            let _ = stop_session.stop();
        }
    });
    while !opener.is_finished() || !stopper.is_finished() {
        assert!(Instant::now() < deadline, "concurrent open/stop hung");
        std::thread::sleep(Duration::from_millis(5));
    }
    opener.join().unwrap();
    stopper.join().unwrap();
    // Opens and stops return before their resources are released.
    env.session.test_settle();
    assert!(env.session.test_proxy_count() <= 1);
    env.session.stop().unwrap();
    env.session.test_settle();
    assert_eq!(env.session.test_proxy_count(), 0);
}

#[test]
fn public_helpers_smoke() {
    let store = InMemoryProgressStore::new();
    store
        .save(&ProgressSample {
            file_id: 1,
            position_ms: 123,
            duration_ms: None,
            completed: false,
            urgent: false,
        })
        .unwrap();
    assert_eq!(store.resume_position(1), Some(123));
    let _ = prepare_subtitle_bytes(b"abc", "srt", &std::env::temp_dir(), 1024);
}

#[cfg(unix)]
#[test]
fn non_regular_fd_is_rejected_with_clear_error() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let raw = stream.into_raw_fd();
    let error = env
        .session
        .open_fd(raw, OpenRequest::default())
        .unwrap_err();
    match error {
        SessionError::InvalidArgument { field, reason } => {
            assert_eq!(field, "fd");
            assert!(reason.contains("regular file"), "reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn open_url_uses_http_media_source_and_shared_proxy() {
    use std::sync::atomic::AtomicBool;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let server = std::thread::spawn(move || {
        let data = b"0123456789";
        while !stop_thread.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut request = Vec::new();
            let mut buf = [0u8; 512];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&request);
            let mut start = 0usize;
            let mut end = data.len() - 1;
            for line in text.lines() {
                if let Some(rest) = line
                    .strip_prefix("range:")
                    .or_else(|| line.strip_prefix("Range:"))
                {
                    if let Some(spec) = rest.trim().strip_prefix("bytes=") {
                        if let Some((s, e)) = spec.split_once('-') {
                            start = s.parse().unwrap_or(0).min(data.len() - 1);
                            end = e
                                .parse::<usize>()
                                .unwrap_or(data.len() - 1)
                                .min(data.len() - 1);
                        }
                    }
                }
            }
            let body = &data[start..=end];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                data.len(),
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let env = test_env();
    let url = format!("http://{addr}/movie.mp4");
    env.session
        .open_url(
            &url,
            OpenRequest {
                file_id: Some(80),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    let proxy_url = env.session.state().current_url.unwrap();
    assert!(proxy_url.starts_with("http://127.0.0.1:"));
    assert!(proxy_url.contains("/stream/"));
    assert!(proxy_url.contains("/movie.mp4"));
    let (head, body) = proxy_http_get(&proxy_url, Some("bytes=0-4")).unwrap();
    assert!(head.starts_with("HTTP/1.1 206"), "head: {head}");
    assert_eq!(body, b"01234");
    assert_eq!(env.bridge.last_load()[1], proxy_url);
    let invalid = env
        .session
        .open_url("ftp://example.invalid/movie.mp4", OpenRequest::default())
        .unwrap_err();
    env.session.test_settle();
    assert!(matches!(invalid, SessionError::Protocol(_)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    env.session.close().unwrap();
}

#[test]
fn mock_bridge_can_deliver_load_events_before_load_returns() {
    let env = test_env();
    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    env.bridge.set_load_hook(move |entry| {
        let session = slot_for_hook.lock().unwrap().clone().unwrap();
        std::thread::spawn(move || {
            session
                .on_event(PlayerEvent::StartFile { entry_id: entry })
                .unwrap();
            session.on_event(PlayerEvent::FileLoaded).unwrap();
            session.on_event(PlayerEvent::Seek).unwrap();
            session.on_event(PlayerEvent::PlaybackRestart).unwrap();
        })
        .join()
        .unwrap();
    });
    env.session
        .open_local(env.dir.path().join("early.mkv"), open_request_id(7))
        .unwrap();
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Playing);
    set_duration(&env, 100.0);
    set_time_pos(&env, 12.0);
    env.session.stop().unwrap();
    env.session.test_settle();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 7 && sample.position_ms == 12_000)
    }));
}

#[test]
fn stale_file_loaded_during_next_open_is_not_attributed_to_new_file() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    fs::write(env.dir.path().join("B.en.srt"), "hello").unwrap();
    env.session
        .open_local(&video_a, open_request_id(70))
        .unwrap();
    env.session.test_settle();
    let entry_a = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    // Deliver A's late FILE_LOADED while B is setting its title, before B's
    // load starts.
    let weak = Arc::downgrade(&env.session);
    let fired = Arc::new(AtomicBool::new(false));
    let fired_hook = fired.clone();
    env.bridge.set_string_property_hook(move |name, value| {
        if name == "force-media-title" && value == "B" && !fired_hook.swap(true, Ordering::SeqCst) {
            if let Some(session) = weak.upgrade() {
                let _ = session.on_event(PlayerEvent::FileLoaded);
            }
        }
    });
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(71),
                title: Some("B".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    assert!(fired.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "B's subtitles were added before B's FILE_LOADED: {:?}",
        sub_adds(&env.bridge)
    );
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1, "B's subtitle was not added: {adds:?}");
    assert!(adds[0][1].ends_with("B.en.srt"));
    env.bridge.clear_string_property_hook();
    env.session.close().unwrap();
}

#[test]
fn stale_health_update_is_discarded_for_new_file() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(74));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let health_thread_id = Arc::new(Mutex::new(None));
    let health_thread_id_hook = health_thread_id.clone();
    env.session
        .set_test_health_before_connection_hook(Some(Arc::new(move || {
            let target = *health_thread_id_hook.lock().unwrap();
            if target == Some(std::thread::current().id()) {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            }
        })));
    let health_session = env.session.clone();
    let health_thread_id_spawn = health_thread_id.clone();
    let health_thread = std::thread::spawn(move || {
        *health_thread_id_spawn.lock().unwrap() = Some(std::thread::current().id());
        health_session.test_fail_current_health();
    });
    assert!(entered_rx.recv_timeout(Duration::from_secs(30)).is_ok());
    let local = env.dir.path().join("local.mkv");
    env.session.open_local(&local, open_request_id(75)).unwrap();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let _ = release_tx.send(());
    health_thread.join().unwrap();
    assert_eq!(
        env.session.state().connection,
        ConnectionState::Ok,
        "old remote health overwrote the new local file connection"
    );
    env.session.close().unwrap();
}

#[test]
fn health_lost_sampling_rechecks_generation() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(50));
    set_duration(&env, 200.0);
    set_time_pos(&env, 80.0);
    env.store.saves.lock().unwrap().clear();
    let (fired_tx, fired_rx) = mpsc::channel();
    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    let bridge_for_hook = env.bridge.clone();
    let new_path = env.dir.path().join("new.mkv");
    env.session
        .set_test_health_before_connection_hook(Some(Arc::new(move || {
            let _ = fired_tx.send(());
            let session = slot_for_hook.lock().unwrap().clone().unwrap();
            session.open_local(&new_path, open_request_id(51)).ok();
            session.test_settle();
            let id = bridge_for_hook.last_entry_id();
            let _ = session.on_event(PlayerEvent::StartFile { entry_id: id });
            let _ = session.on_event(PlayerEvent::FileLoaded);
        })));
    env.session.test_settle();
    env.session.test_fail_current_health();
    assert!(
        fired_rx.recv_timeout(Duration::from_secs(30)).is_ok(),
        "health failure sampling hook did not run"
    );
    std::thread::sleep(Duration::from_millis(100));
    let saves = env.store.saves();
    assert!(
        !saves.iter().any(|sample| sample.file_id == 51),
        "stale health update wrote progress for the new file: {saves:?}"
    );
    assert!(
        saves
            .iter()
            .any(|sample| sample.file_id == 50 && sample.position_ms == 80_000),
        "old file progress should have been saved on switch: {saves:?}"
    );
}

#[test]
fn open_does_not_overwrite_health_received_after_subscribe() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'x'; 2048]));
    source.fail_always(FailKind::Unauthorized);
    // Fail the source for real before the open has handed over its registration.
    env.session
        .set_test_open_after_subscribe_hook(Some(Arc::new(|url| {
            let _ = proxy_http_get(url, Some("bytes=0-4095"));
        })));
    env.session
        .open_source(source, "remote.mkv", open_request_id(52))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || matches!(
            env.session.state().connection,
            ConnectionState::Lost { .. }
        )),
        "open overwrote the health update with Ok: {:?}",
        env.session.state().connection
    );
}

#[test]
fn health_listener_can_call_stop() {
    run_health_callback_action("stop");
}

#[test]
fn health_listener_can_call_retry() {
    run_health_callback_action("retry");
}

#[test]
fn health_listener_can_call_close() {
    run_health_callback_action("close");
}

#[test]
fn open_url_begin_probe_after_close_is_cancelled() {
    let env = test_env();
    let weak = Arc::downgrade(&env.session);
    let fired = Arc::new(AtomicBool::new(false));
    let fired_hook = fired.clone();
    env.session
        .set_test_open_before_probe_hook(Some(Arc::new(move || {
            if !fired_hook.swap(true, Ordering::SeqCst) {
                if let Some(session) = weak.upgrade() {
                    let _ = session.close();
                }
            }
        })));
    let error = env
        .session
        .open_url("http://127.0.0.1:1/video.mkv", open_request_id(111))
        .unwrap_err();
    assert!(fired.load(Ordering::SeqCst));
    assert!(
        matches!(error, SessionError::Cancelled),
        "begin_probe after close returned {error:?}"
    );
}

#[test]
fn open_url_probe_can_be_cancelled_by_stop_close_and_local_open() {
    for action in ["stop", "close", "local"] {
        let server = HungServer::start();
        assert_open_url_is_cancelled_by(&server, action);
        // Dropping HungServer unblocks any late probe connection.
    }
}

#[test]
fn force_media_title_is_set_before_loadfile() {
    let env = test_env();
    let path = env.dir.path().join("titled.mkv");
    env.session
        .open_local(
            &path,
            OpenRequest {
                file_id: Some(80),
                title: Some("My Film".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    let log = env.bridge.log_entries();
    let title_pos = log
        .iter()
        .position(|entry| entry == "prop_str:force-media-title=My Film")
        .expect("title set");
    let load_pos = log
        .iter()
        .position(|entry| entry.starts_with("loadfile:"))
        .expect("loadfile");
    assert!(title_pos < load_pos, "log: {log:?}");
    assert_eq!(
        env.bridge
            .string_props
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "force-media-title")
            .count(),
        1
    );
}

#[test]
fn a_player_without_metal_draws_with_moltenvk() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    *bridge.refused_option.lock().unwrap() = Some("metal".into());
    let mut config = PlayerConfig::for_platform(velox_player::PlayerPlatform::Ios);
    config.prefer_metal = true;
    let options = SessionOptions::new(config.clone(), dir.path().join("cache"));
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();

    let sent = |name: &str| {
        let prefix = format!("option:{name}=");
        bridge
            .log_entries()
            .into_iter()
            .filter_map(|entry| entry.strip_prefix(&prefix).map(String::from))
            .collect::<Vec<_>>()
    };
    assert_eq!(sent("gpu-api"), ["auto", "vulkan"]);
    assert_eq!(sent("gpu-context"), ["metal,moltenvk", "moltenvk"]);

    // The choice is for the next player; this one is not switched.
    config.prefer_metal = false;
    session.update_config(config).unwrap();
    session.test_settle();
    assert!(!bridge
        .log_entries()
        .iter()
        .any(|entry| entry.starts_with("prop_str:gpu-")));
    session.close().unwrap();
}

#[test]
fn the_peak_is_measured_only_while_hdr_is_converted() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let config = PlayerConfig::for_platform(velox_player::PlayerPlatform::Ios);
    let options = SessionOptions::new(config.clone(), dir.path().join("cache"));
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let sent = || {
        session.test_settle();
        bridge
            .log_entries()
            .into_iter()
            .filter_map(|entry| {
                let (_, value) = entry.split_once(":hdr-compute-peak=")?;
                Some(value.to_string())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(sent(), ["no"]);

    let converted = velox_player::PictureSettings {
        hdr_passthrough: false,
        ..Default::default()
    };
    session.set_picture(converted).unwrap();
    assert_eq!(sent(), ["no", "yes"]);

    session.set_picture(Default::default()).unwrap();
    assert_eq!(sent(), ["no", "yes", "no"]);

    // A new config that allows measuring does not turn it on while passing through.
    let mut other = config;
    other.cache_secs += 1;
    other.hdr_compute_peak = true;
    session.update_config(other).unwrap();
    assert_eq!(sent(), ["no", "yes", "no"]);
    session.close().unwrap();
}

#[test]
fn the_state_says_what_the_picture_is_drawn_through() {
    let env = test_env();
    open_local_ready(&env, "video.mkv", OpenRequest::default());
    assert_eq!(env.session.state().gpu_context, None);
    notify_property(
        &env,
        "current-gpu-context",
        PropertyValue::Text("metal".into()),
    )
    .unwrap();
    env.session.test_settle();
    assert_eq!(env.session.state().gpu_context.as_deref(), Some("metal"));
}
