//! What the watch of a playback is told: this is what reports it to a media
//! server.

use super::fakes::*;
use super::support::*;
use super::*;

type Log = Arc<Mutex<Vec<String>>>;

struct Watch {
    key: &'static str,
    log: Log,
}

impl PlaybackWatch for Watch {
    fn at(&mut self, position_ms: u64, paused: bool) {
        let state = if paused { "paused" } else { "playing" };
        let line = format!("{} {position_ms} {state}", self.key);
        let mut log = self.log.lock().unwrap();
        if log.last() != Some(&line) {
            log.push(line);
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.log.lock().unwrap().push(format!("{} end", self.key));
    }
}

struct Resolver {
    key: &'static str,
    path: PathBuf,
    log: Option<Log>,
}

impl MediaResolver for Resolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let mut media = ResolvedMedia::new(
            MediaLocation::LocalPath(self.path.clone()),
            format!("{}.mkv", self.key),
        );
        if let Some(log) = self.log.clone() {
            let key = self.key;
            media = media.with_watch(Box::new(move || {
                log.lock().unwrap().push(format!("{key} start"));
                Box::new(Watch {
                    key,
                    log: Arc::clone(&log),
                })
            }));
        }
        Box::pin(async move { Ok(media) })
    }
}

fn item(env: &TestEnv, key: &'static str, log: Option<&Log>) -> QueueItem {
    let path = env.dir.path().join(format!("{key}.mkv"));
    fs::write(&path, b"x").unwrap();
    QueueItem {
        key: key.to_string(),
        title: key.to_string(),
        subtitle: None,
        file_id: None,
        resolver: Arc::new(Resolver {
            key,
            path,
            log: log.cloned(),
        }),
    }
}

fn last(log: &Log) -> String {
    log.lock().unwrap().last().cloned().unwrap_or_default()
}

fn waits_for(log: &Log, line: &str) {
    assert!(
        wait_until(Duration::from_secs(2), || last(log) == line),
        "waiting for {line}: {:?}",
        log.lock().unwrap()
    );
}

#[test]
fn the_watch_hears_open_position_pause_seek_and_close() {
    let env = test_env();
    let log = Log::default();
    let a = item(&env, "a", Some(&log));
    env.session
        .open_queue(vec![a], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    assert_eq!(log.lock().unwrap().first().unwrap(), "a start");

    set_time_pos(&env, 5.0);
    waits_for(&log, "a 5000 playing");
    env.session.pause().unwrap();
    waits_for(&log, "a 5000 paused");
    env.session.play().unwrap();
    waits_for(&log, "a 5000 playing");

    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    env.session.seek_to(30_000, SeekMode::Fast).unwrap();
    send_seek(&env);
    env.bridge.set_property_for_get("time-pos", "30");
    send_restart(&env);
    waits_for(&log, "a 30000 playing");

    env.session.close().unwrap();
    waits_for(&log, "a end");
    let log = log.lock().unwrap();
    assert_eq!(log.iter().filter(|line| *line == "a start").count(), 1);
    assert_eq!(log.iter().filter(|line| *line == "a end").count(), 1);
}

#[test]
fn the_next_item_starts_after_the_one_before_it_ended() {
    let env = test_env();
    let log = Log::default();
    let a = item(&env, "a", Some(&log));
    let b = item(&env, "b", Some(&log));
    let plain = item(&env, "c", None);
    env.session
        .open_queue(vec![a, b, plain], 0usize, StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "a.mkv");
    set_time_pos(&env, 5.0);
    waits_for(&log, "a 5000 playing");

    let loads = env.bridge.load_count();
    env.session.next().unwrap();
    wait_for_load(&env.bridge, loads, "b.mkv");
    finish_open(&env, "b.mkv");
    set_time_pos(&env, 7.0);
    waits_for(&log, "b 7000 playing");
    {
        let log = log.lock().unwrap();
        let at = |line: &str| log.iter().position(|entry| entry == line).unwrap();
        assert!(at("a end") < at("b start"), "{log:?}");
    }

    // Media without a watch is nobody's business.
    let loads = env.bridge.load_count();
    env.session.next().unwrap();
    wait_for_load(&env.bridge, loads, "c.mkv");
    finish_open(&env, "c.mkv");
    waits_for(&log, "b end");
    let before = log.lock().unwrap().len();
    set_time_pos(&env, 9.0);
    env.session.pause().unwrap();
    env.session.close().unwrap();
    env.session.test_wait_player_quiet();
    assert_eq!(log.lock().unwrap().len(), before);
}
