use super::fakes::*;
use super::session_tests::HungServer;
#[cfg(unix)]
use super::subtitle_tests::fd_points_to;
use super::support::*;
use super::*;

#[test]
fn async_open_shows_opening_state_and_is_cancelled_by_new_open() {
    let env = test_env();
    let old_path = env.dir.path().join("old.mkv");
    fs::write(&old_path, b"old").unwrap();
    let gated = Arc::new(GatedResolver::new(old_path, "old.mkv"));
    let opened = env.session.clone();
    let gated_thread = gated.clone();
    let opener = std::thread::spawn(move || {
        opened.open_with_resolver(
            gated_thread,
            OpenRequest {
                file_id: Some(201),
                title: Some("Old Title".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
    });
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Opening);
    assert_eq!(state.title.as_deref(), Some("Old Title"));
    assert_eq!(env.bridge.load_count(), 0);
    // Pause and stop do not block on resolution.
    assert!(wait_until(Duration::from_secs(30), || {
        env.session.pause().is_ok()
    }));
    let new_path = env.dir.path().join("new.mkv");
    fs::write(&new_path, b"new").unwrap();
    let started = Instant::now();
    env.session
        .open_local(&new_path, open_request_id(202))
        .unwrap();
    env.session.test_settle();
    assert!(started.elapsed() < Duration::from_millis(300));
    let result = opener.join().unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(wait_until(Duration::from_secs(30), || {
        gated.cancelled.load(Ordering::SeqCst)
    }));
    assert!(env.bridge.last_load()[1].ends_with("new.mkv"));
    let state = env.session.state();
    assert_eq!(
        state
            .queue
            .as_ref()
            .unwrap()
            .current_key
            .as_deref()
            .map(|k| k.starts_with("single-")),
        Some(true)
    );
    env.session.close().unwrap();
}

#[test]
fn async_open_cancelled_by_stop_and_close_within_one_second() {
    for action in ["stop", "close"] {
        let env = test_env();
        let path = env.dir.path().join("slow.mkv");
        fs::write(&path, b"slow").unwrap();
        let gated = Arc::new(GatedResolver::new(path, "slow.mkv"));
        let opened = env.session.clone();
        let gated_thread = gated.clone();
        let opener = std::thread::spawn(move || {
            opened.open_with_resolver(gated_thread, open_request_id(203))
        });
        assert!(wait_until(Duration::from_secs(30), || {
            gated.started.load(Ordering::SeqCst)
        }));
        let started = Instant::now();
        let result = if action == "stop" {
            env.session.stop()
        } else {
            env.session.close()
        };
        result.unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{action} took {:?}",
            started.elapsed()
        );
        let outcome = opener.join().unwrap();
        assert!(outcome.is_ok(), "{action}: {outcome:?}");
        assert!(
            wait_until(Duration::from_secs(30), || {
                gated.cancelled.load(Ordering::SeqCst)
            }),
            "{action} left the resolver running"
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn resolver_failure_state_category_and_retry_reresolves() {
    let env = test_env();
    let path = env.dir.path().join("fail.mkv");
    let resolver = Arc::new(FailingThenOkResolver {
        path,
        fail: AtomicBool::new(true),
        calls: Arc::new(AtomicUsize::new(0)),
    });
    env.session
        .open_with_resolver(
            resolver.clone(),
            OpenRequest {
                file_id: Some(300),
                title: Some("Title".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.title.as_deref(), Some("Title"));
    assert_eq!(
        state.open_error.as_ref().unwrap().category,
        crate::OpenErrorCategory::NotFound
    );
    assert_eq!(
        state.queue.as_ref().unwrap().current_key.as_deref(),
        Some("single-1")
    );
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
    env.session.retry().unwrap();
    env.session.test_settle();
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
    assert_eq!(env.session.state().status, PlaybackStatus::Loading);
    assert_eq!(env.session.state().open_error, None);
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("single-1")
    );
    assert!(env.bridge.last_load()[1].ends_with("fail.mkv"));
    env.session.close().unwrap();
}

#[test]
fn source_changed_health_reresolves_once_and_foreground_reuses_source() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 2048]));
    let resolver = Arc::new(SwitchableSourceResolver::new(source.clone(), "remote.mkv"));
    env.session
        .open_with_resolver(resolver.clone(), open_request_id(310))
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "remote.mkv");
    assert_eq!(resolver.calls(), 1);
    env.session
        .test_fail_current_health_with(ErrorCategory::SourceChanged);
    env.session.retry().unwrap();
    env.session.test_settle();
    assert_eq!(resolver.calls(), 2);
    assert_eq!(env.bridge.load_count(), 2);
    // Normal foreground rebind keeps the already resolved source.
    finish_open(&env, "remote.mkv");
    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    env.session.pause().unwrap();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    drop(occupied);
    assert_eq!(resolver.calls(), 2);
    assert_eq!(env.bridge.load_count(), 3);
    env.session.close().unwrap();
}

#[test]
fn video_enabled_toggle_is_idempotent_and_persists_across_files() {
    let env = test_env();
    let one = env.dir.path().join("one.mkv");
    let two = env.dir.path().join("two.mkv");
    fs::write(&one, b"1").unwrap();
    fs::write(&two, b"2").unwrap();
    env.bridge.set_property_for_get(
        "track-list",
        r#"[{"id":2,"type":"video","selected":true},{"id":1,"type":"audio","selected":true}]"#,
    );
    open_local_path_ready(&env, &one, open_request_id(600));
    env.session.set_video_enabled(false).unwrap();
    env.session.test_settle();
    assert!(!env.session.state().video_enabled);
    assert_eq!(
        env.bridge.string_props.lock().unwrap().last().cloned(),
        Some(("vid".to_string(), "no".to_string()))
    );
    let count = env.bridge.string_props.lock().unwrap().len();
    env.session.set_video_enabled(false).unwrap();
    assert_eq!(
        env.bridge.string_props.lock().unwrap().len(),
        count,
        "repeated disable must not write again"
    );
    env.session.set_video_enabled(true).unwrap();
    env.session.test_settle();
    assert_eq!(
        env.bridge.string_props.lock().unwrap().last().cloned(),
        Some(("vid".to_string(), "2".to_string()))
    );
    let count = env.bridge.string_props.lock().unwrap().len();
    env.session.set_video_enabled(true).unwrap();
    assert_eq!(env.bridge.string_props.lock().unwrap().len(), count);

    env.session.set_video_enabled(false).unwrap();
    env.session.open_local(&two, open_request_id(601)).unwrap();
    env.session.test_settle();
    assert!(env.bridge.last_load()[4].contains("vid=no"));
    assert!(!env.session.state().video_enabled);
    finish_open(&env, "two.mkv");
    env.session.set_video_enabled(true).unwrap();
    env.session.test_settle();
    assert_eq!(
        env.bridge.string_props.lock().unwrap().last().cloned(),
        Some(("vid".to_string(), "auto".to_string()))
    );
    env.session.close().unwrap();
}

#[test]
fn open_url_reports_opening_title_and_remains_cancellable() {
    let server = HungServer::start();
    let env = test_env();
    let url = format!("http://{}/movie.mp4", server.addr);
    let opened = env.session.clone();
    let opener = std::thread::spawn(move || opened.open_url(&url, open_request_id(220)));
    assert!(server.wait_accepted(), "probe never connected");
    assert!(wait_until(Duration::from_secs(30), || {
        let state = env.session.state();
        state.status == PlaybackStatus::Opening && state.title.as_deref() == Some("movie.mp4")
    }));
    let started = Instant::now();
    env.session.pause().unwrap();
    assert!(started.elapsed() < Duration::from_millis(300));
    env.session.stop().unwrap();
    env.session.test_settle();
    let result = opener.join().unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(server.wait_dropped(), "stop left the probe connected");
    assert!(started.elapsed() < Duration::from_secs(1));
    env.session.close().unwrap();
}

#[test]
fn video_toggle_during_opening_survives_the_new_file_load() {
    let env = test_env();
    let path = env.dir.path().join("pending.mkv");
    fs::write(&path, b"v").unwrap();
    let gated = Arc::new(GatedResolver::new(path, "pending.mkv"));
    let session = env.session.clone();
    let gated_thread = gated.clone();
    let opener =
        std::thread::spawn(move || session.open_with_resolver(gated_thread, open_request_id(630)));
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    env.session.set_video_enabled(false).unwrap();
    assert!(!env.session.state().video_enabled);
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    env.session.test_settle();
    assert!(env.bridge.last_load()[4].contains("vid=no"));
    assert!(!env.session.state().video_enabled);
    env.session.set_video_enabled(true).unwrap();
    assert!(env.session.state().video_enabled);
    env.session.close().unwrap();
}

#[test]
fn opening_new_item_pauses_old_and_ignores_old_events_and_queue_end() {
    let env = test_env();
    let a_path = env.dir.path().join("a.mkv");
    let c_path = env.dir.path().join("c.mkv");
    let a_res = Arc::new(TestResolver::local(a_path, "a.mkv"));
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let c_res = Arc::new(TestResolver::local(c_path, "c.mkv"));
    let items = queue_with_resolvers(vec![
        ("a", 701, a_res.clone()),
        ("b", 702, gated.clone()),
        ("c", 703, c_res.clone()),
    ]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    let entry_a = env.bridge.last_entry_id();
    set_duration(&env, 300.0);
    set_time_pos(&env, 40.0);
    let opener = {
        let session = env.session.clone();
        std::thread::spawn(move || session.next())
    };
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    // Old progress was saved and old playback was paused.
    assert!(
        env.bridge
            .bool_props
            .lock()
            .unwrap()
            .iter()
            .any(|(name, value)| name == "pause" && *value),
        "old playback must be paused"
    );
    assert!(wait_until(Duration::from_secs(2), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 701 && sample.position_ms == 40_000)
    }));
    let opening = env.session.state();
    assert_eq!(opening.status, PlaybackStatus::Opening);
    assert_eq!(opening.title.as_deref(), Some("Title b"));
    assert_eq!(opening.position_ms, 0);
    assert_eq!(opening.duration_ms, None);
    assert!(opening.tracks.is_empty());
    // Old position updates and EOF must not leak into the opening state/queue.
    env.session
        .on_property_changed("time-pos", PropertyValue::Double(55.0))
        .unwrap();
    assert_eq!(env.session.state().position_ms, 0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry_a,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(env.bridge.load_count(), 1);
    assert_eq!(
        env.session
            .state()
            .queue
            .as_ref()
            .unwrap()
            .current_key
            .as_deref(),
        Some("b")
    );
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    finish_open(&env, "b.mkv");
    set_duration(&env, 10.0);
    set_time_pos(&env, 9.5);
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry_a,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(
        env.bridge.load_count(),
        2,
        "stale old EOF advanced the queue"
    );
    assert_eq!(
        env.session
            .state()
            .queue
            .as_ref()
            .unwrap()
            .current_key
            .as_deref(),
        Some("b")
    );
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry_b,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 3
    }));
    assert!(env.bridge.last_load()[1].ends_with("c.mkv"));
    assert_eq!(
        env.session
            .state()
            .queue
            .as_ref()
            .unwrap()
            .current_key
            .as_deref(),
        Some("c")
    );
    env.session.close().unwrap();
}

#[test]
fn opening_failure_hides_old_media_keeps_old_paused_and_play_retries() {
    let env = test_env();
    let a_res = local_item_resolver(&env.dir, "a.mkv");
    let b_res = Arc::new(FailingThenOkResolver {
        path: env.dir.path().join("b.mkv"),
        fail: AtomicBool::new(true),
        calls: Arc::new(AtomicUsize::new(0)),
    });
    let items = queue_with_resolvers(vec![("a", 711, a_res), ("b", 712, b_res)]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "a.mkv");
    set_duration(&env, 120.0);
    set_time_pos(&env, 30.0);
    env.session
        .on_property_changed(
            "track-list",
            PropertyValue::Text(
                r#"[{"id":1,"type":"video","selected":true},{"id":2,"type":"audio","selected":true}]"#
                    .into(),
            ),
        )
        .unwrap();
    env.session.test_settle();
    env.bridge.bool_props.lock().unwrap().clear();
    env.session.next().unwrap();
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert!(state.open_error.is_some());
    assert_eq!(state.duration_ms, None);
    assert!(
        state.tracks.is_empty(),
        "old tracks leaked into error state"
    );
    assert!(state.error.is_some());
    assert!(
        env.bridge
            .bool_props
            .lock()
            .unwrap()
            .iter()
            .any(|(name, value)| name == "pause" && *value),
        "old media must stay paused after opening fails"
    );
    assert_eq!(env.bridge.load_count(), 1);
    env.session.play().expect("play on error retries");
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    assert!(env.bridge.last_load()[1].ends_with("b.mkv"));
    assert_eq!(env.session.state().open_error, None);
    env.session.close().unwrap();
}

#[test]
fn pause_during_opening_and_loading_is_applied_after_loadfile() {
    // Opening: pause controls the new item's paused flag immediately.
    let env = test_env();
    let gated = Arc::new(GatedResolver::new(
        env.dir.path().join("slow.mkv"),
        "slow.mkv",
    ));
    let session = env.session.clone();
    let gated_thread = gated.clone();
    let opener =
        std::thread::spawn(move || session.open_with_resolver(gated_thread, open_request_id(720)));
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    assert!(!env.session.state().paused);
    env.session.pause().unwrap();
    assert!(env.session.state().paused, "Opening pause is not reflected");
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    env.session.test_settle();
    assert!(
        env.bridge.last_load()[4].contains("pause=yes"),
        "Opening pause did not affect loadfile: {:?}",
        env.bridge.last_load()
    );
    finish_open(&env, "slow.mkv");
    assert!(env.session.state().paused);
    env.session.close().unwrap();

    // Opening: play during Opening can clear a paused request.
    let env = test_env();
    let gated = Arc::new(GatedResolver::new(
        env.dir.path().join("slow.mkv"),
        "slow.mkv",
    ));
    let session = env.session.clone();
    let gated_thread = gated.clone();
    let opener = std::thread::spawn(move || {
        session.open_with_resolver(
            gated_thread,
            OpenRequest {
                file_id: Some(721),
                title: None,
                start_at: StartAt::Beginning,
                paused: true,
            },
        )
    });
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    assert!(env.session.state().paused);
    env.session.play().unwrap();
    assert!(!env.session.state().paused);
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    env.session.test_settle();
    assert!(env.bridge.last_load()[4].contains("pause=no"));
    finish_open(&env, "slow.mkv");
    assert!(!env.session.state().paused);
    env.session.close().unwrap();

    // Loading: a pause after loadfile survives the per-file pause=no option
    // being applied before FileLoaded.
    let env = test_env();
    let path = env.dir.path().join("loading.mkv");
    fs::write(&path, b"v").unwrap();
    env.session.open_local(&path, open_request_id(722)).unwrap();
    env.session.test_settle();
    assert_eq!(env.session.state().status, PlaybackStatus::Loading);
    env.session.pause().unwrap();
    assert!(env.session.state().paused);
    // Simulate mpv applying the loadfile per-file option pause=no.
    env.session
        .on_property_changed("pause", PropertyValue::Flag(false))
        .unwrap();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(
        env.session.state().paused,
        "pause during Loading was lost after FileLoaded"
    );
    env.session.close().unwrap();
}

#[cfg(unix)]
#[test]
fn resolved_fd_is_closed_when_prefetch_is_discarded_or_open_cancelled() {
    let env = test_env();
    let media = env.dir.path().join("owned-fd.mkv");
    fs::write(&media, b"media").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let last_fd = Arc::new(std::sync::atomic::AtomicI32::new(-1));
    let fd_resolver = Arc::new(OwnedFdResolver {
        path: media.clone(),
        calls: calls.clone(),
        last_fd: last_fd.clone(),
    });
    let (a, _) = spill_queue_item(&env.dir, "a", 810);
    let b = QueueItem {
        key: "b".into(),
        title: "Title b".into(),
        subtitle: None,
        file_id: Some(811),
        resolver: fd_resolver,
    };
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || {
        calls.load(Ordering::SeqCst) == 1
    }));
    let fd = last_fd.load(Ordering::SeqCst);
    assert!(
        wait_until(Duration::from_secs(30), || {
            open_fd_count_for_path(&media) == 1
        }),
        "prefetched fd should be held fd={fd} points={} count={}",
        fd_points_to(fd, &media),
        open_fd_count_for_path(&media)
    );
    // Reordering invalidates the prefetched ResolvedMedia, which must close it.
    env.session.move_item("b", 0).unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        open_fd_count_for_path(&media) == 0
    }));
    env.session.close().unwrap();

    // Cancelling an open after the resolver opened the descriptor closes it.
    let env = test_env();
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(tokio::sync::Notify::new());
    let resolver = Arc::new(GatedFdResolver {
        path: media.clone(),
        started: started.clone(),
        release,
    });
    let session = env.session.clone();
    let resolver_thread = resolver.clone();
    let opener = std::thread::spawn(move || {
        session.open_with_resolver(resolver_thread, open_request_id(812))
    });
    assert!(wait_until(Duration::from_secs(30), || {
        started.load(Ordering::SeqCst)
    }));
    assert_eq!(open_fd_count_for_path(&media), 1);
    env.session.stop().unwrap();
    env.session.test_settle();
    let result = opener.join().unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert!(wait_until(Duration::from_secs(30), || {
        open_fd_count_for_path(&media) == 0
    }));
    env.session.close().unwrap();
}

#[test]
fn time_pos_event_does_not_clone_full_state_without_sleep_timer() {
    let env = test_env();
    let tracks = format!(
        "[{}]",
        (0..400)
            .map(|i| format!(r#"{{"id":{},"type":"audio","selected":{}}}"#, i + 1, i == 0))
            .collect::<Vec<_>>()
            .join(",")
    );
    env.session
        .on_property_changed("track-list", PropertyValue::Text(tracks))
        .unwrap();
    let iterations = 500u32;
    let start = Instant::now();
    for i in 0..iterations {
        env.session
            .on_property_changed("time-pos", PropertyValue::Double(1.0 + (i as f64) * 0.001))
            .unwrap();
    }
    let elapsed = start.elapsed();
    let per_event_us = elapsed.as_secs_f64() * 1_000_000.0 / f64::from(iterations);
    eprintln!("time-pos per event: {:.1} us", per_event_us);
    assert!(
        per_event_us < 250.0,
        "time-pos event copied full state: {:.1} us/event",
        per_event_us
    );
    env.session.close().unwrap();
}

#[test]
fn old_loading_media_never_sounds_when_switching_or_new_open_fails() {
    let env = test_env();
    let b_res = Arc::new(TestResolver::local(env.dir.path().join("b.mkv"), "b.mkv"));
    b_res.fail.store(true, Ordering::SeqCst);
    let c_res = Arc::new(TestResolver::local(env.dir.path().join("c.mkv"), "c.mkv"));
    c_res.fail.store(true, Ordering::SeqCst);
    let d_res = Arc::new(TestResolver::local(env.dir.path().join("d.mkv"), "d.mkv"));
    d_res.fail.store(true, Ordering::SeqCst);
    let e_res = Arc::new(TestResolver::local(env.dir.path().join("e.mkv"), "e.mkv"));
    e_res.fail.store(true, Ordering::SeqCst);
    let f_res = Arc::new(TestResolver::local(env.dir.path().join("f.mkv"), "f.mkv"));
    f_res.fail.store(true, Ordering::SeqCst);
    let (a, _) = spill_queue_item(&env.dir, "a", 901);
    let items = queue_with_resolvers(vec![
        ("b", 902, b_res),
        ("c", 903, c_res),
        ("d", 904, d_res),
        ("e", 905, e_res),
        ("f", 906, f_res),
    ]);
    let mut all = vec![a];
    all.extend(items);
    env.session
        .open_queue(all, 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.test_settle();
    let entry_a = env.bridge.last_entry_id();
    // Old file has been handed to mpv but has not delivered FileLoaded yet.
    assert_eq!(env.session.state().status, PlaybackStatus::Loading);
    for _ in 0..5 {
        let _ = env.session.next();
        env.session.test_settle();
    }
    // All five replacements failed to resolve.
    let state = env.session.state();
    assert!(
        state.open_error.is_some(),
        "last open should report error: {state:?}"
    );
    // Late events from the old file must not start it or make it audible.
    let _ = env
        .session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a });
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
    let snapshot = env.session.state();
    assert!(
        snapshot.status != PlaybackStatus::Playing,
        "old loading media started playing after new open failed: {snapshot:?}"
    );
    assert!(
        env.bridge
            .bool_props
            .lock()
            .unwrap()
            .iter()
            .any(|(name, value)| name == "pause" && *value)
            || env
                .bridge
                .commands()
                .iter()
                .any(|args| args.first().map(String::as_str) == Some("stop")),
        "old media was neither stopped nor held paused"
    );
    env.session.close().unwrap();
}

struct OpeningGateListener {
    entered: Mutex<Option<mpsc::Sender<()>>>,
    release: Mutex<bool>,
    cv: Condvar,
}

impl PlayerListener for OpeningGateListener {
    fn on_state_changed(&self, state: &PlayerState) {
        if state.status != PlaybackStatus::Opening || state.title.as_deref() != Some("b.mkv") {
            return;
        }
        let tx = self.entered.lock().unwrap().take();
        if let Some(tx) = tx {
            let _ = tx.send(());
            let mut released = self.release.lock().unwrap();
            while !*released {
                released = self.cv.wait(released).unwrap();
            }
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

#[test]
fn late_pause_from_superseded_open_does_not_pause_new_file() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let listener = Arc::new(OpeningGateListener {
        entered: Mutex::new(None),
        release: Mutex::new(false),
        cv: Condvar::new(),
    });
    let (tx, rx) = mpsc::channel();
    let options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    let a = dir.path().join("a.mkv");
    let b = dir.path().join("b.mkv");
    let c = dir.path().join("c.mkv");
    fs::write(&a, b"a").unwrap();
    fs::write(&b, b"b").unwrap();
    fs::write(&c, b"c").unwrap();
    session.open_local(&a, open_request_id(920)).unwrap();
    session.test_settle();
    let entry_a = bridge.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    *listener.entered.lock().unwrap() = Some(tx);
    let gated = Arc::new(GatedResolver::new(b.clone(), "b.mkv"));
    let opener = {
        let session = session.clone();
        let gated = gated.clone();
        let request = OpenRequest {
            title: Some("b.mkv".into()),
            ..open_request_id(921)
        };
        std::thread::spawn(move || session.open_with_resolver(gated, request))
    };
    rx.recv_timeout(Duration::from_secs(2))
        .expect("opening callback");
    // While the superseded open is still before its old-media pause, load a
    // new file on another thread.
    session.open_local(&c, open_request_id(922)).unwrap();
    session.test_settle();
    let entry_c = bridge.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry_c })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    *listener.release.lock().unwrap() = true;
    listener.cv.notify_all();
    let _ = opener.join().unwrap();
    let snapshot = session.state();
    assert!(
        !snapshot.paused && snapshot.status == PlaybackStatus::Playing,
        "late pause landed on new file: {snapshot:?}"
    );
    session.close().unwrap();
}

#[test]
fn foreground_rebind_during_or_after_failed_open_does_not_reload_old_media() {
    // Opening a new item while the old remote source is loaded.
    let env = test_env();
    let old_resolver = Arc::new(SwitchableSourceResolver::new(
        Arc::new(FakeSource::new(vec![b'a'; 2048])),
        "old.mkv",
    ));
    let gated = Arc::new(GatedResolver::new(
        env.dir.path().join("new.mkv"),
        "new.mkv",
    ));
    let items = vec![
        QueueItem {
            key: "old".into(),
            title: "Title old".into(),
            subtitle: None,
            file_id: Some(930),
            resolver: old_resolver,
        },
        QueueItem {
            key: "new".into(),
            title: "Title new".into(),
            subtitle: None,
            file_id: Some(931),
            resolver: gated.clone(),
        },
    ];
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "old.mkv");
    let loads_before = env.bridge.load_count();
    let session = env.session.clone();
    let next = std::thread::spawn(move || session.next());
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    drop(occupied);
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "foreground reloaded old media while new item was opening"
    );
    assert_eq!(
        env.session.state().status,
        PlaybackStatus::Opening,
        "foreground cancelled the user's new open"
    );
    gated.release.notify_one();
    next.join().unwrap().unwrap();
    env.session.test_settle();
    finish_open(&env, "new.mkv");
    assert!(env.session.state().open_error.is_none());
    env.session.close().unwrap();

    // Failed new open while old remote source remains paused.
    let env = test_env();
    let old_resolver = Arc::new(SwitchableSourceResolver::new(
        Arc::new(FakeSource::new(vec![b'b'; 2048])),
        "old.mkv",
    ));
    let bad_resolver = Arc::new(TestResolver::local(
        env.dir.path().join("bad.mkv"),
        "bad.mkv",
    ));
    bad_resolver.fail.store(true, Ordering::SeqCst);
    let items = vec![
        QueueItem {
            key: "old".into(),
            title: "Title old".into(),
            subtitle: None,
            file_id: Some(932),
            resolver: old_resolver,
        },
        QueueItem {
            key: "bad".into(),
            title: "Title bad".into(),
            subtitle: None,
            file_id: Some(933),
            resolver: bad_resolver,
        },
    ];
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "old.mkv");
    env.session.next().unwrap();
    env.session.test_settle();
    assert!(env.session.state().open_error.is_some());
    let loads_before = env.bridge.load_count();
    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    drop(occupied);
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "foreground reloaded old media after new open failed"
    );
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert!(state.open_error.is_some());
    env.session.close().unwrap();
}

#[test]
fn foreground_source_changed_does_not_cancel_new_open() {
    let env = test_env();
    let old_resolver = Arc::new(SwitchableSourceResolver::new(
        Arc::new(FakeSource::new(vec![b'c'; 2048])),
        "old.mkv",
    ));
    env.session
        .open_with_resolver(old_resolver, open_request_id(940))
        .unwrap();
    finish_open(&env, "old.mkv");
    env.session
        .test_fail_current_health_with(ErrorCategory::SourceChanged);
    let gated = Arc::new(GatedResolver::new(
        env.dir.path().join("new.mkv"),
        "new.mkv",
    ));
    let session = env.session.clone();
    let gated_thread = gated.clone();
    let opener =
        std::thread::spawn(move || session.open_with_resolver(gated_thread, open_request_id(941)));
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    env.session.on_foreground().unwrap();
    assert!(
        !gated.cancelled.load(Ordering::SeqCst),
        "foreground cancelled the new open"
    );
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    finish_open(&env, "new.mkv");
    assert!(env.session.state().open_error.is_none());
    env.session.close().unwrap();
}

#[test]
fn load_and_preload_failures_become_retryable_open_errors() {
    // Async open failing inside loadfile.
    let env = test_env();
    let path = env.dir.path().join("a.mkv");
    fs::write(&path, b"a").unwrap();
    env.bridge.fail_next_load();
    let resolver = Arc::new(TestResolver::local(path.clone(), "a.mkv"));
    env.session
        .open_with_resolver_async(resolver, open_request_id(950))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.session.state().open_error.is_some()
        }),
        "async loadfile failure produced no open_error: {:?}",
        env.session.state()
    );
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert!(state.open_error.is_some());
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("a.mkv"))
            && env.session.state().open_error.is_none()
    }));
    finish_open(&env, "a.mkv");
    env.session.close().unwrap();

    // Pre-load failure (relative local path) from async open.
    let env = test_env();
    let resolver = Arc::new(TestResolver::local(
        PathBuf::from("relative.mkv"),
        "relative.mkv",
    ));
    env.session
        .open_with_resolver_async(resolver, open_request_id(951))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.session.state().open_error.is_some()
        }),
        "preload failure produced no open_error: {:?}",
        env.session.state()
    );
    env.session.close().unwrap();

    // Auto-next thread failing inside loadfile.
    let env = test_env();
    let a_path = env.dir.path().join("a.mkv");
    let b_path = env.dir.path().join("b.mkv");
    fs::write(&a_path, b"a").unwrap();
    fs::write(&b_path, b"b").unwrap();
    let a_res = Arc::new(TestResolver::local(a_path, "a.mkv"));
    let b_res = Arc::new(TestResolver::local(b_path, "b.mkv"));
    let items = queue_with_resolvers(vec![("a", 952, a_res), ("b", 953, b_res)]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.bridge.fail_next_load();
    end_current(&env);
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.session.state().open_error.is_some()
        }),
        "auto-next load failure produced no open_error: {:?}",
        env.session.state()
    );
    assert_eq!(
        env.session
            .state()
            .queue
            .and_then(|q| q.current_key)
            .as_deref(),
        Some("b")
    );
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("b.mkv"))
            && env.session.state().open_error.is_none()
    }));
    env.session.close().unwrap();
}

#[test]
fn dropping_last_public_handle_during_prefetch_closes_and_restores_threads() {
    if !alone(
        module_path!(),
        "dropping_last_public_handle_during_prefetch_closes_and_restores_threads",
    ) {
        return;
    }
    let baseline = process_thread_count();
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 880);
    let gate = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let b = QueueItem {
        key: "b".into(),
        title: "Title b".into(),
        subtitle: None,
        file_id: Some(881),
        resolver: gate.clone(),
    };
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 60.0);
    assert!(
        wait_until(Duration::from_secs(2), || {
            gate.started.load(Ordering::SeqCst)
        }),
        "prefetch did not start"
    );
    let TestEnv {
        session,
        bridge,
        store: _,
        clock: _,
        dir,
    } = env;
    let started = Instant::now();
    drop(session);
    assert!(
        wait_until(Duration::from_secs(30), || {
            bridge
                .commands()
                .iter()
                .any(|args| args.first().map(String::as_str) == Some("stop"))
        }),
        "dropping last handle during prefetch did not close session"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(
        wait_until(Duration::from_secs(30), || {
            process_thread_count() <= baseline
        }),
        "threads did not recover: baseline={baseline} now={}",
        process_thread_count()
    );
    drop(dir);
}

#[test]
fn dropping_last_public_handle_while_subtitles_wait_closes_and_restores_threads() {
    if !alone(
        module_path!(),
        "dropping_last_public_handle_while_subtitles_wait_closes_and_restores_threads",
    ) {
        return;
    }
    let baseline = process_thread_count();
    let env = test_env();
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle"),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(882))
        .unwrap();
    // The remote subtitle worker is waiting for the file to finish loading.
    std::thread::sleep(Duration::from_millis(30));
    let TestEnv {
        session,
        bridge,
        store: _,
        clock: _,
        dir,
    } = env;
    let started = Instant::now();
    drop(session);
    assert!(
        wait_until(Duration::from_secs(30), || {
            bridge
                .commands()
                .iter()
                .any(|args| args.first().map(String::as_str) == Some("stop"))
        }),
        "dropping last handle while subtitle worker waited did not close session"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(
        wait_until(Duration::from_secs(30), || {
            process_thread_count() <= baseline
        }),
        "threads did not recover: baseline={baseline} now={}",
        process_thread_count()
    );
    drop(dir);
}
