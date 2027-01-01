use super::fakes::*;
use super::support::*;
use super::*;

impl FuzzRng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 16
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn fuzz_item(dir: &TempDir, key: &str, file_id: u64, fail: &Arc<AtomicBool>) -> QueueItem {
    let resolver = Arc::new(TestResolver {
        path: dir.path().join(format!("{key}.mkv")),
        filename: format!("{key}.mkv"),
        calls: Arc::new(AtomicUsize::new(0)),
        fail: Arc::clone(fail),
        provider: None,
        memory: None,
    });
    QueueItem {
        key: key.to_string(),
        title: format!("Title {key}"),
        subtitle: None,
        file_id: Some(file_id),
        resolver,
    }
}

/// Waits for the seek back to the start that a replay sends, which shows the
/// end of the file has been dealt with. The end is checked on another thread
/// and the wait before a replay counts from its answer, so the clock keeps
/// moving.
fn replayed(env: &TestEnv) -> bool {
    wait_until(Duration::from_secs(30), || {
        env.clock.advance(Duration::from_secs(1));
        env.bridge
            .commands()
            .iter()
            .any(|args| args.first().map(String::as_str) == Some("seek"))
    })
}

#[test]
fn queue_open_next_previous_jump_replace_move_and_finished() {
    let env = test_env();
    let (a, _ra) = spill_queue_item(&env.dir, "a", 1);
    let (b, _rb) = spill_queue_item(&env.dir, "b", 2);
    let (c, _rc) = spill_queue_item(&env.dir, "c", 3);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    let state = env.session.state();
    let q = state.queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("a"));
    assert_eq!(q.index, Some(0));
    assert_eq!(q.total, 3);
    assert!(!q.has_previous);
    assert!(q.has_next);
    assert_eq!(q.next_title.as_deref(), Some("Title b"));
    assert_eq!(q.mode, QueueMode::Sequential);

    let loads = env.bridge.load_count();
    env.session.next().unwrap();
    wait_for_load(&env.bridge, loads, "b.mkv");
    assert_eq!(env.bridge.load_count(), loads + 1);
    finish_open(&env, "b.mkv");
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("b"));
    assert_eq!(q.index, Some(1));
    assert!(q.has_previous && q.has_next);

    env.session.previous().unwrap();
    finish_open(&env, "a.mkv");
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("a")
    );

    env.session.jump("c").unwrap();
    finish_open(&env, "c.mkv");
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("c"));
    assert_eq!(q.index, Some(2));
    assert!(!q.has_next);

    // replace_queue keeps the current item playing without reloading.
    let loads = env.bridge.load_count();
    let (c2, _) = spill_queue_item(&env.dir, "c", 3);
    let (a2, _) = spill_queue_item(&env.dir, "a", 1);
    let (b2, _) = spill_queue_item(&env.dir, "b", 2);
    env.session.replace_queue(vec![c2, a2, b2]).unwrap();
    assert_eq!(
        env.bridge.load_count(),
        loads,
        "replace must not reload current"
    );
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("c"));
    assert_eq!(q.index, Some(0));
    assert_eq!(q.next_title.as_deref(), Some("Title a"));

    env.session.move_item("b", 0).unwrap();
    assert_eq!(env.bridge.load_count(), loads);
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.index, Some(1));
    assert_eq!(q.next_title.as_deref(), Some("Title a"));
    env.session.move_item("c", 2).unwrap();
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("c"));
    assert_eq!(q.index, Some(2));
    assert!(!q.has_next);
    env.session.close().unwrap();
}

#[test]
fn queue_repeat_modes_shuffle_seed_and_previous_history() {
    // RepeatOne restarts current from the beginning.
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, i as u64 + 1).0)
        .collect();
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_queue_mode(QueueMode::RepeatOne).unwrap();
    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    let loads = env.bridge.load_count();
    end_current(&env);
    assert!(replayed(&env), "{:?}", env.bridge.commands());
    assert_eq!(
        env.bridge.load_count(),
        loads,
        "repeat one must not reload the file"
    );
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("a")
    );
    env.session.close().unwrap();

    // RepeatAll wraps from last to first.
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, i as u64 + 1).0)
        .collect();
    env.session
        .open_queue(items, 1usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "b.mkv");
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("a")
    );
    env.session.close().unwrap();

    // Shuffle has no repeats in one cycle, is seedable, and previous follows
    // the actual played order.
    let run_shuffle = || {
        let env = test_env_with(|options| options.shuffle_seed = Some(12345));
        let items: Vec<QueueItem> = ["a", "b", "c", "d", "e"]
            .iter()
            .enumerate()
            .map(|(i, key)| spill_queue_item(&env.dir, key, i as u64 + 1).0)
            .collect();
        env.session
            .open_queue(items, 0usize, StartAt::Beginning, false)
            .unwrap();
        finish_open(&env, "a.mkv");
        env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
        let mut order = vec!["a".to_string()];
        for _ in 0..4 {
            env.session.next().unwrap();
            let key = env.session.state().queue.unwrap().current_key.unwrap();
            let filename = format!("{key}.mkv");
            finish_open(&env, &filename);
            order.push(key);
        }
        let mut sorted = order.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            5,
            "shuffle repeated within a cycle: {order:?}"
        );
        for expected in order.iter().rev().skip(1) {
            env.session.previous().unwrap();
            assert_eq!(
                env.session.state().queue.unwrap().current_key.as_deref(),
                Some(expected.as_str())
            );
        }
        env.session.close().unwrap();
        order
    };
    let first = run_shuffle();
    let second = run_shuffle();
    assert_eq!(first, second, "same seed must produce the same order");
}

#[test]
fn queue_auto_next_resume_rule_and_finished_at_end() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 501);
    let (b, _) = spill_queue_item(&env.dir, "b", 502);
    let (c, _) = spill_queue_item(&env.dir, "c", 503);
    // b has partial progress within 60s..90%; c is over 90%.
    env.store
        .inner
        .save(&ProgressSample {
            file_id: 502,
            position_ms: 120_000,
            duration_ms: Some(300_000),
            completed: false,
            urgent: false,
        })
        .unwrap();
    env.store
        .inner
        .save(&ProgressSample {
            file_id: 503,
            position_ms: 95_000,
            duration_ms: Some(100_000),
            completed: false,
            urgent: false,
        })
        .unwrap();
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    let load_b = env.bridge.last_load();
    assert!(load_b[1].ends_with("b.mkv"));
    assert!(
        load_b[4].contains("start=120.000"),
        "partial next should resume: {load_b:?}"
    );
    finish_open(&env, "b.mkv");
    end_current(&env);
    // Automatic starts are at least a second apart.
    assert!(wait_until(Duration::from_secs(30), || {
        env.clock.advance(Duration::from_secs(1));
        env.bridge.load_count() == 3
    }));
    let load_c = env.bridge.last_load();
    assert!(load_c[1].ends_with("c.mkv"));
    assert!(
        !load_c[4].contains("start="),
        "watched next should start from beginning: {load_c:?}"
    );
    finish_open(&env, "c.mkv");
    end_current(&env);
    assert!(
        wait_until(Duration::from_secs(30), || env
            .session
            .state()
            .queue
            .is_some_and(|q| q.finished)),
        "last item must mark the queue finished"
    );
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("c"));
    assert_eq!(env.bridge.load_count(), 3);
    env.session.close().unwrap();
}

#[test]
fn queue_item_error_stops_and_next_or_retry_continues() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 511);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 512);
    let (c, _) = spill_queue_item(&env.dir, "c", 513);
    b_resolver.fail.store(true, Ordering::SeqCst);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().open_error.is_some()
    }));
    let state = env.session.state();
    assert_eq!(
        state.open_error.as_ref().unwrap().category,
        crate::OpenErrorCategory::Unauthorized
    );
    assert_eq!(state.queue.unwrap().current_key.as_deref(), Some("b"));
    assert_eq!(env.bridge.load_count(), 1, "failed item must not auto-skip");
    // Retry re-resolves the same item; after clearing the failure it plays.
    b_resolver.fail.store(false, Ordering::SeqCst);
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    assert!(env.bridge.last_load()[1].ends_with("b.mkv"));
    assert_eq!(env.session.state().open_error, None);
    finish_open(&env, "b.mkv");
    // A failure on b again, but the user presses next to continue to c.
    b_resolver.fail.store(true, Ordering::SeqCst);
    env.session.next().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 3
    }));
    assert!(env.bridge.last_load()[1].ends_with("c.mkv"));
    env.session.close().unwrap();
}

#[test]
fn queue_after_pause_and_close_actions() {
    // Pause action
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 520 + i as u64).0)
        .collect();
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session
        .set_after_playback(AfterPlayback::Pause)
        .unwrap();
    end_current(&env);
    assert!(wait_until(Duration::from_secs(30), || env
        .session
        .state()
        .paused));
    let state = env.session.state();
    assert_eq!(env.bridge.load_count(), 1);
    assert!(!state.queue.unwrap().finished);
    env.session.close().unwrap();

    // Close action emits close_requested only.
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 530 + i as u64).0)
        .collect();
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session
        .set_after_playback(AfterPlayback::Close)
        .unwrap();
    end_current(&env);
    assert!(wait_until(Duration::from_secs(30), || env
        .session
        .state()
        .queue
        .is_some_and(|q| q.close_requested)));
    assert_eq!(env.bridge.load_count(), 1);
    let q = env.session.state().queue.unwrap();
    assert!(!q.finished);
    env.session.close().unwrap();
}

#[test]
fn queue_prefetch_caches_next_without_playing_and_invalidates() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 540);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 541);
    let (c, _) = spill_queue_item(&env.dir, "c", 542);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 10.0);
    assert_eq!(b_resolver.calls(), 0, "prefetch only near the end");
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || b_resolver.calls() == 1));
    assert_eq!(env.bridge.load_count(), 1, "prefetch must not play next");
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    assert!(env.bridge.last_load()[1].ends_with("b.mkv"));
    assert_eq!(b_resolver.calls(), 1, "prefetch result should be reused");
    finish_open(&env, "b.mkv");
    env.session.next().unwrap();
    finish_open(&env, "c.mkv");

    // Reordering invalidates the prefetched resolution.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 550);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 551);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || b_resolver.calls() == 1));
    env.session.move_item("b", 0).unwrap();
    env.session.move_item("b", 1).unwrap();
    env.session.next().unwrap();
    finish_open(&env, "b.mkv");
    assert_eq!(
        b_resolver.calls(),
        2,
        "invalidated prefetch must re-resolve"
    );
    env.session.close().unwrap();

    // Prefetch failure is silent and retried when the item actually plays.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 560);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 561);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    b_resolver.fail.store(true, Ordering::SeqCst);
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || b_resolver.calls() == 1));
    assert_eq!(env.session.state().open_error, None);
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().open_error.is_some()
    }));
    assert_eq!(
        b_resolver.calls(),
        2,
        "failed prefetch retried on transition"
    );
    env.session.close().unwrap();

    // Changing mode invalidates the prefetched resolution too.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 565);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 566);
    let (c, _) = spill_queue_item(&env.dir, "c", 567);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || b_resolver.calls() == 1));
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    env.session.next().unwrap();
    finish_open(&env, "b.mkv");
    assert_eq!(
        b_resolver.calls(),
        2,
        "mode change must invalidate prefetch"
    );

    // Jumping away discards the prefetch and jumping back re-resolves.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 568);
    let (b, b_resolver) = spill_queue_item(&env.dir, "b", 569);
    let (c, _) = spill_queue_item(&env.dir, "c", 570);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    assert!(wait_until(Duration::from_secs(2), || b_resolver.calls() == 1));
    env.session.jump("c").unwrap();
    finish_open(&env, "c.mkv");
    env.session.jump("b").unwrap();
    finish_open(&env, "b.mkv");
    assert_eq!(b_resolver.calls(), 2, "jump must invalidate prefetch");
    env.session.close().unwrap();
}

#[test]
fn queue_state_notifications_only_on_changes_and_sleep_throttled() {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let clock = Arc::new(ManualClock::new());
    let listener = Arc::new(CapturingListener::default());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    options.clock = clock.clone();
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    let items: Vec<QueueItem> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&dir, key, 590 + i as u64).0)
        .collect();
    session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    let entry = wait_for_load(&bridge, 0, "a.mkv");
    session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    session.test_wait_player_quiet();
    listener.states.lock().unwrap().clear();
    session.move_item("c", 0).unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        !listener.states.lock().unwrap().is_empty()
    }));
    let changes = listener.states.lock().unwrap().len();
    assert!(changes >= 1, "queue change must notify");
    assert_eq!(
        listener
            .states
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .queue
            .as_ref()
            .unwrap()
            .next_title
            .as_deref(),
        Some("Title b")
    );
    let before = listener.states.lock().unwrap().len();
    session.move_item("c", 0).unwrap();
    assert_eq!(
        listener.states.lock().unwrap().len(),
        before,
        "unchanged queue state must not notify"
    );
    session.set_sleep_timer(SleepTimer::Minutes(2)).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    listener.states.lock().unwrap().clear();
    for _ in 0..20 {
        clock.advance(Duration::from_millis(100));
        session.refresh_sleep_timer();
    }
    std::thread::sleep(Duration::from_millis(30));
    let sleep_updates = listener.states.lock().unwrap().len();
    assert!(
        sleep_updates <= 3,
        "sleep remaining notified more than once per second: {sleep_updates}"
    );
    session.close().unwrap();
}

#[test]
fn queue_randomized_interleaving_500_rounds() {
    let env = test_env();
    let keys = ["a", "b", "c", "d", "e"];
    let fail = Arc::new(AtomicBool::new(false));
    let file_id_for =
        |key: &str| -> u64 { keys.iter().position(|k| *k == key).unwrap() as u64 + 1 };
    let make_items = |env: &TestEnv, subset: &[String]| -> Vec<QueueItem> {
        subset
            .iter()
            .map(|key| fuzz_item(&env.dir, key, file_id_for(key), &fail))
            .collect()
    };
    let mut active_keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
    let mut rng = FuzzRng(0x1234_5678);
    for round in 0..600u32 {
        fail.store(false, Ordering::SeqCst);
        let action = rng.below(11);
        match action {
            0 => {
                let len = 1 + rng.below(keys.len() as u64) as usize;
                let start_key = format!("{}", (b'a' + (rng.below(5) as u8)) as char);
                active_keys = keys[..len].iter().map(|k| k.to_string()).collect();
                if !active_keys.contains(&start_key) {
                    active_keys[0] = start_key.clone();
                }
                let items = make_items(&env, &active_keys);
                let start = active_keys
                    .iter()
                    .position(|k| k == &start_key)
                    .unwrap_or(0);
                let before = env.bridge.load_count();
                env.session
                    .open_queue(items, start, StartAt::Beginning, false)
                    .unwrap();
                env.session.test_settle();
                assert!(wait_until(Duration::from_secs(2), || {
                    env.bridge.load_count() > before
                }));
                let url = env.bridge.last_load().get(1).cloned().unwrap_or_default();
                assert!(
                    url.ends_with(&format!("{start_key}.mkv")),
                    "round {round}: opened {url} instead of {start_key}"
                );
            }
            1 | 2 => {
                let before_key = env.session.state().queue.and_then(|q| q.current_key);
                let before_loads = env.bridge.load_count();
                if action == 1 {
                    let _ = env.session.next();
                    env.session.test_settle();
                } else {
                    let _ = env.session.previous();
                    env.session.test_settle();
                }
                let after_key = env.session.state().queue.and_then(|q| q.current_key);
                if after_key != before_key {
                    let key = after_key.unwrap_or_default();
                    assert!(wait_until(Duration::from_secs(2), || {
                        env.bridge.load_count() > before_loads
                    }));
                    let url = env.bridge.last_load().get(1).cloned().unwrap_or_default();
                    assert!(
                        url.ends_with(&format!("{key}.mkv")),
                        "round {round} action {action}: loaded {url} instead of {key}"
                    );
                }
            }
            3 => {
                if !active_keys.is_empty() {
                    let key = active_keys[rng.below(active_keys.len() as u64) as usize].clone();
                    let before_key = env.session.state().queue.and_then(|q| q.current_key);
                    let before_loads = env.bridge.load_count();
                    if env.session.jump(&key).is_ok() {
                        env.session.test_settle();
                        if before_key.as_deref() != Some(key.as_str()) {
                            assert!(wait_until(Duration::from_secs(2), || {
                                env.bridge.load_count() > before_loads
                            }));
                            let url = env.bridge.last_load().get(1).cloned().unwrap_or_default();
                            assert!(
                                url.ends_with(&format!("{key}.mkv")),
                                "round {round}: jump loaded {url} instead of {key}"
                            );
                        }
                    }
                }
            }
            4 => {
                let mut items = active_keys.clone();
                let idx = rng.below(items.len().max(1) as u64) as usize;
                if !items.is_empty() {
                    items.remove(idx.min(items.len() - 1));
                    if items.is_empty() {
                        items.push("a".into());
                    }
                }
                let _ = env.session.replace_queue(make_items(&env, &items));
                env.session.test_settle();
                active_keys = items;
            }
            5 => {
                if !active_keys.is_empty() {
                    let key = active_keys[rng.below(active_keys.len() as u64) as usize].clone();
                    let pos = rng.below(active_keys.len() as u64) as usize;
                    let _ = env.session.move_item(&key, pos);
                }
            }
            6 => {
                let _ = env.session.stop();
                env.session.test_settle();
                active_keys.clear();
            }
            7 => {
                let mode = match rng.below(4) {
                    0 => QueueMode::Sequential,
                    1 => QueueMode::RepeatOne,
                    2 => QueueMode::RepeatAll,
                    _ => QueueMode::Shuffle,
                };
                let _ = env.session.set_queue_mode(mode);
            }
            8 => {
                if env.session.state().queue.is_some() {
                    let entry = env.bridge.last_entry_id();
                    let _ = env
                        .session
                        .on_event(PlayerEvent::StartFile { entry_id: entry });
                    let _ = env.session.on_event(PlayerEvent::FileLoaded);
                    let _ = env.session.on_event(PlayerEvent::PlaybackRestart);
                    let _ = env.session.on_event(PlayerEvent::Seek);
                    let _ = env.session.on_event(PlayerEvent::PlaybackRestart);
                    record_property(&env.bridge, "time-pos", &PropertyValue::Double(1_000_000.0));
                    record_property(&env.bridge, "eof-reached", &PropertyValue::Flag(true));
                    env.session
                        .on_property_changed("time-pos", PropertyValue::Double(1_000_000.0))
                        .unwrap();
                    env.session
                        .on_property_changed("eof-reached", PropertyValue::Flag(true))
                        .unwrap();
                    env.session.test_wait_player_quiet();
                    record_property(&env.bridge, "eof-reached", &PropertyValue::Flag(false));
                    env.session
                        .on_property_changed("eof-reached", PropertyValue::Flag(false))
                        .unwrap();
                }
            }
            9 => {
                env.session
                    .test_fail_current_health_with(ErrorCategory::Unreachable);
                let _ = env.session.retry();
                env.session.test_settle();
            }
            _ => {
                let visible = env.session.state();
                if matches!(
                    visible.status,
                    PlaybackStatus::Opening
                        | PlaybackStatus::Loading
                        | PlaybackStatus::Error
                        | PlaybackStatus::Idle
                ) {
                    continue;
                }
                let entry = env.bridge.last_entry_id();
                let _ = env
                    .session
                    .on_event(PlayerEvent::StartFile { entry_id: entry });
                let _ = env.session.on_event(PlayerEvent::FileLoaded);
                let _ = env.session.on_event(PlayerEvent::PlaybackRestart);
                env.session.test_wait_player_quiet();
                let visible = env.session.state();
                if matches!(
                    visible.status,
                    PlaybackStatus::Opening
                        | PlaybackStatus::Loading
                        | PlaybackStatus::Error
                        | PlaybackStatus::Idle
                ) {
                    continue;
                }
                record_property(&env.bridge, "duration", &PropertyValue::Double(100.0));
                env.session
                    .on_property_changed("duration", PropertyValue::Double(100.0))
                    .unwrap();
                let position_sec = 5.0 + round as f64 * 0.1;
                let position_ms = (position_sec * 1000.0).round() as u64;
                record_property(
                    &env.bridge,
                    "time-pos",
                    &PropertyValue::Double(position_sec),
                );
                env.session
                    .on_property_changed("time-pos", PropertyValue::Double(position_sec))
                    .unwrap();
                env.session.pause().unwrap();
                env.session.flush().unwrap();
                if let Some(key) = env.session.state().queue.and_then(|q| q.current_key) {
                    let samples = env.store.saves();
                    for sample in samples
                        .iter()
                        .filter(|sample| sample.position_ms == position_ms)
                    {
                        assert_eq!(
                            sample.file_id,
                            file_id_for(&key),
                            "round {round}: progress {position_ms} attributed to wrong file (key {key}), last load {:?}",
                            env.bridge.last_load()
                        );
                    }
                }
            }
        }
        if let Some(q) = env.session.state().queue {
            if let Some(index) = q.index {
                assert!(index < q.total, "round {round}: index out of range");
            }
        }
        if round % 47 == 0 {
            let gated = Arc::new(GatedResolver::new(
                env.dir.path().join("slow.mkv"),
                "slow.mkv",
            ));
            let session = env.session.clone();
            let gated_thread = gated.clone();
            let opener = std::thread::spawn(move || {
                session.open_with_resolver(gated_thread, open_request_id(900))
            });
            assert!(wait_until(Duration::from_secs(30), || {
                gated.started.load(Ordering::SeqCst)
            }));
            let items = make_items(&env, &["a".to_string(), "b".to_string()]);
            let before = env.bridge.load_count();
            env.session
                .open_queue(items, 0usize, StartAt::Beginning, false)
                .unwrap();
            env.session.test_settle();
            let result = opener.join().unwrap();
            assert!(result.is_ok());
            assert!(wait_until(Duration::from_secs(2), || {
                gated.cancelled.load(Ordering::SeqCst)
            }));
            assert!(wait_until(Duration::from_secs(2), || {
                env.bridge.load_count() > before && env.bridge.last_load()[1].ends_with("a.mkv")
            }));
        }
    }
    env.session.close().unwrap();
}

#[test]
fn queue_navigation_without_target_does_not_cancel_active_open() {
    let env = test_env();
    let a_res = local_item_resolver(&env.dir, "a.mkv");
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let items = queue_with_resolvers(vec![("a", 750, a_res), ("b", 751, gated.clone())]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    let opener = {
        let session = env.session.clone();
        std::thread::spawn(move || session.next())
    };
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    // Current item is now the last item b; next() has no target.
    env.session.next().unwrap();
    assert!(!gated.cancelled.load(Ordering::SeqCst));
    assert!(env.session.jump("missing").is_err());
    assert!(!gated.cancelled.load(Ordering::SeqCst));
    let bad_items = Vec::new();
    assert!(env
        .session
        .open_queue(bad_items, 0usize, StartAt::Beginning, false)
        .is_err());
    assert!(!gated.cancelled.load(Ordering::SeqCst));
    let before = env.bridge.load_count();
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    let _ = wait_for_load(&env.bridge, before, "b.mkv");
    env.session.close().unwrap();
}

#[test]
fn shuffle_jump_move_and_replace_do_not_replay_this_cycle() {
    let items_for = |env: &TestEnv| -> Vec<QueueItem> {
        ["a", "b", "c", "d"]
            .iter()
            .enumerate()
            .map(|(i, key)| spill_queue_item(&env.dir, key, 760 + i as u64).0)
            .collect()
    };
    let env = test_env_with(|options| options.shuffle_seed = Some(777));
    env.session
        .open_queue(items_for(&env), 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
    env.session.jump("b").unwrap();
    finish_open(&env, "b.mkv");
    let mut seen = vec!["a".to_string(), "b".to_string()];
    for _ in 0..2 {
        env.session.next().unwrap();
        let key = env.session.state().queue.unwrap().current_key.unwrap();
        assert!(
            !seen.contains(&key),
            "jump replayed {key} in same cycle: {seen:?}"
        );
        seen.push(key.clone());
        finish_open(&env, &format!("{key}.mkv"));
    }
    env.session.close().unwrap();

    // move_item must keep played items played.
    let env = test_env_with(|options| options.shuffle_seed = Some(888));
    env.session
        .open_queue(items_for(&env), 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
    env.session.next().unwrap();
    let first = env.session.state().queue.unwrap().current_key.unwrap();
    finish_open(&env, &format!("{first}.mkv"));
    env.session.move_item("a", 3).unwrap();
    for _ in 0..2 {
        env.session.next().unwrap();
        let key = env.session.state().queue.unwrap().current_key.unwrap();
        assert!(
            key != "a" && key != first,
            "move_item replayed {key} in same cycle (first {first})"
        );
        finish_open(&env, &format!("{key}.mkv"));
    }
    env.session.close().unwrap();

    // replace_queue: existing played stay played, new items are unplayed.
    let env = test_env_with(|options| options.shuffle_seed = Some(999));
    env.session
        .open_queue(items_for(&env), 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
    env.session.next().unwrap();
    let first = env.session.state().queue.unwrap().current_key.unwrap();
    finish_open(&env, &format!("{first}.mkv"));
    let mut replaced = items_for(&env);
    replaced.push(spill_queue_item(&env.dir, "e", 764).0);
    env.session.replace_queue(replaced).unwrap();
    let mut next_seen = Vec::new();
    for _ in 0..3 {
        env.session.next().unwrap();
        let key = env.session.state().queue.unwrap().current_key.unwrap();
        assert!(
            key != "a" && key != first,
            "replace_queue replayed {key} in same cycle (first {first})"
        );
        next_seen.push(key.clone());
        finish_open(&env, &format!("{key}.mkv"));
    }
    assert!(next_seen.iter().any(|key| key == "e"));
    env.session.close().unwrap();
}

#[test]
fn replace_queue_without_current_uses_old_neighbours() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 770);
    let (b, _) = spill_queue_item(&env.dir, "b", 771);
    let (c, _) = spill_queue_item(&env.dir, "c", 772);
    env.session
        .open_queue(vec![a, b, c], 1usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "b.mkv");
    let (a2, _) = spill_queue_item(&env.dir, "a", 770);
    let (c2, _) = spill_queue_item(&env.dir, "c", 772);
    env.session.replace_queue(vec![a2, c2]).unwrap();
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key, None);
    assert!(q.has_next);
    env.session.next().unwrap();
    finish_open(&env, "c.mkv");
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("c")
    );
    env.session.close().unwrap();

    // previous uses the nearest surviving old predecessor.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 773);
    let (b, _) = spill_queue_item(&env.dir, "b", 774);
    let (c, _) = spill_queue_item(&env.dir, "c", 775);
    env.session
        .open_queue(vec![a, b, c], 1usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "b.mkv");
    let (a2, _) = spill_queue_item(&env.dir, "a", 773);
    let (c2, _) = spill_queue_item(&env.dir, "c", 775);
    env.session.replace_queue(vec![a2, c2]).unwrap();
    env.session.previous().unwrap();
    finish_open(&env, "a.mkv");
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("a")
    );
    env.session.close().unwrap();
}

#[test]
fn repeat_one_restarts_without_reload_and_does_not_prefetch() {
    let env = test_env();
    let (a, a_res) = spill_queue_item(&env.dir, "a", 780);
    let (b, b_res) = spill_queue_item(&env.dir, "b", 781);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    env.session.set_speed(1.5).unwrap();
    env.session
        .on_property_changed(
            "track-list",
            PropertyValue::Text(
                r#"[{"id":1,"type":"audio","selected":true},{"id":2,"type":"sub","external":true,"external-filename":"/tmp/a.srt","selected":true}]"#
                    .into(),
            ),
        )
        .unwrap();
    env.session.set_queue_mode(QueueMode::RepeatOne).unwrap();
    set_duration(&env, 300.0);
    set_time_pos(&env, 295.0);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(b_res.calls(), 0, "repeat one must not prefetch next");
    let loads = env.bridge.load_count();
    let calls = a_res.calls();
    end_current(&env);
    assert!(
        replayed(&env),
        "repeat one did not seek to start: {:?}",
        env.bridge.commands()
    );
    assert_eq!(
        env.bridge.load_count(),
        loads,
        "repeat one reloaded the file"
    );
    assert_eq!(a_res.calls(), calls);
    let state = env.session.state();
    assert_eq!(state.speed, 1.5);
    assert!(state.tracks.iter().any(|track| track.is_external));
    assert_ne!(state.status, PlaybackStatus::Ended);
    env.session.close().unwrap();
}

#[test]
fn stop_clears_queue_and_releases_sources() {
    let env = test_env();
    let path = env.dir.path().join("a.mkv");
    let resolver = Arc::new(TestResolver::local(path, "a.mkv"));
    let weak = Arc::downgrade(&resolver);
    let item = QueueItem {
        key: "a".into(),
        title: "Title a".into(),
        subtitle: None,
        file_id: Some(790),
        resolver,
    };
    env.session
        .open_queue(vec![item], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.stop().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().queue.is_none() && weak.upgrade().is_none()
    }));
    env.session.close().unwrap();
}

#[test]
fn repeat_all_single_item_restarts_without_reload() {
    let env = test_env();
    let (a, a_res) = spill_queue_item(&env.dir, "a", 781);
    env.session
        .open_queue(vec![a], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    let loads = env.bridge.load_count();
    let calls = a_res.calls();
    end_current(&env);
    assert!(replayed(&env), "{:?}", env.bridge.commands());
    assert_eq!(env.bridge.load_count(), loads);
    assert_eq!(a_res.calls(), calls);
    env.session.close().unwrap();
}

#[test]
fn removed_current_item_still_advances_finishes_and_restores_sleep_volume() {
    // Advancing to the old successor after current is removed.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 820);
    let (b, _) = spill_queue_item(&env.dir, "b", 821);
    let (c, _) = spill_queue_item(&env.dir, "c", 822);
    env.session
        .open_queue(vec![a, b, c], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    let (b2, _) = spill_queue_item(&env.dir, "b", 821);
    let (c2, _) = spill_queue_item(&env.dir, "c", 822);
    env.session.replace_queue(vec![b2, c2]).unwrap();
    assert_eq!(env.session.state().queue.unwrap().current_key, None);
    end_current(&env);
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge.load_count() == 2
    }));
    assert!(env.bridge.last_load()[1].ends_with("b.mkv"));
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("b")
    );
    env.session.close().unwrap();

    // No successor left: the queue finishes instead of silently stopping.
    let env = test_env();
    let a = spill_queue_item(&env.dir, "a", 823).0;
    let b = spill_queue_item(&env.dir, "b", 824).0;
    env.session
        .open_queue(vec![a, b], 1usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "b.mkv");
    let a2 = spill_queue_item(&env.dir, "a", 823).0;
    env.session.replace_queue(vec![a2]).unwrap();
    end_current(&env);
    assert!(wait_until(Duration::from_secs(30), || env
        .session
        .state()
        .queue
        .is_some_and(|q| q.finished)));
    let state = env.session.state();
    let q = state.queue.expect("queue remains");
    assert!(q.finished, "removed current at end must finish: {q:?}");
    assert_eq!(q.current_key, None);
    assert_eq!(env.bridge.load_count(), 1);
    env.session.close().unwrap();

    // End-of-item sleep still fires and restores faded volume.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 825);
    let (b, _) = spill_queue_item(&env.dir, "b", 826);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_sleep_timer(SleepTimer::EndOfItem).unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 99.5);
    assert!(
        wait_until(Duration::from_secs(30), || {
            env.bridge
                .double_props
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(name, _)| name == "volume")
                .is_some_and(|(_, value)| *value < 80.0)
        }),
        "volume did not fade: {:?}",
        env.bridge.double_props.lock().unwrap()
    );
    let b2 = spill_queue_item(&env.dir, "b", 826).0;
    env.session.replace_queue(vec![b2]).unwrap();
    end_current(&env);
    assert!(
        wait_until(Duration::from_secs(30), || {
            let state = env.session.state();
            state.paused && state.volume == 100.0
        }),
        "sleep timer did not pause: {:?}",
        env.session.state()
    );
    let state = env.session.state();
    assert_eq!(state.volume, 100.0, "faded volume not restored");
    assert_eq!(env.bridge.load_count(), 1, "sleep end must not auto-next");
    env.session.close().unwrap();
}

#[test]
fn previous_after_removing_current_picks_nearest_predecessor() {
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b", "c", "d"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 830 + i as u64).0)
        .collect();
    env.session
        .open_queue(items, 3usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "d.mkv");
    let kept: Vec<QueueItem> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 830 + i as u64).0)
        .collect();
    env.session.replace_queue(kept).unwrap();
    assert!(env.session.state().queue.unwrap().has_previous);
    env.session.previous().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("c.mkv"))
    }));
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("c")
    );
    env.session.close().unwrap();
}

#[test]
fn repeat_all_and_shuffle_removed_current_have_next() {
    // RepeatAll at the end wraps to the first remaining item.
    let env = test_env();
    let items: Vec<QueueItem> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 840 + i as u64).0)
        .collect();
    env.session
        .open_queue(items, 2usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "c.mkv");
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    let kept: Vec<QueueItem> = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 840 + i as u64).0)
        .collect();
    env.session.replace_queue(kept).unwrap();
    let q = env.session.state().queue.unwrap();
    assert!(
        q.has_next,
        "RepeatAll lost next after removing current: {q:?}"
    );
    env.session.next().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("a.mkv"))
    }));
    env.session.close().unwrap();

    // Shuffle picks from this cycle's unplayed items after current removal.
    let seed = (1..64u64)
        .find(|seed| {
            let mut queue = crate::core::order::QueueOrder::<QueueItem>::new(*seed);
            queue.set_mode(QueueMode::Shuffle);
            let items = vec![
                QueueItem {
                    key: "a".into(),
                    title: "a".into(),
                    subtitle: None,
                    file_id: None,
                    resolver: Arc::new(TestResolver::local(PathBuf::from("/tmp/a"), "a")),
                },
                QueueItem {
                    key: "b".into(),
                    title: "b".into(),
                    subtitle: None,
                    file_id: None,
                    resolver: Arc::new(TestResolver::local(PathBuf::from("/tmp/b"), "b")),
                },
                QueueItem {
                    key: "c".into(),
                    title: "c".into(),
                    subtitle: None,
                    file_id: None,
                    resolver: Arc::new(TestResolver::local(PathBuf::from("/tmp/c"), "c")),
                },
            ];
            let old = queue.open(items, 0);
            drop(old);
            queue.peek_next_key().as_deref() == Some("c")
        })
        .expect("seed selecting last item");
    let env = test_env_with(|options| options.shuffle_seed = Some(seed));
    let items: Vec<QueueItem> = ["a", "b", "c"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 850 + i as u64).0)
        .collect();
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
    env.session.next().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.session
            .state()
            .queue
            .as_ref()
            .and_then(|q| q.current_key.as_deref())
            == Some("c")
    }));
    finish_open(&env, "c.mkv");
    let kept: Vec<QueueItem> = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, key)| spill_queue_item(&env.dir, key, 850 + i as u64).0)
        .collect();
    env.session.replace_queue(kept).unwrap();
    let q = env.session.state().queue.unwrap();
    assert!(
        q.has_next,
        "shuffle lost unplayed next after removal: {q:?}"
    );
    env.session.next().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("b.mkv"))
    }));
    assert_eq!(
        env.session.state().queue.unwrap().current_key.as_deref(),
        Some("b")
    );
    env.session.close().unwrap();
}
