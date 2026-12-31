//! Failed, rejected, and broken opens: what they may save, show, and drop.

use super::fakes::*;
use super::hooks::*;
use super::support::*;
use super::*;

#[test]
fn failed_open_must_not_inherit_previous_files_duration_and_position() {
    let env = test_env();
    open_local_ready(&env, "short.mkv", open_request_id(9001));
    seekable(&env);
    set_duration(&env, 300.0);
    set_time_pos(&env, 120.0);
    // Continue the second file at 1:30:00. It fails before mpv reports that
    // the first file's duration is gone.
    env.session
        .open_local(
            env.dir.path().join("long.mkv"),
            OpenRequest {
                file_id: Some(9002),
                title: None,
                start_at: StartAt::Position(5_400_000),
                paused: false,
            },
        )
        .unwrap();
    env.session.test_settle();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session
        .on_property_changed("duration", PropertyValue::Unavailable)
        .unwrap();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    env.session.retry().unwrap();
    env.session.test_settle();
    let options = env.bridge.last_load()[4].clone();
    assert!(
        options.contains("start=5400.000"),
        "retry must continue at 1:30:00 but used `{options}`; error state showed \
         position={} duration={:?}",
        state.position_ms,
        state.duration_ms
    );
    env.session.close().unwrap();
}

#[test]
fn broken_stream_without_duration_must_not_be_saved_as_watched() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'q'; 4096]));
    open_source_ready(&env, source.clone(), "remote.ts", open_request_id(9010));
    set_time_pos(&env, 600.0);
    // The connection fails for good; mpv only sees the stream end.
    source.fail_always(FailKind::Unauthorized);
    let url = env.session.state().current_url.unwrap();
    let _ = proxy_http_get(&url, Some("bytes=0-4095"));
    assert!(wait_until(Duration::from_secs(5), || matches!(
        env.session.state().connection,
        ConnectionState::Lost { .. }
    )));
    notify_property(&env, "eof-reached", PropertyValue::Flag(true)).unwrap();
    env.session.test_settle();
    env.session.flush().unwrap();
    let saves = env.store.saves();
    let last = saves.last().cloned().unwrap();
    assert!(
        !last.completed && env.session.state().status == PlaybackStatus::Error,
        "a lost connection was recorded as watched: {last:?}, status={:?}",
        env.session.state().status
    );
    env.session.close().unwrap();
}

#[test]
fn rejected_open_must_not_drop_the_open_in_progress() {
    let (env, listener) = env_with_listener(|_| {});
    open_local_ready(&env, "a.mkv", open_request_id(9020));
    set_duration(&env, 3600.0);
    set_time_pos(&env, 100.0);
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let gate = gated.release.clone();
    let started = gated.started.clone();
    env.session
        .open_with_resolver_async(gated, open_request_id(9021))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || started.load(Ordering::SeqCst)));
    assert!(env
        .session
        .open_url("not a url", open_request_id(9022))
        .is_err());
    let notified = listener.last().status;
    let actual = env.session.state().status;
    gate.notify_one();
    let loaded_b = wait_until(Duration::from_secs(3), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("b.mkv"))
    });
    release(&listener);
    assert!(
        notified == actual && loaded_b,
        "after a rejected open: last notification={notified:?}, state()={actual:?}, \
         b.mkv loaded={loaded_b}"
    );
    env.session.close().unwrap();
}

#[test]
fn playing_on_after_a_rejected_open_must_keep_saving_progress() {
    let env = test_env();
    open_local_ready(&env, "a.mkv", open_request_id(9030));
    set_duration(&env, 3600.0);
    set_time_pos(&env, 100.0);
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let started = gated.started.clone();
    env.session
        .open_with_resolver_async(gated, open_request_id(9031))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || started.load(Ordering::SeqCst)));
    assert!(env
        .session
        .open_url("not a url", open_request_id(9032))
        .is_err());
    env.session.play().unwrap();
    let audible = env
        .bridge
        .bool_props
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(name, _)| name == "pause")
        .is_some_and(|(_, paused)| !paused);
    if audible && env.bridge.load_count() == 1 {
        // a.mkv really plays again: watch another 25 minutes of it.
        let status = env.session.state().status;
        env.clock.advance(Duration::from_secs(1500));
        set_time_pos(&env, 1600.0);
        env.session.flush().unwrap();
        let last = env.store.saves().last().cloned().unwrap();
        assert!(
            status == PlaybackStatus::Playing && last.position_ms == 1_600_000,
            "a.mkv is audible, but state()={status:?} and the saved progress is still {last:?}"
        );
    }
    env.session.close().unwrap();
}

#[test]
fn opening_the_same_item_twice_must_keep_the_ui_on_opening() {
    let (env, listener) = env_with_listener(|_| {});
    let (a, _) = spill_queue_item(&env.dir, "a", 9080);
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let gate = gated.release.clone();
    let started = gated.started.clone();
    let mut items = vec![a];
    items.extend(queue_with_resolvers(vec![("b", 9081, gated)]));
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    let mut jumps = Vec::new();
    for _ in 0..2 {
        started.store(false, Ordering::SeqCst);
        let session = env.session.clone();
        jumps.push(std::thread::spawn(move || {
            let _ = session.jump("b");
        }));
        assert!(wait_until(Duration::from_secs(5), || started.load(Ordering::SeqCst)));
    }
    let notified = listener.last().status;
    let actual = env.session.state().status;
    gate.notify_one();
    for jump in jumps {
        jump.join().unwrap();
    }
    release(&listener);
    env.session.close().unwrap();
    assert_eq!(
        notified, actual,
        "the last notification and state() disagree while b is opening"
    );
}

#[test]
fn play_after_a_failed_open_must_not_wait_for_the_network_on_the_caller() {
    let env = test_env();
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let gate = gated.release.clone();
    let started = gated.started.clone();
    gated.fail.store(true, Ordering::SeqCst);
    gate.notify_one();
    env.session
        .open_with_resolver(gated.clone(), open_request_id(9110))
        .unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        env.session.state().status == PlaybackStatus::Error
    }));
    gated.fail.store(false, Ordering::SeqCst);
    started.store(false, Ordering::SeqCst);
    // The server now answers slowly; the UI thread presses play.
    let (tx, rx) = mpsc::channel();
    let ui = {
        let session = env.session.clone();
        std::thread::spawn(move || {
            let _ = session.play();
            let _ = tx.send(());
        })
    };
    assert!(wait_until(Duration::from_secs(5), || started.load(Ordering::SeqCst)));
    let returned = rx.recv_timeout(Duration::from_secs(2)).is_ok();
    gate.notify_one();
    ui.join().unwrap();
    env.session.close().unwrap();
    assert!(
        returned,
        "play() was still blocked after 2 s while the source was being resolved"
    );
}
