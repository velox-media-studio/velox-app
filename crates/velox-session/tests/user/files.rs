//! Odd files. Each one plays to the end or gives an error; none stays opening.

use std::path::{Path, PathBuf};
use std::process::Command;

use velox_player::{PlaybackStatus, PlayerState, SeekMode, TrackType};
use velox_session::StartAt;

use crate::harness::{brief, request, wav, Player};

/// Makes `name` with ffmpeg. `None` when there is no ffmpeg.
fn ffmpeg(dir: &Path, args: &[&str], name: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    let done = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(args)
        .arg(&path)
        .status()
        .ok()?;
    assert!(done.success(), "ffmpeg could not make {name}");
    Some(path)
}

const TONE: [&str; 4] = ["-f", "lavfi", "-i", "sine=frequency=300:sample_rate=8000"];
const PICTURE: [&str; 4] = ["-f", "lavfi", "-i", "testsrc=size=64x48:rate=10"];

/// Opens a file and waits until it has ended or failed.
fn finish(player: &Player, path: &Path) -> PlayerState {
    let id = player
        .session
        .open_local(path, request(1, StartAt::Beginning, false))
        .expect("accepted");
    let end = player.wait("ended or failed", |s| {
        s.open_id == id && matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
    });
    println!(
        "{}: {}",
        path.file_name().unwrap().to_string_lossy(),
        brief(&end)
    );
    end
}

fn plays(player: &Player, path: &Path, length_ms: u64) {
    let end = finish(player, path);
    assert_eq!(end.status, PlaybackStatus::Ended, "{}", brief(&end));
    assert!(
        end.position_ms.abs_diff(length_ms) <= 600,
        "{}",
        brief(&end)
    );
    let duration = end.duration_ms.expect("a duration at the end");
    assert!(duration.abs_diff(length_ms) <= 600, "{}", brief(&end));
}

fn fails(player: &Player, path: &Path) {
    let end = finish(player, path);
    assert_eq!(end.status, PlaybackStatus::Error, "{}", brief(&end));
    assert!(end.error.is_some() || end.open_error.is_some());
}

#[test]
fn files_that_cannot_play() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    for (name, body) in [
        ("empty.mkv", Vec::new()),
        (
            "noise.mkv",
            (0..100_000u32).map(|n| (n * 7919 % 251) as u8).collect(),
        ),
        ("text.mp4", b"not a film\n".repeat(100)),
        ("header only.wav", wav(1_000, 8_000, 1)[..30].to_vec()),
    ] {
        let path = player.path(name);
        std::fs::write(&path, body).unwrap();
        fails(&player, &path);
    }
    fails(&player, &player.path("missing.mkv"));
}

#[test]
fn very_short_files_and_odd_names() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    for name in [
        "half a second.wav",
        "100% #1 ? [a] 'b' \"c\" & ; $x.wav",
        "测试 ファイル 🎬.wav",
        "-dash,comma=equals:colon.wav",
        "trailing dot and space. .wav",
    ] {
        let path = player.path(name);
        std::fs::write(&path, wav(500, 8_000, 1)).unwrap();
        plays(&player, &path, 500);
    }
}

#[test]
fn pictures_only_one_frame_and_no_length() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let dir = player.dir.path();
    let video: Vec<&str> = [&PICTURE[..], &["-t", "1", "-c:v", "mpeg4"]].concat();
    let Some(path) = ffmpeg(dir, &video, "video only.mkv") else {
        return;
    };
    plays(&player, &path, 1_000);

    let one: Vec<&str> = [&PICTURE[..], &["-frames:v", "1", "-c:v", "mpeg4"]].concat();
    let path = ffmpeg(dir, &one, "one frame.mkv").unwrap();
    plays(&player, &path, 100);

    // A bare stream says nothing about how long it is.
    let bare: Vec<&str> = [&PICTURE[..], &["-t", "2", "-c:v", "mpeg4", "-f", "m4v"]].concat();
    let path = ffmpeg(dir, &bare, "no length.m4v").unwrap();
    let end = finish(&player, &path);
    assert_eq!(end.status, PlaybackStatus::Ended, "{}", brief(&end));
}

/// Writes `seconds` over the length in a Matroska header.
fn claim_length(path: &Path, seconds: f64) {
    let mut body = std::fs::read(path).unwrap();
    let at = body
        .windows(3)
        .position(|w| w == [0x44, 0x89, 0x88])
        .expect("a duration element");
    body[at + 3..at + 11].copy_from_slice(&(seconds * 1000.0).to_be_bytes());
    std::fs::write(path, body).unwrap();
}

#[test]
fn a_header_with_the_wrong_length_and_a_damaged_middle() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let dir = player.dir.path();
    let tone: Vec<&str> = [&TONE[..], &["-t", "4", "-c:a", "aac"]].concat();
    for (name, claimed) in [("too long.mkv", 600.0), ("too short.mkv", 1.0)] {
        let Some(path) = ffmpeg(dir, &tone, name) else {
            return;
        };
        claim_length(&path, claimed);
        let end = finish(&player, &path);
        assert_eq!(end.status, PlaybackStatus::Ended, "{}", brief(&end));
        assert!(end.position_ms >= 3_400, "stopped early: {}", brief(&end));
    }
    let path = ffmpeg(dir, &tone, "damaged.mkv").unwrap();
    let mut body = std::fs::read(&path).unwrap();
    let third = body.len() / 3;
    for (n, byte) in body[third..third * 2].iter_mut().enumerate() {
        *byte = (n * 31 % 256) as u8;
    }
    std::fs::write(&path, body).unwrap();
    let end = finish(&player, &path);
    assert_eq!(end.status, PlaybackStatus::Ended, "{}", brief(&end));
}

#[test]
fn thirty_subtitle_tracks() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    // Not next to the film, or it would be picked up as its subtitle.
    std::fs::create_dir(player.path("source")).unwrap();
    let srt = player.path("source/line.srt");
    std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:02,000\nline\n").unwrap();
    let srt = srt.to_str().unwrap();
    let mut args: Vec<&str> = TONE.to_vec();
    args.extend(["-i", srt, "-t", "3", "-map", "0"]);
    for _ in 0..30 {
        args.extend(["-map", "1"]);
    }
    args.extend(["-c:a", "aac", "-c:s", "srt"]);
    let Some(path) = ffmpeg(player.dir.path(), &args, "thirty.mkv") else {
        return;
    };
    player
        .session
        .open_local(&path, request(1, StartAt::Beginning, true))
        .unwrap();
    player.paused();
    let subtitles = |s: &PlayerState| -> Vec<i64> {
        s.tracks
            .iter()
            .filter(|t| t.track_type == TrackType::Subtitle)
            .map(|t| t.id)
            .collect()
    };
    let state = player.wait("the track list", |s| subtitles(s).len() == 30);
    let subtitles = subtitles(&state);
    let last = subtitles[29];
    player.session.select_subtitle_track(Some(last)).unwrap();
    player.wait("the thirtieth selected", |s| {
        s.active_subtitle_track_id == Some(last)
    });
    player.session.play().unwrap();
    player.wait("ended", |s| s.status == PlaybackStatus::Ended);
}

/// A file of 60 seconds that is taken away while it plays.
fn pulled_away(take: impl FnOnce(&Path)) {
    let Some(player) = Player::with(|o| o.player.demuxer_max_bytes_mb = 1) else {
        return;
    };
    let path = player.path("going.wav");
    std::fs::write(&path, wav(60_000, 48_000, 2)).unwrap();
    player
        .session
        .open_local(&path, request(1, StartAt::Beginning, false))
        .unwrap();
    player.playing_at(500);
    take(&path);
    player.session.seek_to(50_000, SeekMode::Exact).unwrap();
    let after = player.wait("played on, ended or failed", |s| match s.status {
        PlaybackStatus::Ended | PlaybackStatus::Error => true,
        PlaybackStatus::Playing => !s.seeking && s.position_ms >= 50_500,
        _ => false,
    });
    println!("after: {}", brief(&after));
    player.session.stop().unwrap();
    player.wait("idle", |s| s.status == PlaybackStatus::Idle);
    let saved = player.store.saved(1).expect("progress");
    println!("saved: {saved:?}");
    // Nothing was played up to the end.
    assert!(!saved.completed, "marked watched: {saved:?}");
}

#[test]
fn deleted_while_playing() {
    pulled_away(|path| std::fs::remove_file(path).unwrap());
}

#[test]
#[ignore = "bug: a file cut short while playing counts as watched"]
fn truncated_while_playing() {
    pulled_away(|path| {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_len(2_000_000).unwrap();
    });
}

/// Takes about 15 seconds.
#[test]
fn a_long_file_damaged_in_the_middle_is_not_watched_early() {
    let Some(player) = Player::with(|_| {}) else {
        return;
    };
    let tone: Vec<&str> = [&TONE[..], &["-t", "60", "-c:a", "aac"]].concat();
    let Some(path) = ffmpeg(player.dir.path(), &tone, "damaged.mkv") else {
        return;
    };
    let mut body = std::fs::read(&path).unwrap();
    let third = body.len() / 3;
    for (n, byte) in body[third..third * 2].iter_mut().enumerate() {
        *byte = (n * 31 % 256) as u8;
    }
    std::fs::write(&path, body).unwrap();
    player
        .session
        .open_local(&path, request(1, StartAt::Beginning, false))
        .unwrap();
    player.session.set_speed(4.0).unwrap();
    let end = player.wait("ended or failed", |s| {
        matches!(s.status, PlaybackStatus::Ended | PlaybackStatus::Error)
    });
    println!("damaged: {}", brief(&end));
    player.session.close().unwrap();
    let saved = player.store.saved(1).expect("progress");
    assert!(
        !saved.completed || end.position_ms >= 55_000,
        "stopped at {} and marked watched",
        end.position_ms
    );
}
