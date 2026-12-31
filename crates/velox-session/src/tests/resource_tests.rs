//! Listeners calling back in, subtitles across a reload, and what the session holds:
//! descriptors, threads, proxy registrations, and cache files.

use super::fakes::*;
use super::hooks::*;
use super::support::*;
use super::*;

#[test]
fn listener_may_stop_the_session_while_a_file_is_being_opened() {
    let (env, listener) = env_with_listener(|_| {});
    let (tx, rx) = mpsc::channel();
    listener.on_state(move |session, state| {
        if state.status != PlaybackStatus::Loading {
            return false;
        }
        let _ = tx.send("called");
        let _ = session.stop();
        let _ = tx.send("returned");
        true
    });
    let session = env.session.clone();
    let path = env.dir.path().join("a.mkv");
    std::thread::spawn(move || {
        let _ = session.open_local(path, open_request_id(9120));
    });
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok("called"));
    let returned = rx.recv_timeout(Duration::from_secs(5)).is_ok();
    if !returned {
        // The session is deadlocked: leak it so the test can report.
        std::mem::forget(env);
        panic!("stop() called from the listener never returned (deadlock)");
    }
    release(&listener);
}

#[test]
fn listener_may_stop_the_session_when_the_sleep_timer_fires() {
    let (env, listener) = env_with_listener(|_| {});
    // A remote file is playing, so stop() has a registration to remove.
    let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
    open_source_ready(&env, source, "a.mkv", open_request_id(9130));
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    let (tx, rx) = mpsc::channel();
    listener.on_state(move |session, state| {
        if state.status != PlaybackStatus::Paused {
            return false;
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.stop()));
        let _ = tx.send(result.map(|_| ()).map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default()
        }));
        true
    });
    env.clock.advance(Duration::from_secs(60));
    let result = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    release(&listener);
    assert_eq!(result, Ok(()));
}

fn remote_reload_env() -> (TestEnv, Arc<FakeProvider>) {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
    });
    let line = "1\n00:00:00,000 --> 00:00:01,000\nhello\n".as_bytes();
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.en.srt"),
            CompanionEntry::file("Movie.zh.srt"),
        ])
        .with_file("Movie.zh.srt", line)
        .with_file("Movie.en.srt", line)
        .with_delay("Movie.en.srt", 4000),
    );
    let resolver = Arc::new(SourceProviderResolver {
        source: Arc::new(FakeSource::new(vec![b'x'; 4096])),
        filename: "Movie.mkv".into(),
        provider: provider.clone(),
    });
    env.session
        .open_with_resolver(resolver, open_request_id(9140))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    assert_eq!(
        wait_sub_adds(&env.bridge, 1, Duration::from_secs(3)).len(),
        1
    );
    // The connection drops while the second subtitle is downloading.
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.retry().unwrap();
    env.session.test_settle();
    finish_open(&env, "Movie.mkv");
    (env, provider)
}

#[test]
fn reload_must_restore_the_selected_subtitle_before_downloading_others() {
    let (env, provider) = remote_reload_env();
    // The other subtitle takes four seconds; the selected one must not wait.
    let restored = wait_until(Duration::from_secs(30), || sub_adds(&env.bridge).len() >= 2);
    let adds = sub_adds(&env.bridge);
    env.session.close().unwrap();
    assert!(
        restored && adds[1][1] == adds[0][1] && adds[1][2] == "select",
        "the selected subtitle is still missing while another one downloads: {adds:?}, \
         reads {:?}",
        provider.reads()
    );
}

#[test]
fn reload_must_not_override_a_subtitle_picked_after_the_reload() {
    let (env, _provider) = remote_reload_env();
    let zh = sub_adds(&env.bridge)[0][1].clone();
    env.bridge.set_property_for_get(
        "track-list",
        &format!(
            r#"[{{"id":2,"type":"sub","selected":false}},
                {{"id":3,"type":"sub","selected":false,"external":true,"external-filename":"{}"}}]"#,
            json_path(Path::new(&zh))
        ),
    );
    env.session.select_subtitle_track(Some(2)).unwrap();
    assert!(
        wait_until(Duration::from_secs(8), || sub_adds(&env.bridge).len() >= 3),
        "restore did not run: {:?}",
        sub_adds(&env.bridge)
    );
    std::thread::sleep(Duration::from_millis(500));
    let last_sid = env
        .bridge
        .string_props
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(name, _)| name == "sid")
        .map(|(_, value)| value.clone());
    env.session.close().unwrap();
    assert_eq!(
        last_sid.as_deref(),
        Some("2"),
        "the user picked track 2 after the reload, but the old choice was put back"
    );
}

#[cfg(unix)]
#[test]
fn stop_must_not_close_a_descriptor_the_player_already_owns() {
    use std::os::unix::io::IntoRawFd;
    let dir = TempDir::new();
    let path = dir.path().join("video.mkv");
    fs::write(&path, b"video").unwrap();
    let bridge = Arc::new(HookBridge::new());
    bridge.hold_fds.store(true, Ordering::SeqCst);
    let options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.inner.connect(&session);
    // mpv's event thread handles START_FILE before loadfile returns.
    let weak = Arc::downgrade(&session);
    bridge.inner.set_load_hook(move |id| {
        let session = weak.upgrade().unwrap();
        std::thread::spawn(move || {
            let _ = session.on_event(PlayerEvent::StartFile { entry_id: id });
        })
        .join()
        .unwrap();
    });
    let fd = File::open(&path).unwrap().into_raw_fd();
    session.open_fd(fd, open_request_id(9150)).unwrap();
    session.test_settle();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    let owned_by_player = bridge.held_fds.lock().unwrap()[0];
    let is_open = |raw: i32| fs::metadata(format!("/dev/fd/{raw}")).is_ok();
    assert!(is_open(owned_by_player));
    // mpv closes the file on its own thread some time after `stop`.
    session.stop().unwrap();
    session.test_settle();
    let still_open = is_open(owned_by_player);
    if still_open {
        use std::os::unix::io::{FromRawFd, OwnedFd};
        drop(unsafe { OwnedFd::from_raw_fd(owned_by_player) });
    }
    session.close().unwrap();
    assert!(
        still_open,
        "the session closed descriptor {owned_by_player}, which mpv will close again"
    );
}

#[test]
fn retrying_the_same_file_must_not_pile_up_threads() {
    if !alone(
        module_path!(),
        "retrying_the_same_file_must_not_pile_up_threads",
    ) {
        return;
    }
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(9160));
    std::thread::sleep(Duration::from_millis(300));
    let before = process_thread_count();
    for _ in 0..40 {
        let entry = env.bridge.last_entry_id();
        env.session
            .on_event(PlayerEvent::EndFile {
                entry_id: entry,
                reason: EndFileReason::Error,
                error_code: -13,
            })
            .unwrap();
        env.session.retry().unwrap();
        finish_open(&env, "remote.mkv");
    }
    std::thread::sleep(Duration::from_millis(500));
    let after = process_thread_count();
    env.session.close().unwrap();
    assert!(
        after < before + 10,
        "40 retries of one file grew threads from {before} to {after}"
    );
}

/// A thousand different remote files.
#[test]
fn thousand_opens_keep_threads_and_registrations_flat() {
    if !alone(
        module_path!(),
        "thousand_opens_keep_threads_and_registrations_flat",
    ) {
        return;
    }
    let env = test_env();
    let mut before = 0;
    for index in 0..1000 {
        let source = Arc::new(FakeSource::new(vec![b'x'; 256]));
        open_source_ready(&env, source, "remote.mkv", open_request_id(20_000 + index));
        if index == 20 {
            std::thread::sleep(Duration::from_millis(300));
            before = process_thread_count();
        }
    }
    std::thread::sleep(Duration::from_millis(1000));
    let after = process_thread_count();
    assert_eq!(env.session.test_proxy_count(), 1);
    env.session.close().unwrap();
    assert!(after < before + 10, "threads {before} -> {after}");
}

#[test]
fn cache_pruning_must_keep_both_files_of_the_active_vobsub_pair() {
    use crate::subtitles::{
        prepare_subtitle_bytes_with_hint_protected, write_subtitle_pair_protected,
    };
    let dir = TempDir::new();
    let limit = 64 * 1024;
    let idx = write_subtitle_pair_protected(dir.path(), b"idx", &vec![1u8; 48 * 1024], limit, &[])
        .unwrap();
    let sub = idx.with_extension("sub");
    assert!(sub.exists());
    // The session only remembers (and protects) the path given to mpv: .idx.
    prepare_subtitle_bytes_with_hint_protected(
        &vec![2u8; 48 * 1024],
        "sup",
        None,
        dir.path(),
        limit,
        std::slice::from_ref(&idx),
    )
    .unwrap();
    assert!(
        sub.exists(),
        "the .sub of the subtitle in use was deleted, so the next reload loses it"
    );
}

#[test]
fn position_updates_after_a_recovery_must_not_bring_back_reconnecting() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'x'; 4096]));
    open_source_ready(&env, source.clone(), "remote.mkv", open_request_id(9170));
    set_duration(&env, 100.0);
    set_buffered(&env, 30.0);
    set_time_pos(&env, 10.0);
    source.fail_always(FailKind::Unreachable);
    let url = env.session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || {
        let _ = proxy_http_get(&url, Some("bytes=0-4095"));
    });
    assert!(wait_until(Duration::from_secs(5), || matches!(
        env.session.state().connection,
        ConnectionState::Reconnecting { .. }
    )));
    source.set_healthy();
    env.session.on_network_changed();
    assert!(wait_until(Duration::from_secs(8), || {
        env.session.state().connection == ConnectionState::Ok
    }));
    let _ = fetch.join();
    // Each of these recomputes the buffered time left.
    set_time_pos(&env, 12.0);
    set_time_pos(&env, 20.0);
    set_time_pos(&env, 40.0);
    assert_eq!(env.session.state().connection, ConnectionState::Ok);
    env.session.close().unwrap();
}

/// A scan of a replaced open gives its worker back. A folder can hold so many
/// files that listing it takes seconds, and quick opens would otherwise leave
/// every worker listing for files nobody wants, with the next open waiting.
#[test]
fn replaced_subtitle_scans_free_their_workers() {
    const WORKERS: usize = 4;
    let env = test_env();
    for number in 0..8 {
        fs::write(env.dir.path().join(format!("film{number}.mkv")), b"video").unwrap();
    }
    let film = env.dir.path().join("film0.mkv");

    // Every directory entry needs one permit. `None` lets everything through.
    let permits = Arc::new((Mutex::new(Some(0_usize)), std::sync::Condvar::new()));
    let (entered_tx, entered) = std::sync::mpsc::channel();
    let gate = Arc::clone(&permits);
    env.session.set_test_scan_entry_hook(Some(Arc::new(move || {
        let _ = entered_tx.send(());
        let (lock, changed) = &*gate;
        let mut left = changed
            .wait_while(lock.lock().unwrap(), |left| *left == Some(0))
            .unwrap();
        if let Some(left) = left.as_mut() {
            *left -= 1;
        }
    })));
    let permit = |count: Option<usize>| {
        *permits.0.lock().unwrap() = count;
        permits.1.notify_all();
    };

    // Each open replaces the one before while its scan is at an entry.
    for worker in 0..WORKERS {
        env.session
            .open_local(&film, OpenRequest::default())
            .unwrap();
        entered
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("scan {worker} never started"));
    }

    let loads = env.bridge.load_count();
    env.session
        .open_local(&film, OpenRequest::default())
        .unwrap();
    // The entry each scan is at gets read, and no other.
    permit(Some(WORKERS));
    let loaded = wait_until(Duration::from_secs(5), || env.bridge.load_count() > loads);
    permit(None);
    assert!(loaded, "the open waited for scans nobody wanted");
    env.session.close().unwrap();
}
