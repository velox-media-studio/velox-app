//! An app that calls things at the wrong moment, from the wrong place, or from
//! many threads at once.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use velox_player::{PlaybackStatus, SeekMode, SleepTimer};
use velox_protocol::source::BoxFuture;
use velox_session::{
    MediaLocation, MediaResolver, PlayerSession, QueueItem, ResolvedMedia, SessionError, StartAt,
};

use crate::harness::{request, wav, Player};

struct Local(PathBuf);

impl MediaResolver for Local {
    fn resolve<'a>(
        &'a self,
        _: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            Ok(ResolvedMedia::new(
                MediaLocation::LocalPath(self.0.clone()),
                "clip.wav",
            ))
        })
    }
}

/// Items "0", "1", "2" lasting 20, 30 and 40 seconds.
fn items(player: &Player) -> Vec<QueueItem> {
    (0..3u64)
        .map(|n| {
            let path = player.path(&format!("{n}.wav"));
            std::fs::write(&path, wav(20_000 + n * 10_000, 8_000, 1)).unwrap();
            QueueItem {
                key: n.to_string(),
                title: format!("t{n}"),
                subtitle: None,
                file_id: Some(n + 1),
                resolver: Arc::new(Local(path)),
            }
        })
        .collect()
}

/// Every control an app has, picked by number.
fn call(session: &PlayerSession, n: u64, items: &[QueueItem], path: &std::path::Path) {
    let key = (n / 100 % 3).to_string();
    let _ = match n % 24 {
        0 => session.play(),
        1 => session.pause(),
        2 => session.seek_to(n % 25_000, SeekMode::Exact),
        3 => session.set_speed(0.5 + (n % 4) as f64 * 0.5),
        4 => session.set_volume((n % 130) as f64),
        5 => session.set_muted(n.is_multiple_of(2)),
        6 => session.set_video_enabled(n.is_multiple_of(3)),
        7 => session.next(),
        8 => session.previous(),
        9 => session.jump(&key),
        10 => session.replace_queue(items[(n % 3) as usize..].to_vec()),
        11 => session.stop(),
        12 => session.retry(),
        13 => session.flush(),
        14 => session.on_background(),
        15 => session.on_foreground(),
        16 => {
            session.on_network_changed();
            Ok(())
        }
        17 => session
            .open_local(path, request(9, StartAt::Resume, false))
            .map(drop),
        18 => session
            .open_queue(items.to_vec(), 1, StartAt::Beginning, n.is_multiple_of(2))
            .map(drop),
        19 => session.set_sleep_timer(SleepTimer::EndOfItem),
        20 => session.set_audio_delay((n % 2000) as i64 - 1000),
        21 => session.move_item(&key, (n % 3) as usize),
        22 => session.get_property_string("time-pos").map(drop),
        _ => {
            let _ = session.state();
            Ok(())
        }
    };
}

/// Runs `work` on another thread and fails if it does not come back.
fn within(limit: Duration, what: &str, work: impl FnOnce() + Send + 'static) {
    let (done, finished) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        work();
        let _ = done.send(());
    });
    assert!(
        finished.recv_timeout(limit).is_ok(),
        "{what}: still running after {limit:?}, or it panicked"
    );
    thread.join().unwrap();
}

#[test]
fn every_call_after_close_is_harmless() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let items = items(&player);
    let path = player.path("0.wav");
    player
        .session
        .open_queue(items.clone(), 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(100);
    let session = Arc::clone(&player.session);
    within(Duration::from_secs(5), "close", move || {
        session.close().unwrap();
    });
    let calls = player.seen.calls.load(Ordering::SeqCst);
    let session = Arc::clone(&player.session);
    within(Duration::from_secs(5), "calls after close", move || {
        for n in 0..240 {
            call(&session, n, &items, &path);
        }
        let _ = session.close();
    });
    // Time for a late callback to show up.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(player.seen.calls.load(Ordering::SeqCst), calls);
}

fn from_a_listener(action: fn(&PlayerSession, &[QueueItem], &std::path::Path)) {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let items = items(&player);
    let path = player.path("2.wav");
    let fired = Arc::new(AtomicBool::new(false));
    let returned = Arc::new(AtomicBool::new(false));
    let (session, list) = (Arc::clone(&player.session), items.clone());
    let (once, after) = (Arc::clone(&fired), Arc::clone(&returned));
    *player.seen.hook.lock().unwrap() = Some(Arc::new(Box::new(move |state| {
        if state.status == PlaybackStatus::Playing && !once.swap(true, Ordering::SeqCst) {
            action(&session, &list, &path);
            after.store(true, Ordering::SeqCst);
        }
    })));
    player
        .session
        .open_queue(items, 0, StartAt::Beginning, false)
        .unwrap();
    let started = Instant::now();
    while !returned.load(Ordering::SeqCst) {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the call made from the listener did not return"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    *player.seen.hook.lock().unwrap() = None;
    let session = Arc::clone(&player.session);
    within(Duration::from_secs(5), "close afterwards", move || {
        session.close().unwrap();
    });
}

#[test]
fn stop_from_a_listener() {
    from_a_listener(|session, _, _| session.stop().unwrap());
}

#[test]
fn close_from_a_listener() {
    from_a_listener(|session, _, _| session.close().unwrap());
}

#[test]
fn next_from_a_listener() {
    from_a_listener(|session, _, _| session.next().unwrap());
}

#[test]
fn open_from_a_listener() {
    from_a_listener(|session, _, path| {
        session
            .open_local(path, request(9, StartAt::Beginning, false))
            .unwrap();
    });
}

/// `VELOX_ABUSE_SECS=30` for the long run.
#[test]
fn eight_threads_calling_anything() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let seconds = std::env::var("VELOX_ABUSE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let items = items(&player);
    let path = player.path("2.wav");
    let until = Instant::now() + Duration::from_secs(seconds);
    let threads: Vec<_> = (0..8u64)
        .map(|seed| {
            let session = Arc::clone(&player.session);
            let (items, path) = (items.clone(), path.clone());
            std::thread::spawn(move || {
                let mut n = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
                let mut slowest = Duration::ZERO;
                while Instant::now() < until {
                    n ^= n << 13;
                    n ^= n >> 7;
                    n ^= n << 17;
                    let started = Instant::now();
                    call(&session, n % 1_000_003, &items, &path);
                    slowest = slowest.max(started.elapsed());
                    std::thread::sleep(Duration::from_millis(n % 7));
                }
                slowest
            })
        })
        .collect();
    let started = Instant::now();
    while !threads.iter().all(|t| t.is_finished()) {
        assert!(
            started.elapsed() < Duration::from_secs(seconds + 10),
            "a call is stuck"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    for thread in threads {
        let slowest = thread.join().expect("no panic");
        assert!(slowest < Duration::from_secs(5), "a call took {slowest:?}");
    }
    // Still usable.
    player.session.set_speed(1.0).unwrap();
    player.session.set_sleep_timer(SleepTimer::Off).unwrap();
    player.session.set_video_enabled(true).unwrap();
    player
        .session
        .open_local(&path, request(9, StartAt::Beginning, false))
        .unwrap();
    player.wait("playing afterwards", |s| {
        s.status == PlaybackStatus::Playing && s.duration_ms == Some(40_000)
    });
}

/// 200 next, previous and jump as fast as they can be sent.
#[test]
fn only_the_last_of_many_quick_moves_plays() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    player
        .session
        .open_queue(items(&player), 0, StartAt::Beginning, false)
        .unwrap();
    player.playing_at(100);
    for target in 0..3usize {
        for n in 0..200u64 {
            let _ = match n % 3 {
                0 => player.session.next(),
                1 => player.session.previous(),
                _ => player.session.jump((n % 2).to_string()),
            };
        }
        player.session.jump(target.to_string()).unwrap();
        let length = 20_000 + target as u64 * 10_000;
        let state = player.wait("the last one", |s| {
            s.status == PlaybackStatus::Playing && s.duration_ms == Some(length)
        });
        assert_eq!(state.queue.unwrap().index, Some(target));
        let playing = player.property("path");
        assert!(playing.ends_with(&format!("{target}.wav")), "{playing}");
        // It stays: nothing sent earlier takes over later.
        player.playing_at(state.position_ms + 700);
        assert_eq!(player.session.state().duration_ms, Some(length));
    }
}

/// The app lets go of the session while a file is still opening.
#[test]
fn dropping_while_opening() {
    let Some(library) = crate::mpv::require_libmpv() else {
        return;
    };
    let dir = crate::mpv::TestDir::new("drop");
    let path = dir.path().join("clip.wav");
    std::fs::write(&path, wav(5_000, 8_000, 1)).unwrap();
    for round in 0..20u64 {
        let mpv = Arc::new(crate::mpv::RealMpvBridge::new(&library).expect("libmpv"));
        let seen = Arc::new(crate::harness::Seen::default());
        let session = PlayerSession::with_options(
            Arc::clone(&mpv) as _,
            Arc::clone(&seen) as _,
            velox_session::SessionOptions::new(
                velox_player::PlayerConfig::for_platform(velox_player::PlayerPlatform::Linux),
                dir.path().join("cache"),
            ),
        )
        .unwrap();
        session
            .open_local(&path, request(1, StartAt::Beginning, false))
            .unwrap();
        std::thread::sleep(Duration::from_millis(round % 5));
        within(Duration::from_secs(5), "drop", move || drop(session));
        // It closes on another thread; then it has to be quiet.
        std::thread::sleep(Duration::from_millis(200));
        let calls = seen.calls.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(seen.calls.load(Ordering::SeqCst), calls, "round {round}");
        mpv.quit();
    }
}

#[cfg(unix)]
fn open_files() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}

#[cfg(unix)]
fn ps(args: &[&str]) -> String {
    let out = std::process::Command::new("ps")
        .args(args)
        .arg(std::process::id().to_string())
        .output()
        .expect("ps");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Run alone: other tests in the process would be counted too.
#[cfg(unix)]
#[test]
#[ignore = "counts the whole process: run alone, with --include-ignored --exact"]
fn two_hundred_sessions_leave_nothing_behind() {
    let threads = || {
        if cfg!(target_os = "linux") {
            std::fs::read_dir("/proc/self/task").unwrap().count()
        } else {
            ps(&["-M", "-p"]).lines().count() - 1
        }
    };
    let memory_kb = || ps(&["-o", "rss=", "-p"]).trim().parse::<u64>().unwrap();
    let cycle = || {
        let Some(player) = Player::with(|_| {}) else {
            return false;
        };
        let path = player.path("clip.wav");
        std::fs::write(&path, wav(3_000, 8_000, 1)).unwrap();
        player
            .session
            .open_local(&path, request(1, StartAt::Beginning, false))
            .unwrap();
        player.playing_at(0);
        true
    };
    // The first ones start runtimes and load libraries that stay.
    for _ in 0..5 {
        if !cycle() {
            return;
        }
    }
    let start = (threads(), open_files(), memory_kb());
    println!(
        "after 5: threads={} files={} rss={}KB",
        start.0, start.1, start.2
    );
    for n in 1..=200 {
        cycle();
        if n % 50 == 0 {
            println!(
                "after {n} more: threads={} files={} rss={}KB",
                threads(),
                open_files(),
                memory_kb()
            );
        }
    }
    assert!(threads() <= start.0 + 2, "threads grew");
    assert!(open_files() <= start.1 + 2, "open files grew");
}
