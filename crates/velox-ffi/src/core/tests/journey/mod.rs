//! From connecting a source to watching it, with a real `libmpv`, for a local
//! folder, a WebDAV server and Samba. The same code drives all three.
//!
//! Needs Linux, FFmpeg, `VELOX_LIBMPV` and, for SMB, the servers of
//! `crates/velox-smb/tests/samba/setup.sh`. Without them the tests skip,
//! unless `VELOX_PLAYBACK_REQUIRED` is set. See `.github/workflows/playback.yml`.

mod rig;
mod servers;

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::task::block_in_place;

use super::super::queue::FfiOpenErrorCategory;
use super::mpv::write_wav;
use super::*;
use crate::subtitle_offers::{FfiSubtitleFileKind, FfiSubtitleSkipReason};
use crate::{
    FfiConnectionState, FfiPlaybackStatus, FfiPlayerErrorKind, FfiPlayerState, FfiSeekMode,
    FfiStartAt, FfiTrackType,
};
use rig::*;
use servers::Samba;

/// Scenarios run side by side, except that those breaking the Samba server
/// take turns on it, and that `switching` runs alone because it counts the
/// process's threads and files.
static ALONE: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());
static CONTROLLED: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn shared() -> tokio::sync::RwLockReadGuard<'static, ()> {
    ALONE.read().await
}

/// For a scenario that stops, freezes or reconfigures the server.
async fn breaking(
    kind: Kind,
) -> (
    tokio::sync::RwLockReadGuard<'static, ()>,
    Option<tokio::sync::MutexGuard<'static, ()>>,
) {
    let alone = ALONE.read().await;
    let server = match kind {
        Kind::Smb => Some(CONTROLLED.lock().await),
        _ => None,
    };
    (alone, server)
}

macro_rules! scenarios {
    ($($scenario:ident on $($kind:ident)+;)*) => {$(
        mod $scenario {
            use super::*;
            scenarios!(@each $scenario $($kind)+);
        }
    )*};
    (@each $scenario:ident $($kind:ident)+) => {$(
        #[allow(non_snake_case)]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $kind() {
            super::$scenario(Kind::$kind).await;
        }
    )+};
}

scenarios! {
    from_connect_to_resume on Local Webdav Smb;
    every_protocol on Smb;
    fifty_seeks on Local Webdav Smb;
    server_stops on Webdav Smb;
    server_stalls_briefly on Webdav Smb;
    server_stalls_for_good on Webdav Smb;
    password_updated_while_stopped on Webdav Smb;
    subtitles_beside on Webdav Smb;
    password_changed on Webdav Smb;
    files_gone_wrong on Local Webdav Smb;
    awkward_names on Local Webdav Smb;
    switching on Local Webdav Smb;
    source_removed_while_playing on Local Webdav Smb;
    media_information on Local Webdav Smb;
}

fn seek_now(deck: &Deck, position_ms: u64) {
    block_in_place(|| deck.session.seek_to(position_ms, FfiSeekMode::Exact)).expect("seek");
}

/// Seeks and waits until playback runs from there.
async fn seek(deck: &Deck, target: u64) {
    seek_now(deck, target);
    deck.wait("arriving after a seek", 60, |state| {
        state.status == FfiPlaybackStatus::Playing
            && !state.seeking
            && state.position_ms + 500 >= target
            && state.position_ms < target + 5_000
    })
    .await;
    assert_playable(&deck.playing(target.saturating_sub(500)).await);
}

fn stop(deck: &Deck) {
    block_in_place(|| deck.session.stop()).expect("stop");
}

/// Closes the core the way quitting the app does.
fn quit(deck: Deck) {
    let core = Arc::clone(&deck.core);
    deck.close();
    core.shutdown();
}

/// Some bytes of what the player is reading, through the local proxy.
async fn proxied(url: &str, from: u64, len: usize) -> Vec<u8> {
    let (host, path) = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .expect("a proxy URL");
    let mut stream = tokio::net::TcpStream::connect(host).await.unwrap();
    let request = format!(
        "GET /{path} HTTP/1.1\r\nHost: {host}\r\nRange: bytes={from}-{}\r\n\
         Connection: close\r\n\r\n",
        from + len as u64 - 1
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let mut buffer = vec![0; 16 * 1024];
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let body = answer
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|end| end + 4);
            if body.is_some_and(|body| answer.len() >= body + len) {
                break;
            }
            let read = stream.read(&mut buffer).await.unwrap();
            assert_ne!(read, 0, "the proxy ended the answer early");
            answer.extend_from_slice(&buffer[..read]);
        }
    })
    .await
    .expect("the proxy never answered");
    assert!(answer.starts_with(b"HTTP/1.1 206"), "not a partial answer");
    let body = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    answer[body..body + len].to_vec()
}

/// Every scanned file gets its information, and none is read from a server that
/// a video is streaming from.
async fn media_information(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let first = rig.add_clip(&SHORT, "one.mkv");
    rig.add_clip(&SHORT, "two.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let described = |path: &str| {
        core.inner
            .db()
            .list_library_files_for_source(source)
            .expect("files")
            .iter()
            .find(|file| file.locator == path)
            .is_some_and(|file| {
                file.metadata.width == Some(320)
                    && file
                        .metadata
                        .duration_ms
                        .is_some_and(|ms| ms / 1000 == SHORT.seconds())
            })
    };
    within("both files described", 60, || {
        described(&first) && described(&rig.path("two.mkv"))
    })
    .await;
    // A local file is read directly, so nothing has to wait for it.
    if kind == Kind::Local {
        core.shutdown();
        return;
    }

    let deck = Deck::new(&rig.app, &rig.library, &core);
    deck.play(source, &first, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    deck.playing(500).await;
    let third = rig.add_clip(&SHORT, "three.mkv");
    let scans = rig.app.events.finished_scans();
    core.start_scan(source, None).expect("scan");
    within("the second scan", 120, || {
        rig.app.events.finished_scans() > scans
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!described(&third), "read while the source was playing");
    stop(&deck);
    within("the new file described", 60, || described(&third)).await;
    quit(deck);
}

async fn from_connect_to_resume(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let path = rig.add_clip(&LONG, "film.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);

    deck.play(source, &path, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    let state = deck.playing(500).await;
    assert_eq!(state.duration_ms.map(|ms| ms / 1000), Some(600));
    let url = state.current_url.expect("a URL");
    assert_eq!(url.starts_with("http://127.0.0.1:"), kind != Kind::Local);

    seek(&deck, LONG.duration_ms() * 8 / 10).await;
    deck.wait("playing on", 30, |state| state.position_ms >= 482_000)
        .await;
    block_in_place(|| deck.session.pause()).expect("pause");
    let paused = deck
        .wait("paused", 30, |state| {
            state.status == FfiPlaybackStatus::Paused
        })
        .await
        .position_ms;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(deck.state().position_ms.abs_diff(paused) <= 300);
    quit(deck);
    drop(core);

    let core = rig.app.open().await;
    let deck = Deck::new(&rig.app, &rig.library, &core);
    deck.play(source, &path, FfiStartAt::Resume)
        .await
        .expect("open the file again");
    let state = deck.playing(1).await;
    assert!(
        state.position_ms + 1_500 >= paused && state.position_ms < paused + 5_000,
        "paused at {paused}, resumed at {}",
        state.position_ms
    );
    quit(deck);
}

async fn every_protocol(kind: Kind) {
    let _turn = shared().await;
    for port in [
        "VELOX_SMB_TEST_SMB202_PORT",
        "VELOX_SMB_TEST_SMB210_PORT",
        "VELOX_SMB_TEST_SMB300_PORT",
        "VELOX_SMB_TEST_SMB311_PORT",
        "VELOX_SMB_TEST_SIGNING_PORT",
        "VELOX_SMB_TEST_ENCRYPTION_PORT",
    ] {
        let Some(rig) = Rig::on_port(kind, port).await else {
            return;
        };
        eprintln!("playing from {port}");
        let path = rig.add_clip(&SHORT, "film.mkv");
        let core = rig.app.open().await;
        let source = rig.add(&core).await;
        let deck = Deck::new(&rig.app, &rig.library, &core);
        deck.play(source, &path, FfiStartAt::Beginning)
            .await
            .unwrap_or_else(|error| panic!("{port}: {error:?}"));
        deck.playing(1_000).await;
        quit(deck);
    }
}

async fn fifty_seeks(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let path = rig.add_clip(&LONG, "film.mkv");
    let file = std::fs::read(rig.disk.join("film.mkv")).unwrap();
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);
    deck.play(source, &path, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    assert_eq!(
        deck.playing(500).await.duration_ms.map(|ms| ms / 1000),
        Some(600)
    );

    // The same "random" positions every run.
    let mut seed: u64 = 0x5eed;
    let mut random = move |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 16) % below
    };
    for round in 0..50 {
        let target = random(LONG.duration_ms() - 10_000);
        eprintln!("seek {round} to {target}");
        seek(&deck, target).await;
        let url = deck.state().current_url.expect("a URL");
        let len = 4096;
        let from = random((file.len() - len) as u64);
        let read = if kind == Kind::Local {
            std::fs::read(&url).unwrap()[from as usize..from as usize + len].to_vec()
        } else {
            proxied(&url, from, len).await
        };
        assert!(
            read == file[from as usize..from as usize + len],
            "wrong bytes at {from}"
        );
    }
    quit(deck);
}

/// Plays the fat clip for a moment.
async fn watching(kind: Kind) -> Option<(Rig, Arc<FfiCore>, Deck, u64, String)> {
    let rig = Rig::breakable(kind).await?;
    let path = rig.add_clip(&FAT, "film.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);
    deck.play(source, &path, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    deck.playing(2_000).await;
    Some((rig, core, deck, source, path))
}

/// Waits for the player to give up on a server that is not answering, and
/// returns where it got to. That takes no longer than what is buffered and a
/// minute, and the error says at once that the source can't be reached.
async fn gives_up(deck: &Deck) -> u64 {
    let before = deck.state();
    let buffered = Duration::from_millis(
        before
            .buffered_ms
            .unwrap_or(0)
            .saturating_sub(before.position_ms),
    );
    let started = std::time::Instant::now();
    let state = deck
        .wait("an error", 150, |state| {
            matches!(
                state.status,
                FfiPlaybackStatus::Error | FfiPlaybackStatus::Ended
            )
        })
        .await;
    let took = started.elapsed();
    eprintln!(
        "gave up after {took:?} with {buffered:?} buffered: {:?}",
        state.connection
    );
    assert!(took <= buffered + Duration::from_secs(60), "took {took:?}");
    assert_eq!(state.status, FfiPlaybackStatus::Error, "it looks finished");
    let error = state.error.expect("an error");
    assert!(
        matches!(
            error.kind,
            FfiPlayerErrorKind::Interrupted | FfiPlayerErrorKind::SourceUnavailable
        ),
        "error {error:?}"
    );
    assert!(
        matches!(state.connection, FfiConnectionState::Lost { .. }),
        "no cause yet: {:?}",
        state.connection
    );
    assert!(
        state.position_ms >= 2_000 && state.position_ms < 90_000,
        "position {}",
        state.position_ms
    );
    state.position_ms
}

/// The user taps retry and playback carries on from `position`.
async fn retries_from(deck: &Deck, position: u64) {
    block_in_place(|| deck.session.retry()).expect("retry");
    let state = deck.playing(position.saturating_sub(3_000)).await;
    assert!(
        state.position_ms < position + 10_000,
        "stopped at {position}, carried on at {}",
        state.position_ms
    );
}

async fn server_stops(kind: Kind) {
    let _turn = breaking(kind).await;
    let Some((rig, core, deck, source, path)) = watching(kind).await else {
        return;
    };
    rig.stop_server().await;
    let position = gives_up(&deck).await;
    eprintln!(
        "{kind:?} server stopped: {:?} {:?}",
        deck.state().error,
        deck.state().connection
    );
    block_in_place(|| deck.session.flush()).expect("flush");
    let db = core.inner.db();
    let file = db.find_file(source, &path).unwrap().expect("a file record");
    let saved = db.get_play_state(file).unwrap().expect("saved progress");
    assert!(
        saved.position_ms.abs_diff(position) <= 3_000,
        "stopped at {position}, saved {}",
        saved.position_ms
    );
    rig.start_server().await;
    retries_from(&deck, position).await;
    quit(deck);
}

async fn server_stalls_briefly(kind: Kind) {
    let _turn = breaking(kind).await;
    let Some((rig, _core, deck, _, _)) = watching(kind).await else {
        return;
    };
    rig.freeze_server().await;
    // Far enough that nothing cached can answer.
    seek_now(&deck, 80_000);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let stalled = deck.state();
    assert_eq!(stalled.error, None);
    assert_ne!(stalled.status, FfiPlaybackStatus::Error);
    rig.thaw_server().await;
    assert_playable(&deck.playing(80_000).await);
    quit(deck);
}

async fn server_stalls_for_good(kind: Kind) {
    let _turn = breaking(kind).await;
    let Some((rig, _core, deck, _, _)) = watching(kind).await else {
        return;
    };
    rig.freeze_server().await;
    let position = gives_up(&deck).await;
    rig.thaw_server().await;
    retries_from(&deck, position).await;
    quit(deck);
}

/// Playback stops with the server, comes back with a changed password, and
/// carries on once the user has entered it.
async fn password_updated_while_stopped(kind: Kind) {
    let _turn = breaking(kind).await;
    let Some((rig, core, deck, source, _)) = watching(kind).await else {
        return;
    };
    rig.stop_server().await;
    // Dragging past what is buffered, before the error: the retry goes there.
    seek_now(&deck, 40_000);
    gives_up(&deck).await;

    // Still down: the retry fails, and says so.
    block_in_place(|| deck.session.retry()).expect("retry");
    deck.wait("the retry to fail", 60, |state| {
        state.status == FfiPlaybackStatus::Error
    })
    .await;

    let _restore = rig.samba.as_ref().map(|samba| {
        samba.set_password(rig.port, "changed-on-the-server");
        Password(samba, rig.port)
    });
    if let Some(dav) = &rig.dav {
        *dav.password.lock().unwrap() = "changed-on-the-server".into();
    }
    rig.start_server().await;
    block_in_place(|| deck.session.retry()).expect("retry");
    let refused = deck
        .wait("the old password to be refused", 60, |state| {
            state.status == FfiPlaybackStatus::Error
        })
        .await;
    eprintln!("{kind:?} old password: {:?}", refused.error);
    assert_eq!(
        refused.open_error.as_ref().map(|error| error.category),
        Some(FfiOpenErrorCategory::Unauthorized)
    );

    let update = FfiConnectionUpdate {
        address: None,
        username: None,
        password: Some("changed-on-the-server".into()),
        clear_password: false,
        domain: None,
        trusted_certificate: None,
    };
    core.sources()
        .update_connection(source, update, None)
        .await
        .expect("the new password");
    block_in_place(|| deck.session.retry()).expect("retry");
    let state = deck.playing(38_000).await;
    assert!(state.position_ms < 55_000, "at {}", state.position_ms);
    quit(deck);
}

/// A PGS stream that shows nothing, long enough to be told apart by its
/// content.
fn picture_subtitle() -> Vec<u8> {
    let segment = |seconds: u32, kind: u8, data: &[u8]| {
        let mut out = b"PG".to_vec();
        out.extend_from_slice(&(seconds * 90_000).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.push(kind);
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
        out
    };
    // A 320x180 screen with no object on it, one window, and the end of the
    // set.
    let screen = [1, 64, 0, 180, 0x10, 0, 0, 0x80, 0, 0, 0];
    let window = [1, 0, 0, 0, 0, 0, 1, 64, 0, 180];
    (1..=5)
        .flat_map(|at| {
            let set = [
                segment(at, 0x16, &screen),
                segment(at, 0x17, &window),
                segment(at, 0x80, &[]),
            ];
            set.concat()
        })
        .collect()
}

/// The languages of the external subtitle tracks, and of the selected one.
fn external_subtitles(state: &FfiPlayerState) -> (Vec<String>, Option<String>) {
    let mut tracks = state
        .tracks
        .iter()
        .filter(|track| track.track_type == FfiTrackType::Subtitle && track.is_external);
    let mut all: Vec<String> = tracks.clone().filter_map(|t| t.lang.clone()).collect();
    all.sort();
    let selected = tracks.rfind(|track| track.is_selected);
    (all, selected.and_then(|track| track.lang.clone()))
}

async fn subtitles_beside(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let path = rig.add_clip(&SHORT, "film.mkv");
    let srt = "1\n00:00:00,000 --> 00:00:55,000\nhello\n";
    let ass = "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name\n\
               Style: Default\n\n[Events]\nFormat: Layer, Start, End, Style, Text\n\
               Dialogue: 0,0:00:00.00,0:00:55.00,Default,salut\n";
    std::fs::write(rig.disk.join("film.en.srt"), srt).unwrap();
    std::fs::write(rig.disk.join("film.fr.ass"), ass).unwrap();
    std::fs::write(rig.disk.join("film.ja.sup"), picture_subtitle()).unwrap();
    std::fs::create_dir(rig.disk.join("Subs")).unwrap();
    std::fs::write(rig.disk.join("Subs/film.de.srt"), srt).unwrap();

    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::preferring(&rig.app, &rig.library, &core, "fr");
    deck.play(source, &path, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    let state = deck
        .wait("the subtitles beside the video", 60, |state| {
            external_subtitles(state).0.len() == 3
        })
        .await;
    let languages = |list: &[&str]| list.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(external_subtitles(&state).0, languages(&["de", "en", "fr"]));
    let state = deck
        .wait("the preferred one selected", 30, |state| {
            external_subtitles(state).1.as_deref() == Some("fr")
        })
        .await;
    assert_eq!(state.status, FfiPlaybackStatus::Playing);

    // Pictures in another language wait to be asked for.
    let offers = deck.session.companion_subtitles();
    assert_eq!(offers.len(), 1, "{offers:?}");
    assert_eq!(offers[0].path, "film.ja.sup");
    assert_eq!(offers[0].kind, FfiSubtitleFileKind::Pgs);
    assert_eq!(
        offers[0].reason,
        FfiSubtitleSkipReason::LanguageNotPreferred
    );
    assert_eq!(offers[0].size_bytes, Some(picture_subtitle().len() as u64));
    block_in_place(|| {
        deck.session
            .download_companion_subtitle("film.ja.sup".into())
    })
    .expect("download");
    deck.wait("the picture subtitle selected", 30, |state| {
        external_subtitles(state).1.as_deref() == Some("ja")
    })
    .await;
    assert!(deck.session.companion_subtitles().is_empty());
    quit(deck);
}

/// Puts the server's password back, however the test ends.
struct Password<'a>(&'a Samba, u16);

impl Drop for Password<'_> {
    fn drop(&mut self) {
        self.0.set_password(self.1, &self.0.password);
    }
}

async fn password_changed(kind: Kind) {
    let _turn = breaking(kind).await;
    let Some(rig) = Rig::breakable(kind).await else {
        return;
    };
    let path = rig.add_clip(&SHORT, "film.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    core.shutdown();
    drop(core);

    let _restore = rig.samba.as_ref().map(|samba| {
        samba.set_password(rig.port, "changed-on-the-server");
        Password(samba, rig.port)
    });
    if let Some(dav) = &rig.dav {
        *dav.password.lock().unwrap() = "changed-on-the-server".into();
    }
    let refused = || match (&rig.dav, &rig.samba) {
        (Some(dav), _) => dav.refused_logins.load(std::sync::atomic::Ordering::SeqCst),
        (_, Some(samba)) => samba.refused_logins(rig.port),
        _ => unreachable!("a local folder has no password"),
    };
    let before = refused();

    let core = rig.app.open().await;
    let deck = Deck::new(&rig.app, &rig.library, &core);
    for _ in 0..3 {
        let answer = deck.play(source, &path, FfiStartAt::Resume).await;
        assert_eq!(answer, Err(FfiSourceError::WrongPassword));
    }
    // Samba writes its log a moment after it answers.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(refused() - before, 1, "logins with the old password");
    quit(deck);
}

async fn files_gone_wrong(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let locked = rig.add_clip(&SHORT, "locked.mkv");
    let deleted = rig.add_clip(&SHORT, "deleted.mkv");
    let renamed = rig.add_clip(&SHORT, "before.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);

    let file = rig.disk.join("locked.mkv");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(
        std::fs::File::open(&file).is_err(),
        "these tests cannot run as root"
    );
    std::fs::remove_file(rig.disk.join("deleted.mkv")).unwrap();
    std::fs::rename(rig.disk.join("before.mkv"), rig.disk.join("after.mkv")).unwrap();

    let answer = deck.play(source, &locked, FfiStartAt::Resume).await;
    assert!(
        matches!(answer, Err(FfiSourceError::PermissionDenied { .. })),
        "without permission: {answer:?}"
    );
    for gone in [&deleted, &renamed] {
        let answer = deck.play(source, gone, FfiStartAt::Resume).await;
        assert_eq!(answer, Err(FfiSourceError::NotFound), "{gone}");
    }
    deck.play(source, &rig.path("after.mkv"), FfiStartAt::Resume)
        .await
        .expect("open the renamed file");
    deck.playing(500).await;
    quit(deck);
}

async fn awkward_names(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let long = format!("{}.mkv", "x".repeat(240));
    let long_wide = format!("{}.mkv", "长".repeat(80));
    let mut wanted = vec![
        "中文 文件.mkv",
        "日本語の動画.mkv",
        "emoji 😀.mkv",
        "two  spaces.mkv",
        "hash#tag.mkv",
        "100% done %20.mkv",
        "this & that.mkv",
        "plus+[brackets]=;,'.mkv",
        "caf\u{e9}.mkv",
        "cafe\u{301}.mkv",
        &long,
        &long_wide,
    ];
    // Windows file sharing has no such name.
    if kind != Kind::Smb {
        wanted.push("what?.mkv");
    }
    // A Mac's disk takes the two spellings of "café" for one name, so only one
    // of them can exist there. Linux, where CI runs this, keeps both.
    let probe = rig.disk.join("caf\u{e9}.probe");
    std::fs::write(&probe, []).unwrap();
    if rig.disk.join("cafe\u{301}.probe").exists() {
        eprintln!("skipping the decomposed \"café\": this disk takes it for the composed one");
        wanted.retain(|name| *name != "cafe\u{301}.mkv");
    }
    std::fs::remove_file(&probe).unwrap();
    // Each file has its own length, so playing the wrong one shows.
    let length = |name: &str| 4_000 + 500 * wanted.iter().position(|n| *n == name).unwrap() as u64;
    for name in &wanted {
        write_wav(&rig.disk.join(name), length(name) as u32);
    }
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let listing = last_snapshot(&core.sources().open_folder(
        source,
        rig.folder.clone(),
        by_name(),
        false,
    ))
    .await;
    let mut listed = names(&listing);
    listed.sort_unstable();
    let mut expected = wanted.clone();
    expected.sort_unstable();
    assert_eq!(listed, expected);

    let deck = Deck::new(&rig.app, &rig.library, &core);
    let mut failed = Vec::new();
    for entry in &listing.entries {
        let open_id = match deck.play(source, &entry.path, FfiStartAt::Beginning).await {
            Ok(open_id) => open_id,
            Err(error) => {
                failed.push(format!("{}: {error:?}", entry.name));
                continue;
            }
        };
        let state = deck
            .wait(&entry.name, 60, |state| {
                state.open_id == open_id
                    && (state.status == FfiPlaybackStatus::Error
                        || (state.status == FfiPlaybackStatus::Playing
                            && state.duration_ms.is_some()))
            })
            .await;
        if state.duration_ms != Some(length(&entry.name)) {
            failed.push(format!(
                "{}: {:?} {:?}",
                entry.name, state.duration_ms, state.error
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    quit(deck);
}

fn entries(directory: &str) -> usize {
    std::fs::read_dir(directory).map_or(0, |entries| entries.count())
}

async fn switching(kind: Kind) {
    let _turn = ALONE.write().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let a = rig.add_clip(&SHORT, "a.mkv");
    let b = rig.add_clip(&SHORT, "b.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);

    for round in 0..20 {
        let path = if round % 2 == 0 { &a } else { &b };
        deck.play(source, path, FfiStartAt::Beginning)
            .await
            .expect("switch");
    }
    deck.playing(500).await;
    // Proves the count can see an open file. WebDAV reads in short requests.
    if kind != Kind::Webdav {
        assert!(rig.held() > 0, "nothing held while playing");
    }
    stop(&deck);
    within("nothing held after switching", 60, || rig.held() == 0).await;

    let cycle = || async {
        let open_id = deck
            .play(source, &a, FfiStartAt::Beginning)
            .await
            .expect("open");
        deck.wait("playing", 60, |state| {
            state.open_id == open_id && state.status == FfiPlaybackStatus::Playing
        })
        .await;
        stop(&deck);
    };
    for _ in 0..5 {
        cycle().await;
    }
    within("nothing held after warming up", 60, || rig.held() == 0).await;
    let sessions = || match &rig.samba {
        Some(samba) => samba.count("sessions", rig.port),
        None => 0,
    };
    let (threads, files, logins) = (entries("/proc/self/task"), open_files().len(), sessions());
    assert!(
        kind != Kind::Smb || logins > 0,
        "no Samba session is counted"
    );
    for _ in 0..50 {
        cycle().await;
    }
    within("nothing held after fifty files", 60, || rig.held() == 0).await;
    // Idle worker threads and pooled connections come and go; fifty files'
    // worth would not fit in this margin.
    within("threads and files back to where they were", 60, || {
        entries("/proc/self/task") <= threads + 8 && open_files().len() <= files + 8
    })
    .await;
    assert!(
        sessions() <= logins + 1,
        "Samba sessions grew from {logins}"
    );
    quit(deck);
}

async fn source_removed_while_playing(kind: Kind) {
    let _turn = shared().await;
    let Some(rig) = Rig::new(kind).await else {
        return;
    };
    let path = rig.add_clip(&FAT, "film.mkv");
    let core = rig.app.open().await;
    let source = rig.add(&core).await;
    let deck = Deck::new(&rig.app, &rig.library, &core);
    deck.play(source, &path, FfiStartAt::Beginning)
        .await
        .expect("open the file");
    deck.playing(1_000).await;

    tokio::time::timeout(Duration::from_secs(60), core.sources().remove(source))
        .await
        .expect("removing never finished")
        .expect("remove");
    // Past what was cached when it was removed.
    let started = std::time::Instant::now();
    seek_now(&deck, 80_000);
    let state = deck
        .wait("settling after removal", 150, |state| {
            state.status == FfiPlaybackStatus::Error
                || (state.status == FfiPlaybackStatus::Playing
                    && !state.seeking
                    && state.position_ms >= 81_000)
        })
        .await;
    let took = started.elapsed();
    eprintln!(
        "{kind:?} after removal: {took:?}, status {:?}, error {:?}, {:?}",
        state.status, state.error, state.connection
    );
    assert!(took <= Duration::from_secs(60), "took {took:?}");
    stop(&deck);
    let answer = deck.play(source, &path, FfiStartAt::Resume).await;
    assert!(
        matches!(
            answer,
            Err(FfiSourceError::NotFound | FfiSourceError::SourceRemoved)
        ),
        "a removed source: {answer:?}"
    );
    within("nothing held after removal", 90, || {
        kind == Kind::Smb || rig.held() == 0
    })
    .await;
    quit(deck);
}
