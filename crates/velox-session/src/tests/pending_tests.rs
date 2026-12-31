//! Claimed opens, what lives as long as the current media, and `open_id`.

use super::support::*;
use super::*;
use crate::PlayerSession;
use crate::{MediaHold, MediaLocation, MediaResolver, PlayingMark, ResolvedMedia, SessionError};

struct Once(Mutex<Option<ResolvedMedia>>);

impl MediaResolver for Once {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let ready = self.0.lock().unwrap().take();
        Box::pin(async move { ready.ok_or(SessionError::Cancelled) })
    }
}

/// Counts how often a hold was dropped.
struct Probe(Arc<AtomicUsize>);

impl Drop for Probe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn probe() -> (Arc<AtomicUsize>, MediaHold) {
    let dropped = Arc::new(AtomicUsize::new(0));
    let hold: MediaHold = Box::new(Probe(Arc::clone(&dropped)));
    (dropped, hold)
}

fn local(path: &Path, hold: MediaHold) -> Arc<Once> {
    let media = ResolvedMedia::new(MediaLocation::LocalPath(path.to_path_buf()), "held.mkv");
    Arc::new(Once(Mutex::new(Some(media.with_hold(hold)))))
}

fn count(value: &AtomicUsize) -> usize {
    value.load(Ordering::SeqCst)
}

fn dropped_in_time(dropped: &AtomicUsize) -> bool {
    wait_until(Duration::from_secs(2), || count(dropped) == 1)
}

#[test]
fn every_explicit_open_gets_a_new_open_id_and_stop_shows_none() {
    let env = test_env();
    let path = env.dir.path().join("same.mkv");
    for expected in 1..=5 {
        let open_id = env
            .session
            .open_local(&path, OpenRequest::default())
            .unwrap();
        assert_eq!(open_id, expected);
        assert_eq!(env.session.state().open_id, expected);
    }
    env.session.stop().unwrap();
    assert_eq!(env.session.state().open_id, 0);
}

#[test]
fn a_claimed_open_never_loads_after_a_later_operation() {
    for action in ["open", "claim", "stop", "close"] {
        let env = test_env();
        let pending = env.session.begin_open().unwrap();
        let cancel = pending.cancellation();
        match action {
            "open" => {
                let next = env.dir.path().join("later.mkv");
                env.session
                    .open_local(next, OpenRequest::default())
                    .unwrap();
                env.session.test_settle();
            }
            "claim" => drop(env.session.begin_open().unwrap()),
            "stop" => env.session.stop().unwrap(),
            _ => env.session.close().unwrap(),
        }
        assert!(cancel.is_cancelled(), "{action}");
        let loads = env.bridge.load_count();
        let (dropped, hold) = probe();
        let resolver = local(&env.dir.path().join("first.mkv"), hold);
        let result = env
            .session
            .open_pending(pending, resolver, OpenRequest::default());
        assert!(matches!(result, Err(SessionError::Cancelled)), "{action}");
        assert_eq!(env.bridge.load_count(), loads, "{action}");
        assert_eq!(count(&dropped), 1, "{action}");
    }
}

#[test]
fn a_hold_lasts_as_long_as_its_media_is_current() {
    for action in ["open", "stop", "close", "drop"] {
        let env = test_env();
        let (dropped, hold) = probe();
        let resolver = local(&env.dir.path().join("held.mkv"), hold);
        let pending = env.session.begin_open().unwrap();
        let first = env
            .session
            .open_pending(pending, resolver, OpenRequest::default())
            .unwrap();
        assert_eq!(env.bridge.load_count(), 1, "returns once loading");
        // Waiting for the next open leaves the playing media alone.
        drop(env.session.begin_open().unwrap());
        env.session.pause().unwrap();
        assert_eq!(count(&dropped), 0, "{action}");
        match action {
            "open" => {
                let next = env.dir.path().join("next.mkv");
                let next = env
                    .session
                    .open_local(next, OpenRequest::default())
                    .unwrap();
                assert_eq!(next, first + 1);
            }
            "stop" => env.session.stop().unwrap(),
            "close" => env.session.close().unwrap(),
            _ => {}
        }
        // Given up before the call returns, not some time after.
        assert_eq!(count(&dropped), usize::from(action != "drop"), "{action}");
        drop(env);
        assert!(dropped_in_time(&dropped), "{action}");
    }
}

#[test]
fn a_refused_load_fails_the_open_and_gives_up_the_hold() {
    let env = test_env();
    env.bridge.fail_next_load();
    let (dropped, hold) = probe();
    let resolver = local(&env.dir.path().join("refused.mkv"), hold);
    let pending = env.session.begin_open().unwrap();
    let result = env
        .session
        .open_pending(pending, resolver, OpenRequest::default());
    assert!(result.is_err(), "{result:?}");
    assert!(dropped_in_time(&dropped));
}

#[test]
fn a_playing_mark_is_held_only_while_the_media_can_play() {
    let env = test_env();
    let marks = Arc::new(AtomicUsize::new(0));
    let released = Arc::new(AtomicUsize::new(0));
    let (made, gone) = (Arc::clone(&marks), Arc::clone(&released));
    let mark: PlayingMark = Box::new(move || {
        made.fetch_add(1, Ordering::SeqCst);
        Box::new(Probe(Arc::clone(&gone)))
    });
    let path = env.dir.path().join("marked.mkv");
    let media = ResolvedMedia::new(MediaLocation::LocalPath(path), "marked.mkv");
    let resolver = Arc::new(Once(Mutex::new(Some(media.with_playing_mark(mark)))));
    let pending = env.session.begin_open().unwrap();
    env.session
        .open_pending(pending, resolver, OpenRequest::default())
        .unwrap();
    assert_eq!((count(&marks), count(&released)), (1, 0));
    fail_playback(&env.session, env.bridge.last_entry_id());
    assert_eq!((count(&marks), count(&released)), (1, 1));
    env.session.retry().unwrap();
    assert_eq!((count(&marks), count(&released)), (2, 1));
    env.session.stop().unwrap();
    assert_eq!((count(&marks), count(&released)), (2, 2));
}

fn fail_playback(session: &Arc<PlayerSession>, entry_id: i64) {
    session
        .on_event(PlayerEvent::StartFile { entry_id })
        .unwrap();
    session
        .on_event(PlayerEvent::EndFile {
            entry_id,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
}
