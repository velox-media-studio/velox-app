//! Which subtitle a real player ends up showing when a file is opened.

use super::memory::{File, Shared};
use super::support::{require_libmpv, TestDir};
use super::{request, wait_for_session, RealSession};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use velox_player::{MediaTrack, PlaybackStatus, TrackType};
use velox_session::{InMemoryProgressStore, PlayerSession, QueueItem, StartAt};

const SYSTEM: [&str; 2] = ["zh-Hans-SG", "en-SG"];

/// A short video with these embedded ASS tracks, as (language, title).
fn make_video(path: &Path, embedded: &[(&str, &str)]) {
    let text = path.with_extension("txt");
    write_subtitle(&text);
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-hide_banner", "-loglevel", "error", "-y"]);
    ffmpeg.args(["-f", "lavfi", "-i", "color=size=64x36:rate=10:duration=8"]);
    ffmpeg.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=8"]);
    for _ in embedded {
        ffmpeg.args(["-f", "srt", "-i"]).arg(&text);
    }
    for input in 0..embedded.len() + 2 {
        ffmpeg.arg("-map").arg(input.to_string());
    }
    ffmpeg.args(["-c:v", "mpeg4", "-c:a", "aac", "-c:s", "ass"]);
    for (index, (language, title)) in embedded.iter().enumerate() {
        for (key, value) in [("language", language), ("title", title)] {
            ffmpeg.arg(format!("-metadata:s:s:{index}"));
            ffmpeg.arg(format!("{key}={value}"));
        }
        ffmpeg.args([format!("-disposition:s:{index}"), "0".into()]);
    }
    let made = ffmpeg.arg(path).status().expect("run ffmpeg");
    assert!(made.success(), "ffmpeg: {made}");
    std::fs::remove_file(text).expect("remove text");
}

/// SubRip text, whatever the name says; `.ass` files get a minimal script.
fn write_subtitle(path: &Path) {
    let styled = path.extension().is_some_and(|kind| kind == "ass");
    let text = if styled {
        "[Script Info]\nScriptType: v4.00+\n\n[Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
         Dialogue: 0,0:00:00.00,0:00:08.00,Default,,0,0,0,,Hello\n"
    } else {
        "1\n00:00:00,000 --> 00:00:08,000\nHello\n\n"
    };
    std::fs::write(path, text).expect("write subtitle");
}

fn selected(tracks: &[MediaTrack]) -> Option<&MediaTrack> {
    tracks
        .iter()
        .find(|track| track.track_type == TrackType::Subtitle && track.is_selected)
}

/// Waits until every file beside the video is a track, then for the choice
/// to settle.
fn settled(session: &PlayerSession, subtitles: usize) -> Vec<MediaTrack> {
    wait_for_session(session, "all subtitles", Duration::from_secs(10), |s| {
        let state = s.state();
        let found = state.tracks.iter();
        state.status == PlaybackStatus::Playing
            && found
                .filter(|t| t.track_type == TrackType::Subtitle)
                .count()
                == subtitles
    });
    std::thread::sleep(Duration::from_millis(500));
    session.state().tracks
}

/// Opens a video with these tracks and files beside it. Returns the selected
/// subtitle: the file's name, or the language of an embedded track.
fn shown(embedded: &[(&str, &str)], beside: &[&str], wanted: &[&str]) -> Option<Option<String>> {
    let lib = require_libmpv()?;
    let dir = TestDir::new("session-choice");
    let video = dir.path().join("paper-boats.mkv");
    make_video(&video, embedded);
    for name in beside {
        write_subtitle(&dir.path().join(name));
    }
    let store = Arc::new(InMemoryProgressStore::new());
    let harness =
        RealSession::new(&lib, dir.path(), store, wanted.to_vec()).expect("start real mpv");
    let session = harness.session();
    session
        .open_local(&video, request(1, StartAt::Beginning, false))
        .expect("open local");
    let tracks = settled(session, embedded.len() + beside.len());
    Some(selected(&tracks).and_then(|track| {
        match &track.external_filename {
            Some(path) => PathBuf::from(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            None => track.lang.clone(),
        }
    }))
}

#[track_caller]
fn assert_shown(embedded: &[(&str, &str)], beside: &[&str], wanted: &[&str], choice: &str) {
    if let Some(shown) = shown(embedded, beside, wanted) {
        assert_eq!(shown.as_deref(), Some(choice));
    }
}

#[test]
fn real_session_picks_a_tagged_file_in_the_system_language() {
    for name in ["paper-boats.chs.ass", "paper-boats.sc.ass"] {
        assert_shown(&[], &[name], &SYSTEM, name);
    }
}

#[test]
fn real_session_picks_the_script_of_the_system_language() {
    let beside = ["paper-boats.chs.ass", "paper-boats.cht.ass"];
    assert_shown(&[], &beside, &["zh-Hant-TW"], "paper-boats.cht.ass");
    assert_shown(&[], &beside, &["zh-Hans-SG"], "paper-boats.chs.ass");
}

#[test]
fn real_session_keeps_the_styled_embedded_track_over_plain_text() {
    let beside = ["paper-boats.chs.srt"];
    assert_shown(&[("chi", "简体")], &beside, &SYSTEM, "chi");
    assert_shown(&[("zho", "")], &beside, &SYSTEM, "zho");
}

#[test]
fn real_session_takes_the_file_over_an_embedded_track_in_another_language() {
    let beside = ["paper-boats.chs.srt"];
    assert_shown(&[("eng", "")], &beside, &SYSTEM, "paper-boats.chs.srt");
    // The title says which script a plain Chinese tag means.
    assert_shown(&[("chi", "繁體")], &beside, &SYSTEM, "paper-boats.chs.srt");
}

#[test]
fn real_player_matches_system_languages_to_three_letter_tags() {
    assert_shown(&[("eng", ""), ("chi", "")], &[], &SYSTEM, "chi");
    assert_shown(&[("eng", ""), ("zho", "")], &[], &SYSTEM, "zho");
    assert_shown(&[("eng", ""), ("jpn", "")], &[], &["ja-JP", "en-SG"], "jpn");
}

#[test]
fn real_session_a_subtitle_chosen_by_hand_stays_chosen() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-choice-kept");
    let video = dir.path().join("paper-boats.mkv");
    make_video(&video, &[("chi", "简体")]);
    write_subtitle(&dir.path().join("paper-boats.chs.srt"));
    let memory = Arc::new(Shared::default());
    let item = QueueItem {
        key: "one".into(),
        title: "one".into(),
        subtitle: None,
        file_id: Some(1),
        resolver: Arc::new(File {
            path: video,
            memory,
        }),
    };
    let open = |by_hand: bool| {
        let store = Arc::new(InMemoryProgressStore::new());
        let harness =
            RealSession::new(&lib, dir.path(), store, SYSTEM.to_vec()).expect("start real mpv");
        let session = harness.session();
        session
            .open_queue(vec![item.clone()], 0, StartAt::Beginning, false)
            .expect("open queue");
        let tracks = settled(session, 2);
        if by_hand {
            let file = tracks
                .iter()
                .find(|track| track.track_type == TrackType::Subtitle && track.is_external)
                .expect("the file");
            session
                .select_subtitle_track(Some(file.id))
                .expect("select");
        }
        let tracks = settled(session, 2);
        selected(&tracks).is_some_and(|track| track.is_external)
    };
    assert!(open(true), "chosen by hand");
    assert!(open(false), "chosen before");
}
