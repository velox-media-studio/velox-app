//! Where a file resumes, with the real player, files and database, also when
//! the process is killed or the database cannot be written.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use tokio::task::block_in_place;

use velox_player::MpvBridge;
use velox_storage::VeloxDatabase;

use super::mpv::{require_libmpv, RealMpvBridge};
use super::real_playback::{Events, Mpv, Silent};
use super::*;
use crate::{
    default_player_config, FfiPlaybackStatus, FfiPlayerPlatform, FfiPlayerSession, FfiPlayerState,
    FfiSeekMode, FfiStartAt,
};

/// Different lengths, so a mixed-up record shows.
const FILES: [(&str, u32); 3] = [("a.mkv", 600_000), ("b.mkv", 660_000), ("c.mkv", 720_000)];

/// Ten minutes and more of silence; the shared helper stops at nine.
fn write_long_wav(path: &Path, ms: u32) {
    let len = ms / 1000 * 16_000;
    let mut bytes = Vec::with_capacity(44 + len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    // PCM, mono, 8000 samples a second, 16 bit.
    for (value, size) in [
        (16, 4),
        (1, 2),
        (1, 2),
        (8000, 4),
        (16_000, 4),
        (2, 2),
        (16, 2),
    ] {
        bytes.extend_from_slice(&u32::to_le_bytes(value)[..size]);
    }
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.resize(44 + len as usize, 0);
    std::fs::write(path, bytes).unwrap();
}

struct Rig {
    app: App,
    core: Arc<FfiCore>,
    source: u64,
    session: Arc<FfiPlayerSession>,
    mpv: Arc<RealMpvBridge>,
    pump: std::thread::JoinHandle<()>,
}

/// An app over `dir`, made new or found as a killed process left it.
async fn rig(library: &Path, dir: Option<PathBuf>) -> Rig {
    let mut app = App::new();
    if let Some(dir) = dir {
        let _ = std::fs::remove_dir_all(&app.dir);
        app.dir = dir;
    }
    let media = app.dir.join("media");
    std::fs::create_dir_all(&media).unwrap();
    for (name, ms) in FILES {
        if !media.join(name).exists() {
            write_long_wav(&media.join(name), ms);
        }
    }
    app.roots
        .folders
        .lock()
        .unwrap()
        .insert("documents:".into(), media);
    let core = app.open().await;
    let listed = core.sources().list().await.unwrap();
    let source = match listed.first() {
        Some(source) => source.id,
        None => {
            let attempt = core
                .sources()
                .start_connect(draft(FfiSourceKind::Local, "documents:"));
            let connection = attempt.result().await.expect("connect");
            connection
                .save("Files".into(), false, Vec::new())
                .await
                .expect("save source")
                .id
        }
    };
    let mpv = Arc::new(RealMpvBridge::new(library).expect("libmpv"));
    let session = block_in_place(|| {
        FfiPlayerSession::with_library(
            default_player_config(FfiPlayerPlatform::Linux),
            Box::new(Mpv(Arc::clone(&mpv))),
            Box::new(Silent),
            app.dir.join("subtitles").to_string_lossy().into(),
            core.library(),
        )
    })
    .expect("session");
    let pump = mpv.spawn_pump(Arc::new(Events(Arc::clone(&session))));
    Rig {
        app,
        core,
        source,
        session,
        mpv,
        pump,
    }
}

impl Rig {
    async fn open(&self, name: &str, at: FfiStartAt) -> u64 {
        self.session
            .open_source_file(
                Arc::clone(&self.core),
                self.source,
                name.into(),
                None,
                None,
                at,
                false,
            )
            .await
            .expect("open")
    }

    async fn wait(&self, what: &str, mut done: impl FnMut(&FfiPlayerState) -> bool) {
        until(what, || done(&self.session.state())).await;
    }

    async fn playing(&self, open_id: u64, at: u64) {
        self.wait(&format!("playing at {at}"), |s| {
            s.open_id == open_id
                && s.status == FfiPlaybackStatus::Playing
                && !s.seeking
                && s.position_ms >= at
        })
        .await;
    }

    async fn seek(&self, open_id: u64, to: u64) {
        self.session.seek_to(to, FfiSeekMode::Exact).unwrap();
        let started = std::time::Instant::now();
        // A paused frame may sit a few milliseconds short.
        let done =
            |s: &FfiPlayerState| s.open_id == open_id && !s.seeking && s.position_ms + 300 >= to;
        while !done(&self.session.state()) {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "seek to {to}: {:?}; mpv time-pos={:?} seeking={:?} pause={:?}",
                self.session.state(),
                self.mpv.get_property_string("time-pos"),
                self.mpv.get_property_string("seeking"),
                self.mpv.get_property_string("pause"),
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn database(&self) -> VeloxDatabase {
        VeloxDatabase::open(self.app.dir.join("data/library.db")).expect("database")
    }

    /// Where the database says `name` resumes; `None` for the start.
    fn resume(&self, name: &str) -> Option<u64> {
        let db = self.database();
        let file = db.find_file(self.source, name).unwrap()?;
        db.resume_position(file).unwrap().map(|r| r.position_ms)
    }

    /// Opens with `Resume` and returns where it really started.
    async fn resumed_at(&self, name: &str) -> u64 {
        let id = self.open(name, FfiStartAt::Resume).await;
        self.playing(id, 1).await;
        let at = self.session.state().position_ms;
        self.session.stop().unwrap();
        at
    }

    fn close(self) {
        block_in_place(|| {
            self.session.shutdown().unwrap();
            self.mpv.quit();
            self.pump.join().unwrap();
        });
        self.core.shutdown();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_rules_hold_through_the_app() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let rig = rig(&library, None).await;
    let stop_at = |at: u64| {
        let rig = &rig;
        async move {
            let id = rig.open("a.mkv", FfiStartAt::Beginning).await;
            rig.playing(id, 1).await;
            rig.seek(id, at).await;
            rig.session.stop().unwrap();
        }
    };

    stop_at(30_000).await;
    assert!(rig.resumed_at("a.mkv").await < 3_000, "inside a minute");

    stop_at(200_000).await;
    let at = rig.resumed_at("a.mkv").await;
    assert!((200_000..203_000).contains(&at), "in the middle: {at}");

    stop_at(570_000).await;
    assert!(rig.resumed_at("a.mkv").await < 3_000, "past 90 percent");

    let id = rig
        .open(
            "a.mkv",
            FfiStartAt::Position {
                position_ms: 598_000,
            },
        )
        .await;
    rig.wait("the end", |s| {
        s.open_id == id && s.status == FfiPlaybackStatus::Ended
    })
    .await;
    rig.session.stop().unwrap();
    assert!(rig.resumed_at("a.mkv").await < 3_000, "after the end");

    // Watched once, then dragged back to watch again.
    stop_at(250_000).await;
    let at = rig.resumed_at("a.mkv").await;
    assert!((250_000..253_000).contains(&at), "watching again: {at}");

    for watched in [true, false] {
        stop_at(300_000).await;
        rig.core
            .library()
            .mark_files_watched(rig.source, vec!["a.mkv".into()], watched)
            .await
            .unwrap();
        assert!(rig.resumed_at("a.mkv").await < 3_000, "marked {watched}");
    }

    rig.close();
}

/// Opens a file again while the last write of it may still be on its way,
/// twenty times. Returns where each try started.
async fn reopened_at(rig: &Rig, leave_at: u64) -> Vec<u64> {
    let mut starts = Vec::new();
    for _ in 0..20 {
        let id = rig.open("b.mkv", FfiStartAt::Beginning).await;
        rig.playing(id, 1).await;
        rig.seek(id, leave_at).await;
        let id = rig.open("b.mkv", FfiStartAt::Resume).await;
        rig.playing(id, 1).await;
        starts.push(rig.session.state().position_ms);
    }
    starts
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reopening_at_once_resumes_like_reopening_later() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let rig = rig(&library, None).await;
    // `b.mkv` is 660 seconds long, so 570 is still short of 90 percent.
    for (leave_at, expected) in [(30_000, 0), (200_000, 200_000), (570_000, 570_000)] {
        for got in reopened_at(&rig, leave_at).await {
            assert!(
                (expected..expected + 3_000).contains(&got),
                "left at {leave_at}, started at {got}"
            );
        }
    }
    rig.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reopening_at_once_past_90_percent_starts_over() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let rig = rig(&library, None).await;
    let starts = reopened_at(&rig, 600_000).await;
    let wrong = starts.iter().filter(|at| **at >= 3_000).count();
    assert_eq!(
        wrong,
        0,
        "{wrong} of {} started late: {starts:?}",
        starts.len()
    );
    rig.close();
}

/// The database refuses writes, as with a full disk.
fn refuse_writes(db: &Path, refuse: bool) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    let sql = if refuse {
        "CREATE TRIGGER full_i BEFORE INSERT ON play_states
         BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;
         CREATE TRIGGER full_u BEFORE UPDATE ON play_states
         BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;"
    } else {
        "DROP TRIGGER full_i; DROP TRIGGER full_u;"
    };
    conn.execute_batch(sql).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_writes_do_not_stop_playback_and_are_written_later() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let rig = rig(&library, None).await;
    let db = rig.app.dir.join("data/library.db");
    let a = rig
        .open(
            "a.mkv",
            FfiStartAt::Position {
                position_ms: 100_000,
            },
        )
        .await;
    rig.playing(a, 100_500).await;
    refuse_writes(&db, true);
    rig.seek(a, 200_000).await;
    rig.playing(a, 200_500).await;
    let b = rig
        .open(
            "b.mkv",
            FfiStartAt::Position {
                position_ms: 300_000,
            },
        )
        .await;
    rig.playing(b, 300_500).await;
    assert!(rig.session.state().error.is_none());

    // Reopened while still refused: the newest position, not the stored one.
    let a = rig.open("a.mkv", FfiStartAt::Resume).await;
    rig.playing(a, 1).await;
    let at = rig.session.state().position_ms;
    assert!((200_000..205_000).contains(&at), "resumed at {at}");

    refuse_writes(&db, false);
    rig.session.flush().unwrap();
    let a_saved = rig.resume("a.mkv").expect("a written");
    let b_saved = rig.resume("b.mkv").expect("b written");
    assert!((200_000..205_000).contains(&a_saved), "{a_saved}");
    assert!((300_000..305_000).contains(&b_saved), "{b_saved}");
    rig.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_locked_database_does_not_stop_playback() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let rig = rig(&library, None).await;
    let a = rig
        .open(
            "a.mkv",
            FfiStartAt::Position {
                position_ms: 100_000,
            },
        )
        .await;
    rig.playing(a, 100_500).await;
    let lock = rusqlite::Connection::open(rig.app.dir.join("data/library.db")).unwrap();
    lock.busy_timeout(Duration::from_secs(5)).unwrap();
    lock.execute_batch("BEGIN EXCLUSIVE").unwrap();

    let started = std::time::Instant::now();
    rig.session.pause().unwrap();
    rig.session.seek_to(200_000, FfiSeekMode::Exact).unwrap();
    rig.session.play().unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "controls waited"
    );
    rig.playing(a, 208_000).await;
    lock.execute_batch("ROLLBACK").unwrap();
    rig.session.stop().unwrap();
    let saved = rig.resume("a.mkv").expect("written");
    assert!((208_000..212_000).contains(&saved), "{saved}");
    rig.close();
}

/// Runs in a process of its own, which the parent kills.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn killed_process() {
    let Ok(scenario) = std::env::var("VELOX_KILL_SCENARIO") else {
        return;
    };
    let library = require_libmpv().expect("libmpv");
    let dir = PathBuf::from(std::env::var("VELOX_KILL_DIR").unwrap());
    let rig = rig(&library, Some(dir)).await;
    let a = rig
        .open(
            "a.mkv",
            FfiStartAt::Position {
                position_ms: 100_000,
            },
        )
        .await;
    rig.playing(a, 100_200).await;
    match scenario.as_str() {
        "playing" => {}
        "paused" => {
            rig.playing(a, 103_000).await;
            rig.session.pause().unwrap();
        }
        "seek" => rig.seek(a, 300_000).await,
        "seek_paused" => {
            rig.session.pause().unwrap();
            rig.seek(a, 300_000).await;
        }
        "switch" => {
            rig.playing(a, 103_000).await;
            let b = rig
                .open(
                    "b.mkv",
                    FfiStartAt::Position {
                        position_ms: 400_000,
                    },
                )
                .await;
            rig.playing(b, 400_200).await;
            rig.seek(b, 500_000).await;
        }
        other => panic!("unknown scenario {other}"),
    }
    // The parent kills at the first report, so report only once the database
    // holds what the scenario is about. A seek is written after playback gets
    // past it, or half a second after it lands with no end showing, and the
    // write then runs on its own thread: any fixed sleep can end before it on
    // a busy machine. A write that never comes fails here.
    let written: &[(&str, u64)] = match scenario.as_str() {
        "paused" => &[("a.mkv", 103_000)],
        "seek" => &[("a.mkv", 300_000)],
        "seek_paused" => &[("a.mkv", 299_700)],
        "switch" => &[("a.mkv", 103_000), ("b.mkv", 499_700)],
        _ => &[],
    };
    let asked = std::time::Instant::now();
    while !written
        .iter()
        .all(|&(name, at)| rig.resume(name).is_some_and(|saved| saved >= at))
    {
        assert!(
            asked.elapsed() < Duration::from_secs(30),
            "{scenario}: never written"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    loop {
        println!("at {}", rig.session.state().position_ms);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Runs a scenario, kills it once it reports `until` or later, and returns the
/// last position it reported and the app as it finds itself afterwards.
async fn kill_after(library: &Path, scenario: &str, until_ms: u64) -> (u64, Rig) {
    let dir = std::env::temp_dir().join(format!("velox-kill-{}-{scenario}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "native_core::tests::session_progress::killed_process",
            "--nocapture",
        ])
        .env("VELOX_KILL_SCENARIO", scenario)
        .env("VELOX_KILL_DIR", &dir)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let last = tokio::task::spawn_blocking(move || {
        let mut last = None;
        for line in output.lines() {
            let line = line.unwrap();
            let Some(at) = line.split("at ").last().and_then(|v| v.parse::<u64>().ok()) else {
                continue;
            };
            last = Some(at);
            if at >= until_ms {
                break;
            }
        }
        // SIGKILL.
        child.kill().unwrap();
        child.wait().unwrap();
        last
    })
    .await
    .unwrap()
    .expect("the child reported a position");
    (last, rig(library, Some(dir)).await)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_app_keeps_the_position() {
    let Some(library) = require_libmpv() else {
        return;
    };
    for (scenario, expected) in [
        ("paused", 103_000),
        ("seek", 300_000),
        ("seek_paused", 299_700),
    ] {
        let (at, rig) = kill_after(&library, scenario, 0).await;
        let saved = rig.resume("a.mkv").expect("saved");
        // Playing on after the write is not lost playback worth naming.
        assert!(
            saved >= expected && saved <= at + 100 && at - saved <= 1_500,
            "{scenario}: killed at {at}, resumes at {saved}"
        );
        rig.close();
    }

    let (at, rig) = kill_after(&library, "switch", 0).await;
    let a = rig.resume("a.mkv").expect("a saved");
    let b = rig.resume("b.mkv").expect("b saved");
    assert!((103_000..104_500).contains(&a), "a resumes at {a}");
    assert!(b >= 499_700 && b <= at, "b resumes at {b}, killed at {at}");
    rig.close();
}

/// Killed just before the second periodic write: at most ten seconds are lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_killed_app_loses_at_most_ten_seconds_of_playback() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let (at, rig) = kill_after(&library, "playing", 119_500).await;
    let saved = rig.resume("a.mkv").expect("saved");
    assert!(
        saved <= at + 100 && at - saved <= 10_200,
        "killed at {at}, resumes at {saved}"
    );
    rig.close();
}
