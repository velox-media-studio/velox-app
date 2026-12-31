//! Subtitles beside a file of a network source, and retrying one.

use super::fakes::*;
use super::hooks::seekable;
use super::support::*;
use super::*;
use crate::{PlaysOnItsOwn, ReadPace, SkipReason};

const MB: u64 = 1024 * 1024;

fn opened(
    env: &TestEnv,
    entries: Vec<CompanionEntry>,
    provider: FakeProvider,
) -> Arc<FakeProvider> {
    *provider.entries.lock().unwrap() = entries;
    let provider = Arc::new(provider);
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(900))
        .unwrap();
    finish_open(env, "Movie.mkv");
    provider
}

fn offers(env: &TestEnv) -> Vec<(String, SkipReason, Option<u64>)> {
    let mut offers: Vec<_> = env
        .session
        .companion_subtitle_offers()
        .into_iter()
        .map(|offer| {
            let subtitle = offer.subtitle;
            (subtitle.path, subtitle.reason, offer.downloaded_bytes)
        })
        .collect();
    offers.sort_by(|a, b| a.0.cmp(&b.0));
    offers
}

#[test]
fn network_subtitles_over_their_limit_are_listed_with_the_reason() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
    });
    let provider = opened(
        &env,
        vec![
            CompanionEntry::file_with_size("Movie.zh.srt", Some(10 * MB)),
            CompanionEntry::file_with_size("Movie.en.srt", Some(10 * MB + 1)),
            CompanionEntry::file_with_size("Movie.ja.sup", Some(1_000)),
        ],
        FakeProvider::new(Vec::new())
            .with_file("Movie.zh.srt", b"subtitle")
            .with_file("Movie.ja.sup", b"PG"),
    );
    wait_sub_adds(&env.bridge, 1, Duration::from_secs(10));
    assert!(wait_until(Duration::from_secs(10), || offers(&env).len() == 2));
    assert_eq!(
        offers(&env),
        [
            ("Movie.en.srt".into(), SkipReason::TooLarge, None),
            (
                "Movie.ja.sup".into(),
                SkipReason::LanguageNotPreferred,
                None
            ),
        ]
    );
    assert_eq!(provider.reads(), ["Movie.zh.srt"]);
    let limits = provider.limits.lock().unwrap().clone();
    assert_eq!(limits, [("Movie.zh.srt".to_string(), 10 * MB)]);
}

fn download(
    env: &TestEnv,
    path: &'static str,
) -> std::thread::JoinHandle<Result<(), SessionError>> {
    let session = Arc::clone(&env.session);
    std::thread::spawn(move || session.download_companion_subtitle(path))
}

fn picture_offer(env: &TestEnv, provider: FakeProvider) -> Arc<FakeProvider> {
    let provider = opened(
        env,
        vec![CompanionEntry::file_with_size("Movie.ja.sup", Some(1_000))],
        provider.with_file("Movie.ja.sup", b"PG"),
    );
    assert!(wait_until(Duration::from_secs(10), || offers(env).len() == 1));
    provider
}

#[test]
fn a_requested_subtitle_shows_progress_can_be_cancelled_and_is_selected() {
    let env = test_env();
    let provider = picture_offer(&env, FakeProvider::new(Vec::new()));
    provider.hang.store(true, Ordering::SeqCst);
    let asked = download(&env, "Movie.ja.sup");
    assert!(wait_until(Duration::from_secs(10), || offers(&env)[0]
        .2
        .is_some()));
    env.session
        .cancel_companion_download("Movie.ja.sup")
        .unwrap();
    assert!(matches!(
        asked.join().unwrap(),
        Err(SessionError::Cancelled)
    ));
    assert!(wait_until(Duration::from_secs(10), || offers(&env)[0]
        .2
        .is_none()));
    assert!(sub_adds(&env.bridge).is_empty());

    provider.hang.store(false, Ordering::SeqCst);
    provider
        .fail_paths
        .lock()
        .unwrap()
        .push("Movie.ja.sup".into());
    assert!(download(&env, "Movie.ja.sup").join().unwrap().is_err());
    assert_eq!(offers(&env).len(), 1, "still there to ask for again");

    provider.fail_paths.lock().unwrap().clear();
    download(&env, "Movie.ja.sup").join().unwrap().unwrap();
    let adds = sub_adds(&env.bridge);
    assert_eq!(adds.len(), 1);
    assert_eq!(adds[0][2], "select", "{adds:?}");
    assert!(offers(&env).is_empty());
}

#[test]
fn stopping_ends_a_requested_download_and_adds_nothing() {
    let env = test_env();
    let provider = picture_offer(&env, FakeProvider::new(Vec::new()));
    provider.hang.store(true, Ordering::SeqCst);
    let asked = download(&env, "Movie.ja.sup");
    assert!(wait_until(Duration::from_secs(10), || offers(&env)[0]
        .2
        .is_some()));
    env.session.stop().unwrap();
    assert!(asked.join().unwrap().is_err());
    assert!(wait_until(Duration::from_secs(10), || {
        provider.active.load(Ordering::SeqCst) == 0
    }));
    env.session.test_settle();
    assert!(sub_adds(&env.bridge).is_empty());
}

/// Reads one piece at a time, for ever, asking before each.
struct Paced(Arc<AtomicUsize>);

impl CompanionProvider for Paced {
    fn list_names<'a>(
        &'a self,
        _dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
        Box::pin(async { Ok(vec![CompanionEntry::file("Movie.en.srt")]) })
    }
    fn read_file<'a>(
        &'a self,
        _path: &'a str,
        _max: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn read_file_paced<'a>(
        &'a self,
        _path: &'a str,
        _max: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: ReadPace,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(async move {
            loop {
                pace.wait().await;
                progress(self.0.fetch_add(1, Ordering::SeqCst) as u64);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }
}

#[test]
fn a_subtitle_read_stands_aside_while_playback_needs_the_source() {
    let env = test_env();
    let pieces = Arc::new(AtomicUsize::new(0));
    let provider: Arc<dyn CompanionProvider> = Arc::new(Paced(Arc::clone(&pieces)));
    let path = env.dir.path().join("Movie.mkv");
    fs::write(&path, b"video").unwrap();
    let resolver = Arc::new(TestResolver {
        provider: Some(provider),
        ..TestResolver::local(path, "Movie.mkv")
    });
    env.session
        .open_with_resolver(resolver, open_request_id(901))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    set_buffered(&env, 20.0);
    let read = || pieces.load(Ordering::SeqCst);
    let goes_on = || {
        let before = read();
        wait_until(Duration::from_secs(10), || read() > before + 2)
    };
    let stands = || {
        // The piece under way may still finish.
        std::thread::sleep(Duration::from_millis(50));
        let before = read();
        std::thread::sleep(Duration::from_millis(100));
        read() == before
    };
    assert!(goes_on(), "reads while there is enough buffered");

    set_buffered(&env, 0.5);
    assert!(stands(), "no read while the buffer runs low");
    set_buffered(&env, 20.0);
    assert!(goes_on());

    set_duration(&env, 100.0);
    seekable(&env);
    env.session.seek_to(30_000, SeekMode::Exact).unwrap();
    assert!(stands(), "no read just after a seek");
    send_seek(&env);
    env.bridge.set_property_for_get("time-pos", "30");
    send_restart(&env);
    set_buffered(&env, 50.0);
    assert!(goes_on(), "reads again once the seek has landed");
    env.session.close().unwrap();
}

/// A network file that counts how it was asked for.
struct Network {
    source: Arc<FakeSource>,
    first: AtomicUsize,
    again: AtomicUsize,
    refuse: AtomicBool,
    hang: AtomicBool,
}

impl Network {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            source: Arc::new(FakeSource::new(vec![0u8; 4096])),
            first: AtomicUsize::new(0),
            again: AtomicUsize::new(0),
            refuse: AtomicBool::new(false),
            hang: AtomicBool::new(false),
        })
    }

    fn media(&self) -> ResolvedMedia {
        let location = MediaLocation::Source {
            source: self.source.clone(),
            filename: "remote.mkv".into(),
        };
        ResolvedMedia::new(location, "remote.mkv")
    }
}

impl MediaResolver for Network {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        self.first.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(self.media()) })
    }

    fn resolve_again<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            self.again.fetch_add(1, Ordering::SeqCst);
            if self.hang.load(Ordering::SeqCst) {
                cancel.cancelled().await;
                return Err(SessionError::Cancelled);
            }
            if self.refuse.load(Ordering::SeqCst) {
                return Err(SessionError::Protocol(ProtocolError::Unauthorized));
            }
            Ok(self.media())
        })
    }

    fn plays_on_its_own(&self) -> PlaysOnItsOwn {
        PlaysOnItsOwn::Always
    }
}

fn broken_off(env: &TestEnv) {
    let entry_id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
}

fn playing_a_list(env: &TestEnv) -> Arc<Network> {
    let file = Network::new();
    let items = queue_with_resolvers(vec![("a", 910, file.clone()), ("b", 911, Network::new())]);
    env.session
        .open_queue(items, 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(env, "remote.mkv");
    set_duration(env, 100.0);
    set_time_pos(env, 25.0);
    file
}

fn reaches(env: &TestEnv, status: PlaybackStatus) -> bool {
    wait_until(Duration::from_secs(10), || {
        env.session.state().status == status
    })
}

#[test]
fn a_retry_connects_again_once_and_keeps_what_was_chosen() {
    let env = test_env();
    let file = playing_a_list(&env);
    env.session.set_queue_mode(QueueMode::RepeatAll).unwrap();
    env.session
        .set_after_playback(AfterPlayback::Pause)
        .unwrap();
    env.session
        .set_sleep_timer(SleepTimer::Minutes(30))
        .unwrap();
    env.session.set_speed(1.5).unwrap();
    env.session.set_audio_delay(120).unwrap();
    env.session.set_subtitle_delay(250).unwrap();
    env.session.select_audio_track(2).unwrap();
    seekable(&env);
    env.session.set_loop_start(10_000).unwrap();
    env.session.set_loop_end(60_000).unwrap();
    env.session.test_settle();
    broken_off(&env);
    assert!(reaches(&env, PlaybackStatus::Error));

    let loads = env.bridge.load_count();
    env.session.retry().unwrap();
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        env.bridge.load_count() > loads
    }));
    env.session.test_settle();
    assert_eq!(file.again.load(Ordering::SeqCst), 1, "two taps, one retry");
    assert_eq!(env.bridge.load_count(), loads + 1);
    let options = env.bridge.last_load()[4].clone();
    for kept in [
        "start=25.000",
        "aid=2",
        "audio-delay=0.120",
        "sub-delay=0.250",
    ] {
        assert!(options.contains(kept), "{kept} is not in {options}");
    }
    let state = env.session.state();
    assert_eq!(state.speed, 1.5);
    assert_eq!(state.ab_loop.start_ms, Some(10_000));
    assert_eq!(state.ab_loop.end_ms, Some(60_000));
    let queue = state.queue.unwrap();
    assert_eq!(queue.mode, QueueMode::RepeatAll);
    assert_eq!(queue.after_playback, AfterPlayback::Pause);
    assert_eq!(queue.sleep_timer, SleepTimer::Minutes(30));
    assert_eq!(queue.current_key.as_deref(), Some("a"));
    assert_eq!(queue.total, 2);
}

#[test]
fn a_retry_the_source_refuses_fails_at_once_and_can_be_tried_again() {
    let env = test_env();
    let file = playing_a_list(&env);
    broken_off(&env);
    file.refuse.store(true, Ordering::SeqCst);
    let first = file.first.load(Ordering::SeqCst);
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        env.session.state().open_error.is_some()
    }));
    let error = env.session.state().open_error.unwrap();
    assert_eq!(error.category, OpenErrorCategory::Unauthorized);
    assert_eq!(file.again.load(Ordering::SeqCst), 1);
    assert_eq!(
        file.first.load(Ordering::SeqCst),
        first,
        "no second attempt"
    );

    file.refuse.store(false, Ordering::SeqCst);
    let loads = env.bridge.load_count();
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        env.bridge.load_count() > loads
    }));
    let options = env.bridge.last_load()[4].clone();
    assert!(options.contains("start=25.000"), "{options}");
}

#[test]
fn stopping_during_a_retry_loads_nothing() {
    let env = test_env();
    let file = playing_a_list(&env);
    broken_off(&env);
    file.hang.store(true, Ordering::SeqCst);
    let loads = env.bridge.load_count();
    env.session.retry().unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        file.again.load(Ordering::SeqCst) == 1
    }));
    env.session.retry().unwrap();
    assert!(
        !wait_until(Duration::from_millis(300), || {
            file.again.load(Ordering::SeqCst) > 1
        }),
        "a second tap starts nothing"
    );
    env.session.stop().unwrap();
    assert!(reaches(&env, PlaybackStatus::Idle));
    env.session.test_settle();
    assert_eq!(env.bridge.load_count(), loads);
}
