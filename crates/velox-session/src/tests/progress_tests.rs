use super::support::*;
use super::*;
use velox_player::PropertyValue;

#[test]
fn progress_periodic_saves_every_ten_seconds_and_skips_without_file_id() {
    let env = test_env();
    open_local_ready(
        &env,
        "film.mkv",
        OpenRequest {
            file_id: Some(1),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 5.0);
    env.clock.advance(Duration::from_secs(9));
    set_time_pos(&env, 14.0);
    assert_eq!(env.store.len(), 0, "must not save before 10 seconds");
    env.clock.advance(Duration::from_secs(1));
    set_time_pos(&env, 15.0);
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let sample = env.store.saves().last().cloned().unwrap();
    assert_eq!(sample.file_id, 1);
    assert_eq!(sample.position_ms, 15_000);
    assert!(!sample.completed);

    env.clock.advance(Duration::from_secs(5));
    set_time_pos(&env, 20.0);
    assert_eq!(env.store.len(), 1, "next save needs another 10 seconds");

    let no_id = test_env();
    open_local_ready(
        &no_id,
        "film.mkv",
        OpenRequest {
            file_id: None,
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&no_id, 100.0);
    no_id.clock.advance(Duration::from_secs(30));
    set_time_pos(&no_id, 30.0);
    no_id.session.pause().unwrap();
    no_id.session.flush().unwrap();
    assert_eq!(no_id.store.len(), 0, "no file_id means no progress writes");
}

#[test]
fn progress_on_pause_seek_completion_and_not_while_dragging() {
    let env = test_env();
    open_local_ready(
        &env,
        "film.mkv",
        OpenRequest {
            file_id: Some(2),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 4.0);
    env.session.pause().unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert_eq!(env.store.saves()[0].position_ms, 4_000);

    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    env.session.play().unwrap();
    env.session.seek_to(30_000, SeekMode::Fast).unwrap();
    send_seek(&env);
    env.clock.advance(Duration::from_secs(20));
    set_time_pos(&env, 10.0);
    assert_eq!(
        env.store.len(),
        1,
        "dragging (seeking) must not save progress"
    );
    env.bridge.set_property_for_get("time-pos", "30");
    send_restart(&env);
    // Saved once it is clear that there is something at the target.
    assert_eq!(env.store.len(), 1);
    env.clock.advance(Duration::from_millis(500));
    assert!(env.store.wait_len(2, Duration::from_secs(1)));
    let saves = env.store.saves();
    let last = saves.last().unwrap();
    assert_eq!(last.position_ms, 30_000);
    assert!(!last.completed);
}

#[test]
fn a_position_saved_on_pause_is_not_written_again_until_it_moves() {
    let env = test_env();
    open_local_ready(
        &env,
        "film.mkv",
        OpenRequest {
            file_id: Some(3),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 4.0);
    env.session.pause().unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert!(env.store.saves()[0].urgent);
    env.session.flush().unwrap();
    env.session.close().unwrap();
    env.session.test_wait_player_quiet();
    assert_eq!(env.store.len(), 1);
}

#[test]
fn progress_on_switch_stop_flush_end_and_error() {
    let env = test_env();
    open_local_ready(
        &env,
        "one.mkv",
        OpenRequest {
            file_id: Some(11),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 5.0);
    env.session
        .open_local(
            env.dir.path().join("two.mkv"),
            OpenRequest {
                file_id: Some(12),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert_eq!(env.store.saves()[0].file_id, 11);
    assert_eq!(env.store.saves()[0].position_ms, 5_000);
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("two.mkv"))
    }));
    // Events for a load are ignored until its reply is in.
    env.session.test_wait_player_quiet();
    let entry_two = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: entry_two,
        })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    // The answer about where the file started must be in before the player
    // reports further progress, or it would replace that report.
    env.session.test_wait_player_quiet();
    set_duration(&env, 100.0);
    set_time_pos(&env, 8.0);
    env.session.stop().unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store.saves().iter().any(|sample| sample.file_id == 12)
    }));
    let stopped = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 12)
        .unwrap();
    assert_eq!(stopped.position_ms, 8_000);

    open_local_ready(
        &env,
        "three.mkv",
        OpenRequest {
            file_id: Some(13),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 9.0);
    env.session.flush().unwrap();
    assert!(env.store.len() >= 3);
    let flushed = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 13)
        .unwrap();
    assert_eq!(flushed.position_ms, 9_000);

    let ended_entry = open_local_ready(
        &env,
        "four.mkv",
        OpenRequest {
            file_id: Some(14),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 98.0);
    env.clock.advance(Duration::from_secs(20));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: ended_entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 14 && sample.completed)
    }));
    let completed = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 14)
        .unwrap();
    assert_eq!(completed.position_ms, 98_000);
    assert!(completed.completed);

    let error_entry = open_local_ready(
        &env,
        "five.mkv",
        OpenRequest {
            file_id: Some(15),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 6.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: error_entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store.saves().iter().any(|sample| sample.file_id == 15)
    }));
    let error_sample = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 15)
        .unwrap();
    assert_eq!(error_sample.position_ms, 6_000);
    assert!(!error_sample.completed);
}

#[test]
fn progress_writer_coalesces_and_storage_errors_do_not_affect_playback() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    let (session, bridge) = env_with_store(&dir, store.clone());
    session
        .open_local(
            dir.path().join("film.mkv"),
            OpenRequest {
                file_id: Some(5),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let entry = wait_for_load(&bridge, 0, "film.mkv");
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    record_property(&bridge, "duration", &PropertyValue::Double(100.0));
    record_property(&bridge, "time-pos", &PropertyValue::Double(1.0));
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(1.0))
        .unwrap();
    session.test_wait_player_quiet();

    store.block_next();
    session.pause().unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let caller = session.clone();
    let player = bridge.clone();
    std::thread::spawn(move || {
        for position in [2.0, 3.0] {
            caller.play().unwrap();
            record_property(&player, "time-pos", &PropertyValue::Double(position));
            caller
                .on_property_changed("time-pos", PropertyValue::Double(position))
                .unwrap();
            caller.pause().unwrap();
        }
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("progress writes must not block callers");
    store.release();
    assert!(wait_until(Duration::from_secs(2), || store.saves().len() >= 2));
    let saves = store.saves();
    assert_eq!(saves[0].file_id, 5);
    let last = saves.last().unwrap();
    assert_eq!(last.file_id, 5);
    assert_eq!(last.position_ms, 3_000);
    assert_eq!(
        saves.len(),
        2,
        "same file intermediate samples are coalesced"
    );

    store.fail.store(true, Ordering::SeqCst);
    record_property(&bridge, "time-pos", &PropertyValue::Double(4.0));
    session
        .on_property_changed("time-pos", PropertyValue::Double(4.0))
        .unwrap();
    session.stop().unwrap();
    assert_eq!(session.state().status, PlaybackStatus::Idle);
    assert!(wait_until(Duration::from_secs(30), || {
        store.attempts.load(Ordering::SeqCst) >= 3
    }));
    session.flush().unwrap();
    session.close().unwrap();
}

#[test]
fn a_local_file_completes_wherever_its_data_ends() {
    let env = test_env();
    let ended = open_local_ready(
        &env,
        "good.mkv",
        OpenRequest {
            file_id: Some(20),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 98.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: ended,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let good = env.store.saves().last().cloned().unwrap();
    assert!(good.completed);
    assert_eq!(good.position_ms, 98_000);

    open_local_ready(
        &env,
        "bad.mkv",
        OpenRequest {
            file_id: Some(21),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    // Every byte was read, so the header is what is wrong.
    env.bridge.set_property_for_get("file-size", "1000000000");
    env.bridge.set_property_for_get("stream-pos", "1000000000");
    env.bridge.set_property_for_get("eof-reached", "yes");
    env.session
        .on_property_changed("eof-reached", PropertyValue::Flag(true))
        .unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store.saves().iter().any(|sample| sample.file_id == 21)
    }));
    let bad_sample = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 21)
        .unwrap();
    assert_eq!(bad_sample.position_ms, 50_000);
    // The network-source rule is covered by the core tests.
    assert!(
        bad_sample.completed,
        "a local file read to its end is finished"
    );
}

#[test]
fn open_failure_before_load_returns_does_not_overwrite_old_progress() {
    let env = test_env();
    open_local_ready(&env, "old.mkv", open_request_id(5));
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    env.session.flush().unwrap();
    env.store.saves.lock().unwrap().clear();

    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    env.bridge.set_load_hook(move |entry| {
        let session = slot_for_hook.lock().unwrap().clone().unwrap();
        std::thread::spawn(move || {
            session
                .on_event(PlayerEvent::StartFile { entry_id: entry })
                .unwrap();
            session
                .on_event(PlayerEvent::EndFile {
                    entry_id: entry,
                    reason: EndFileReason::Error,
                    error_code: -13,
                })
                .unwrap();
        })
        .join()
        .unwrap();
    });
    env.session
        .open_local(env.dir.path().join("new.mkv"), open_request_id(6))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let saves = env.store.saves();
    assert!(
        !saves
            .iter()
            .any(|sample| sample.file_id == 5 && sample.position_ms == 0),
        "old file progress was overwritten with the new file's position: {saves:?}"
    );
    assert_eq!(env.store.inner.resume_position(5), Some(50_000));
}

#[test]
fn completed_is_derived_from_ended_and_not_overwritten_by_exit_paths() {
    let env = test_env();
    // Five minute short film ending 10 seconds early is still Ended/completed.
    let entry = open_local_ready(&env, "short.mkv", open_request_id(20));
    set_duration(&env, 300.0);
    set_time_pos(&env, 290.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 20 && sample.completed)
    }));
    env.session.stop().unwrap();
    env.session.flush().unwrap();
    env.session.close().unwrap();
    let saves = env.store.saves();
    assert!(
        saves
            .iter()
            .filter(|sample| sample.file_id == 20)
            .all(|sample| sample.completed),
        "completed flag was overwritten: {saves:?}"
    );

    // Unknown duration still completes when mpv reaches EOF.
    let env2 = test_env();
    let entry2 = open_local_ready(&env2, "noduration.mkv", open_request_id(21));
    env2.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry2,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env2.store.wait_len(1, Duration::from_millis(10))
    }));
    assert!(env2.store.saves().last().unwrap().completed);
}

#[test]
fn seeking_progress_saved_on_exit_paths_but_not_periodic_or_pause() {
    for action in ["stop", "flush", "close", "switch"] {
        let env = test_env();
        open_local_ready(&env, "drag.mkv", open_request_id(30));
        set_duration(&env, 100.0);
        env.session
            .on_property_changed("seekable", PropertyValue::Flag(true))
            .unwrap();
        env.session.seek_to(30_000, SeekMode::Fast).unwrap();
        send_seek(&env);
        // Periodic and pause saves skip dragging state.
        env.clock.advance(Duration::from_secs(20));
        set_time_pos(&env, 10.0);
        env.session.pause().unwrap();
        assert!(
            env.store.saves().is_empty(),
            "{action}: dragging must not save on periodic or pause"
        );
        env.session.play().unwrap();
        match action {
            "stop" => {
                env.session.stop().unwrap();
            }
            "flush" => {
                env.session.flush().unwrap();
            }
            "close" => {
                env.session.close().unwrap();
            }
            "switch" => {
                env.session
                    .open_local(env.dir.path().join("next.mkv"), open_request_id(31))
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            wait_until(Duration::from_secs(30), || {
                env.store
                    .saves()
                    .iter()
                    .any(|sample| sample.file_id == 30 && sample.position_ms == 30_000)
            }),
            "{action}: dragged target position was not saved: {:?}",
            env.store.saves()
        );
    }
}

#[test]
fn completed_progress_restarts_from_beginning_pending_and_persisted() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    store.seed(40, 42_000);
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.connect(&session);
    let video = dir.path().join("finished.mkv");
    session.open_local(&video, open_request_id(40)).unwrap();
    let entry = wait_for_load(&bridge, 0, "finished.mkv");
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    record_property(&bridge, "duration", &PropertyValue::Double(100.0));
    record_property(&bridge, "time-pos", &PropertyValue::Double(98.0));
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(98.0))
        .unwrap();
    session.test_wait_player_quiet();
    store.block_next();
    session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    let before = bridge.load_count();
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(40),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let _ = wait_for_load(&bridge, before, "finished.mkv");
    let pending_load = bridge.last_load();
    assert!(
        !pending_load
            .get(4)
            .is_some_and(|opts| opts.contains("start=")),
        "completed pending sample must restart from the beginning: {pending_load:?}"
    );
    store.release();
    session.close().unwrap();

    let dir2 = TempDir::new();
    let store2 = Arc::new(RecordingStore::new());
    store2
        .inner
        .save(&ProgressSample {
            file_id: 41,
            position_ms: 99_000,
            duration_ms: Some(100_000),
            completed: true,
            urgent: false,
        })
        .unwrap();
    assert_eq!(store2.inner.resume_position(41), None);
    let bridge2 = Arc::new(FakeBridge::new());
    let mut options2 = SessionOptions::new(PlayerConfig::default(), dir2.path().join("cache"));
    options2.progress_store = store2;
    options2.clock = Arc::new(ManualClock::new());
    let session2 =
        PlayerSession::with_options(bridge2.clone(), Arc::new(NoopListener), options2).unwrap();
    bridge2.connect(&session2);
    let video2 = dir2.path().join("finished-stream.mkv");
    session2
        .open_local(
            &video2,
            OpenRequest {
                file_id: Some(41),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let _ = wait_for_load(&bridge2, 0, "finished-stream.mkv");
    let persisted_load = bridge2.last_load();
    assert!(
        !persisted_load
            .get(4)
            .is_some_and(|opts| opts.contains("start=")),
        "persisted completed progress must restart from the beginning: {persisted_load:?}"
    );
    session2.close().unwrap();
}

#[test]
fn resume_uses_store_after_write_and_external_updates() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.connect(&session);
    let video = dir.path().join("resume.mkv");
    session.open_local(&video, open_request_id(43)).unwrap();
    let entry = wait_for_load(&bridge, 0, "resume.mkv");
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    record_property(&bridge, "duration", &PropertyValue::Double(100.0));
    record_property(&bridge, "time-pos", &PropertyValue::Double(15.0));
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(15.0))
        .unwrap();
    session.test_wait_player_quiet();
    session.pause().unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        store.saves().iter().any(|sample| sample.file_id == 43)
    }));
    session.stop().unwrap();
    session.flush().unwrap();
    store.seed(43, 30_000);
    let before = bridge.load_count();
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(43),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let _ = wait_for_load(&bridge, before, "resume.mkv");
    let load = bridge.last_load();
    assert!(
        load.get(4)
            .is_some_and(|opts| opts.contains("start=30.000")),
        "resume must use the current store value once the write finished: {load:?}"
    );
    session.close().unwrap();
}

#[test]
fn stale_file_loaded_does_not_write_progress_when_next_file_fails() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    env.session
        .open_local(&video_a, open_request_id(72))
        .unwrap();
    let entry_a = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    let weak = Arc::downgrade(&env.session);
    env.bridge.set_string_property_hook(move |name, value| {
        if name == "force-media-title" && value == "B" {
            if let Some(session) = weak.upgrade() {
                let _ = session.on_event(PlayerEvent::FileLoaded);
            }
        }
    });
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(73),
                title: Some("B".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry_b,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !env.store.saves().iter().any(|sample| sample.file_id == 73),
        "failed B wrote progress: {:?}",
        env.store.saves()
    );
    env.bridge.clear_string_property_hook();
    env.session.close().unwrap();
}

#[test]
fn resume_reads_queued_progress_before_store() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    store.seed(40, 10_000);
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.connect(&session);
    let video = dir.path().join("resume.mkv");
    session.open_local(&video, open_request_id(40)).unwrap();
    let entry = wait_for_load(&bridge, 0, "resume.mkv");
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    record_property(&bridge, "duration", &PropertyValue::Double(200.0));
    record_property(&bridge, "time-pos", &PropertyValue::Double(65.0));
    session
        .on_property_changed("duration", PropertyValue::Double(200.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(65.0))
        .unwrap();
    session.test_wait_player_quiet();
    store.block_next();
    session.pause().unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    record_property(&bridge, "time-pos", &PropertyValue::Double(75.0));
    session
        .on_property_changed("time-pos", PropertyValue::Double(75.0))
        .unwrap();
    session.pause().unwrap();
    let before = bridge.load_count();
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(40),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let _ = wait_for_load(&bridge, before, "resume.mkv");
    let load = bridge.last_load();
    assert!(
        load.get(4)
            .is_some_and(|opts| opts.contains("start=75.000")),
        "resume used stale store value instead of queued position: {load:?}"
    );
    store.release();
    session.close().unwrap();
}

#[test]
fn queued_progress_too_early_or_nearly_over_resumes_from_the_beginning() {
    for position in [30.0, 190.0] {
        let dir = TempDir::new();
        let store = Arc::new(ControlledStore::new());
        store.seed(41, 90_000);
        let bridge = Arc::new(FakeBridge::new());
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store.clone();
        options.clock = Arc::new(ManualClock::new());
        let session =
            PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
        bridge.connect(&session);
        let video = dir.path().join("resume.mkv");
        session.open_local(&video, open_request_id(41)).unwrap();
        let entry = wait_for_load(&bridge, 0, "resume.mkv");
        session
            .on_event(PlayerEvent::StartFile { entry_id: entry })
            .unwrap();
        session.on_event(PlayerEvent::FileLoaded).unwrap();
        session.on_event(PlayerEvent::PlaybackRestart).unwrap();
        for (name, value) in [("duration", 200.0), ("time-pos", position)] {
            record_property(&bridge, name, &PropertyValue::Double(value));
            session
                .on_property_changed(name, PropertyValue::Double(value))
                .unwrap();
        }
        session.test_wait_player_quiet();
        store.block_next();
        session.pause().unwrap();
        assert!(store.wait_blocked(Duration::from_secs(30)));
        let before = bridge.load_count();
        session
            .open_local(
                &video,
                OpenRequest {
                    file_id: Some(41),
                    title: None,
                    start_at: StartAt::Resume,
                    paused: false,
                },
            )
            .unwrap();
        let _ = wait_for_load(&bridge, before, "resume.mkv");
        let load = bridge.last_load();
        assert!(
            load.get(4).is_some_and(|opts| !opts.contains("start=")),
            "queued {position} s: {load:?}"
        );
        store.release();
        session.close().unwrap();
    }
}
