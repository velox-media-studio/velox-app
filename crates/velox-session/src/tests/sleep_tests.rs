use super::fakes::*;
use super::support::*;
use super::*;

#[test]
fn sleep_timer_counts_while_paused_fades_and_restores_volume() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 570);
    let (b, _) = spill_queue_item(&env.dir, "b", 571);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_volume(80.0).unwrap();
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    let state = env.session.state();
    assert_eq!(state.queue.unwrap().sleep_remaining_ms, Some(60_000));
    // Paused playback still counts down.
    env.session.pause().unwrap();
    env.clock.advance(Duration::from_secs(50));
    env.session.refresh_sleep_timer();
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.sleep_remaining_ms, Some(10_000));
    assert_eq!(q.sleep_timer, SleepTimer::Minutes(1));
    // Last ten seconds fade the volume.
    env.clock.advance(Duration::from_secs(5));
    env.session.refresh_sleep_timer();
    let last_volume = wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| {
        (v - 40.0).abs() < 0.5
    })
    .unwrap();
    assert!(
        (last_volume - 40.0).abs() < 0.5,
        "faded volume {last_volume}"
    );
    // Reaching the deadline pauses and restores the user's volume.
    env.clock.advance(Duration::from_secs(5));
    env.session.refresh_sleep_timer();
    let last_volume = wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| {
        (v - 80.0).abs() < 0.01
    })
    .unwrap();
    assert!(
        (last_volume - 80.0).abs() < 0.01,
        "restored volume {last_volume}"
    );
    let paused = env
        .bridge
        .bool_props
        .lock()
        .unwrap()
        .iter()
        .rev()
        .any(|(name, value)| name == "pause" && *value);
    assert!(paused);
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.sleep_timer, SleepTimer::Off);
    assert_eq!(q.sleep_remaining_ms, None);
    env.session.close().unwrap();
}

#[test]
fn sleep_end_of_item_pauses_without_auto_next() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 580);
    let (b, _) = spill_queue_item(&env.dir, "b", 581);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_volume(70.0).unwrap();
    env.session.set_sleep_timer(SleepTimer::EndOfItem).unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 95.0);
    env.session.refresh_sleep_timer();
    let faded = wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| {
        (v - 35.0).abs() < 0.5
    })
    .unwrap();
    assert!((faded - 35.0).abs() < 0.5, "faded={faded}");
    end_current(&env);
    assert_eq!(env.bridge.load_count(), 1);
    let restored = wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| {
        (v - 70.0).abs() < 0.01
    })
    .unwrap();
    assert!((restored - 70.0).abs() < 0.01, "restored={restored}");
    let state = env.session.state();
    let q = state.queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("a"));
    assert!(!q.finished);
    env.session.close().unwrap();
}

#[test]
fn sleep_fade_restores_when_leaving_last_ten_seconds_and_stop_cancels() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 730);
    let (b, _) = spill_queue_item(&env.dir, "b", 731);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_volume(80.0).unwrap();
    env.session.set_sleep_timer(SleepTimer::EndOfItem).unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 95.0);
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| (v
            - 40.0)
            .abs()
            < 0.5)
        .is_some_and(|v| (v - 40.0).abs() < 0.5)
    );
    // Seek back out of the last ten seconds: volume must be restored.
    set_time_pos(&env, 50.0);
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| (v
            - 80.0)
            .abs()
            < 0.01)
        .is_some_and(|v| (v - 80.0).abs() < 0.01),
        "volume stayed faded after seeking back: {:?}",
        last_double(&env.bridge, "volume")
    );
    // Fade again then switch to another item: volume restores.
    set_time_pos(&env, 96.0);
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| v < 80.0)
            .is_some_and(|v| v < 80.0)
    );
    set_time_pos(&env, 10.0);
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| (v
            - 80.0)
            .abs()
            < 0.01)
        .is_some_and(|v| (v - 80.0).abs() < 0.01)
    );

    // stop cancels the timer and restores volume.
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    env.session.set_volume(80.0).unwrap();
    env.session.set_volume(80.0).unwrap();
    env.clock.advance(Duration::from_secs(55));
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| v < 80.0)
            .is_some_and(|v| v < 80.0)
    );
    env.session.stop().unwrap();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| (v
            - 80.0)
            .abs()
            < 0.01)
        .is_some_and(|v| (v - 80.0).abs() < 0.01),
        "stop did not restore volume: {:?}",
        last_double(&env.bridge, "volume")
    );
    assert_eq!(env.session.state().queue.map(|q| q.sleep_timer), None);
    env.session.close().unwrap();
}

#[test]
fn sleep_fire_pauses_before_restoring_volume_and_pauses_next_opening() {
    // Pause happens before restoring volume.
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 740);
    let (b, _) = spill_queue_item(&env.dir, "b", 741);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_volume(70.0).unwrap();
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    env.clock.advance(Duration::from_secs(55));
    env.session.refresh_sleep_timer();
    assert!(wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| v < 70.0).is_some());
    env.clock.advance(Duration::from_secs(5));
    env.session.refresh_sleep_timer();
    assert!(
        wait_double(&env.bridge, "volume", Duration::from_secs(1), |v| (v
            - 70.0)
            .abs()
            < 0.01)
        .is_some()
    );
    assert!(wait_bool(&env.bridge, "pause", Duration::from_secs(1), |v| v).is_some());
    let log = env.bridge.log_entries();
    let pause_index = log
        .iter()
        .rposition(|entry| entry == "prop_bool:pause=true")
        .expect("pause recorded");
    let volume_index = log
        .iter()
        .rposition(|entry| entry.starts_with("prop_double:volume="))
        .expect("volume restore recorded");
    assert!(
        pause_index < volume_index,
        "volume restored before pausing: pause {pause_index}, volume {volume_index}"
    );
    env.session.close().unwrap();

    // Deadline fires while the next item is still opening: it opens paused.
    let env = test_env();
    let a_res = local_item_resolver(&env.dir, "a.mkv");
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("b.mkv"), "b.mkv"));
    let items = queue_with_resolvers(vec![("a", 742, a_res), ("b", 743, gated.clone())]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    let opener = {
        let session = env.session.clone();
        std::thread::spawn(move || session.next())
    };
    assert!(wait_until(Duration::from_secs(30), || {
        gated.started.load(Ordering::SeqCst)
    }));
    env.clock.advance(Duration::from_secs(60));
    env.session.refresh_sleep_timer();
    gated.release.notify_one();
    opener.join().unwrap().unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        env.bridge
            .last_load()
            .get(1)
            .is_some_and(|url| url.ends_with("b.mkv"))
    }));
    assert!(
        env.bridge.last_load()[4].contains("pause=yes"),
        "sleep deadline during opening did not pause new item: {:?}",
        env.bridge.last_load()
    );
    finish_open(&env, "b.mkv");
    assert!(env.session.state().paused);
    env.session.close().unwrap();
}

#[test]
fn sleep_ticker_does_not_run_without_timer_and_stops_when_cancelled() {
    let env = test_env();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        env.session.test_sleep_tick_count(),
        0,
        "no timer must mean no periodic wakeups"
    );
    env.session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    assert!(wait_until(Duration::from_secs(30), || {
        env.session.test_sleep_tick_count() > 0
    }));
    env.session.set_sleep_timer(SleepTimer::Off).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let count = env.session.test_sleep_tick_count();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(
        env.session.test_sleep_tick_count(),
        count,
        "ticker kept waking after timer was turned off"
    );
    env.session.close().unwrap();
}
