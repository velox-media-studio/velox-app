//! What happens between two items and at the end of the queue: the sleep timer,
//! pause, replay, and queue edits.

use super::fakes::*;
use super::hooks::*;
use super::support::*;
use super::*;

/// Progress store that runs a callback while the session looks up where the
/// next item should start, i.e. between "item ended" and "next item opening".
struct LookupHookStore {
    inner: InMemoryProgressStore,
    hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl ProgressStore for LookupHookStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        let hook = self.hook.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        self.inner.resume_position(file_id)
    }
    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.inner.save(sample)
    }
}

fn between_items(
    action: impl FnOnce(&PlayerSession, &ManualClock) + Send + 'static,
    timer: Option<SleepTimer>,
) -> (String, SleepTimer) {
    let store = Arc::new(LookupHookStore {
        inner: InMemoryProgressStore::new(),
        hook: Mutex::new(None),
    });
    let store_option = store.clone();
    let env = test_env_with(|options| options.progress_store = store_option);
    let (a, _) = spill_queue_item(&env.dir, "a", 9040);
    let (b, _) = spill_queue_item(&env.dir, "b", 9041);
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    if let Some(timer) = timer {
        env.session.set_sleep_timer(timer).unwrap();
    }
    let weak = Arc::downgrade(&env.session);
    let clock = env.clock.clone();
    *store.hook.lock().unwrap() = Some(Box::new(move || {
        let session = weak.upgrade().unwrap();
        action(&session, &clock);
    }));
    reach_eof(&env, 100.0);
    assert!(wait_until(Duration::from_secs(3), || env
        .bridge
        .last_load()
        .get(1)
        .is_some_and(|url| url.ends_with("b.mkv"))));
    finish_open(&env, "b.mkv");
    let options = env.bridge.last_load()[4].clone();
    let timer = env.session.state().queue.unwrap().sleep_timer;
    let paused = env.session.state().paused;
    env.session.close().unwrap();
    (format!("{options}; paused={paused}"), timer)
}

#[test]
fn sleep_timer_firing_between_two_items_must_stop_the_next_item() {
    let (options, timer) = between_items(
        |session, clock| {
            clock.advance(Duration::from_secs(60));
            session.refresh_sleep_timer();
        },
        Some(SleepTimer::Minutes(1)),
    );
    assert_eq!(timer, SleepTimer::Off, "timer has fired");
    assert!(
        options.contains("paused=true"),
        "the timer fired but the next item plays on: {options}"
    );
}

#[test]
fn pause_between_two_items_must_apply_to_the_next_item() {
    let (options, _) = between_items(|session, _| session.pause().unwrap(), None);
    assert!(
        options.contains("paused=true"),
        "the user paused but the next item plays: {options}"
    );
}

#[test]
fn replayed_item_must_clear_finished_and_still_run_end_of_item_timer() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 9050);
    env.session
        .open_queue(vec![a], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    seekable(&env);
    env.session.set_volume(80.0).unwrap();
    set_duration(&env, 100.0);
    reach_eof(&env, 100.0);
    assert!(env.session.state().queue.unwrap().finished);
    replay_from_start(&env);
    let finished_while_playing = env.session.state().queue.unwrap().finished;
    env.session.set_sleep_timer(SleepTimer::EndOfItem).unwrap();
    set_time_pos(&env, 95.0);
    reach_eof(&env, 100.0);
    let queue = env.session.state().queue.unwrap();
    let volume = last_double(&env.bridge, "volume").unwrap();
    env.session.close().unwrap();
    assert!(
        !finished_while_playing && queue.sleep_timer == SleepTimer::Off && volume == 80.0,
        "finished while playing={finished_while_playing}, timer after the end={:?}, \
         volume={volume} (user set 80)",
        queue.sleep_timer
    );
}

#[test]
fn items_added_after_the_end_must_play_after_a_replay() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 9055);
    let (b, _) = spill_queue_item(&env.dir, "b", 9056);
    env.session
        .open_queue(vec![a.clone()], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    seekable(&env);
    set_duration(&env, 100.0);
    reach_eof(&env, 100.0);
    env.session.replace_queue(vec![a, b]).unwrap();
    replay_from_start(&env);
    reach_eof(&env, 100.0);
    let advanced = wait_until(Duration::from_secs(2), || env.bridge.load_count() == 2);
    let state = env.session.state();
    env.session.close().unwrap();
    assert!(
        advanced,
        "b was never opened: status={:?} queue={:?}",
        state.status, state.queue
    );
}

#[test]
fn cancelling_the_timer_during_the_fade_must_not_leave_the_volume_low() {
    let dir = TempDir::new();
    let bridge = Arc::new(HookBridge::new());
    let clock = Arc::new(ManualClock::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.clock = clock.clone();
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.inner.connect(&session);
    session
        .open_local(dir.path().join("a.mkv"), open_request_id(9060))
        .unwrap();
    let id = bridge.inner.last_entry_id();
    session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session.set_volume(80.0).unwrap();
    session.set_sleep_timer(SleepTimer::Minutes(1)).unwrap();
    // Hold the fade's volume write right before it reaches the player.
    let (reached_tx, reached_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let reached_tx = Mutex::new(Some(reached_tx));
    let go_rx = Mutex::new(go_rx);
    *bridge.double_hook.lock().unwrap() = Some(Arc::new(move |name, value| {
        if name == "volume" && value < 79.0 {
            if let Some(tx) = reached_tx.lock().unwrap().take() {
                tx.send(()).unwrap();
                let _ = go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10));
            }
        }
    }));
    clock.advance(Duration::from_secs(58));
    // Whichever of the ticker or this thread gets there first is held.
    let fader = {
        let session = session.clone();
        std::thread::spawn(move || session.refresh_sleep_timer())
    };
    reached_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    session.set_sleep_timer(SleepTimer::Off).unwrap();
    go_tx.send(()).unwrap();
    fader.join().unwrap();
    std::thread::sleep(Duration::from_millis(600));
    let volume = last_double(&bridge.inner, "volume").unwrap();
    session.close().unwrap();
    assert_eq!(volume, 80.0, "timer is off but the volume stays faded");
}

#[test]
fn editing_the_queue_while_advancing_must_not_stall_playback() {
    let (env, listener) = env_with_listener(|_| {});
    let (a, _) = spill_queue_item(&env.dir, "a", 9070);
    let (b, _) = spill_queue_item(&env.dir, "b", 9071);
    let (c, _) = spill_queue_item(&env.dir, "c", 9072);
    let items = vec![a.clone(), b.clone(), c];
    env.session
        .open_queue(vec![a, b], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    // The UI appends more episodes as soon as it hears that b is current.
    listener.on_state(move |session, state| {
        if state.queue.as_ref().and_then(|q| q.current_key.as_deref()) != Some("b") {
            return false;
        }
        session.replace_queue(items.clone()).unwrap();
        true
    });
    reach_eof(&env, 100.0);
    let advanced = wait_until(Duration::from_secs(3), || env.bridge.load_count() == 2);
    let state = env.session.state();
    release(&listener);
    env.session.close().unwrap();
    assert!(
        advanced,
        "queue shows {:?} as current but it was never opened; status={:?}",
        state.queue.and_then(|q| q.current_key),
        state.status
    );
}

#[test]
fn shuffle_must_play_the_only_item_left_after_removing_the_current_one() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 9090);
    let (b, _) = spill_queue_item(&env.dir, "b", 9091);
    env.session.set_queue_mode(QueueMode::Shuffle).unwrap();
    env.session
        .open_queue(vec![a, b.clone()], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_duration(&env, 100.0);
    env.session.replace_queue(vec![b]).unwrap();
    let has_next = env.session.state().queue.unwrap().has_next;
    reach_eof(&env, 100.0);
    let advanced = wait_until(Duration::from_secs(2), || env.bridge.load_count() == 2);
    env.session.close().unwrap();
    assert!(
        has_next && advanced,
        "b was never played: has_next={has_next}, opened={advanced}"
    );
}

#[test]
fn removing_the_current_item_while_it_opens_must_still_advance_at_its_end() {
    let env = test_env();
    let gated = Arc::new(GatedResolver::new(env.dir.path().join("a.mkv"), "a.mkv"));
    let gate = gated.release.clone();
    let started = gated.started.clone();
    let (b, _) = spill_queue_item(&env.dir, "b", 9101);
    let mut items = queue_with_resolvers(vec![("a", 9100, gated)]);
    items.push(b.clone());
    let opener = {
        let session = env.session.clone();
        std::thread::spawn(move || {
            session
                .open_queue(items, 0usize, StartAt::Beginning, false)
                .unwrap();
        })
    };
    assert!(wait_until(Duration::from_secs(5), || started.load(Ordering::SeqCst)));
    env.session.replace_queue(vec![b]).unwrap();
    gate.notify_one();
    opener.join().unwrap();
    finish_open(&env, "a.mkv");
    env.session.set_volume(80.0).unwrap();
    set_duration(&env, 100.0);
    reach_eof(&env, 100.0);
    let advanced = wait_until(Duration::from_secs(2), || env.bridge.load_count() == 2);
    let state = env.session.state();
    env.session.close().unwrap();
    assert!(
        advanced,
        "b was never opened: status={:?} queue={:?}",
        state.status, state.queue
    );
}
