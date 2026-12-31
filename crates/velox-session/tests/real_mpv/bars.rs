//! Black bars and added audio files with the real player and frame decoder.

use super::*;
use std::path::PathBuf;
use std::process::Command;
use velox_session::{
    BarsState, CFrameGrabberFactory, GrabberFactory, PictureSettings, SubtitleLocation,
};

fn ffmpeg(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .status()
        .expect("ffmpeg is needed to make test media");
    assert!(status.success(), "ffmpeg {args:?}");
}

/// Grey content of `inner` size at `at` in a black picture of `outer` size.
fn boxed(
    dir: &TestDir,
    name: &str,
    inner: &str,
    outer_at: &str,
    extra: &str,
    fmt: &str,
) -> PathBuf {
    let path = dir.path().join(name);
    let source = format!("color=c=0x909090:size={inner}:rate=30:duration=20");
    let filter = format!("pad={outer_at}:black{extra}");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        &source,
        "-vf",
        &filter,
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-g",
        "30",
        "-pix_fmt",
        fmt,
        path.to_str().unwrap(),
    ]);
    path
}

fn read(session: &PlayerSession, name: &str) -> String {
    session
        .get_property_string(name)
        .expect("read property")
        .unwrap_or_default()
}

fn until(session: &PlayerSession, what: &str, ok: impl Fn(&PlayerSession) -> bool) {
    wait_for_session(session, what, Duration::from_secs(20), |s| ok(s));
}

/// `WxH+X+Y`.
fn rect(text: &str) -> Option<[u32; 4]> {
    let mut parts = text.split(['x', '+']).map(|p| p.parse().ok());
    let mut next = || parts.next().flatten();
    Some([next()?, next()?, next()?, next()?])
}

fn set(session: &PlayerSession, crop_bars: bool, hardware_decoding: bool) {
    session
        .set_picture(PictureSettings {
            crop_bars,
            hardware_decoding,
            ..PictureSettings::default()
        })
        .unwrap();
}

/// The cut lies inside the content and loses at most 4 pixels a side.
fn assert_cut(session: &PlayerSession, name: &str, [w, h, x, y]: [u32; 4]) {
    // Waits, because the player may still hold the file before.
    until(session, name, |s| {
        rect(&read(s, "video-crop")).is_some_and(|[cw, ch, cx, cy]| {
            cx >= x
                && cx <= x + 4
                && cy >= y
                && cy <= y + 4
                && cx + cw <= x + w
                && cx + cw + 4 >= x + w
                && cy + ch <= y + h
                && cy + ch + 4 >= y + h
        })
    });
    let cut = read(session, "video-crop");
    println!("{name}: content {w}x{h}+{x}+{y} cut {cut}");
}

fn assert_sub_scale(session: &PlayerSession, name: &str, wanted: f64) {
    until(session, name, |s| {
        read(s, "sub-scale")
            .parse::<f64>()
            .is_ok_and(|scale| (scale - wanted).abs() < 0.006)
    });
    println!("{name}: sub-scale {}", read(session, "sub-scale"));
}

#[test]
fn real_bars_are_cut_from_every_shape_and_restored() {
    let Some(lib) = require_libmpv() else { return };
    // Only the playback library built for the apps can fetch pictures.
    let decoder = CFrameGrabberFactory::from_library(Path::new(&lib));
    if decoder.create().is_err() {
        eprintln!("skipped: the player library has no frame functions");
        return;
    }
    let dir = TestDir::new("bars");
    let letterbox = boxed(&dir, "lb.mp4", "640x268", "640:360:0:46", "", "yuv420p");
    let pillarbox = boxed(&dir, "pb.mp4", "480x360", "640:360:80:0", "", "yuv420p");
    let anamorphic = boxed(
        &dir,
        "ana.mp4",
        "540x576",
        "720:576:90:0",
        ",setsar=64/45",
        "yuv420p",
    );
    let tenbit = boxed(
        &dir,
        "ten.mp4",
        "640x268",
        "640:360:0:46",
        "",
        "yuv420p10le",
    );
    let plain = boxed(&dir, "plain.mp4", "640x360", "640:360:0:0", "", "yuv420p");
    let rotated = dir.path().join("rot.mp4");
    ffmpeg(&[
        "-display_rotation",
        "90",
        "-i",
        letterbox.to_str().unwrap(),
        "-c",
        "copy",
        rotated.to_str().unwrap(),
    ]);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session: &PlayerSession = harness.session.as_deref().expect("session");
    session.set_bar_search(Arc::new(decoder));

    let cases = [
        (&letterbox, [640, 268, 0, 46], (640, 268)),
        (&pillarbox, [480, 360, 80, 0], (480, 360)),
        (&rotated, [640, 268, 0, 46], (640, 268)),
        (&anamorphic, [540, 576, 90, 0], (768, 576)),
        (&tenbit, [640, 268, 0, 46], (640, 268)),
    ];
    for hardware in [true, false] {
        for (index, (path, content, shown)) in cases.iter().enumerate() {
            let name = format!("case {index} hardware {hardware}");
            set(session, true, hardware);
            session
                .open_local(path, request(100 + index as u64, StartAt::Beginning, true))
                .unwrap();
            assert_cut(session, &name, *content);
            until(session, "display size", |s| {
                let video = s.state().video;
                video.display_width.abs_diff(shown.0) <= 8
                    && video.display_height.abs_diff(shown.1) <= 8
            });
            let state = session.state();
            println!(
                "{name}: {:?} shown {}x{} coded {}x{} hwdec {:?}",
                state.bars,
                state.video.display_width,
                state.video.display_height,
                state.video.width,
                state.video.height,
                state.hwdec_active
            );
            let BarsState::Found { top, left, .. } = state.bars else {
                panic!("{name}: {:?}", state.bars);
            };
            // The rotated file's bars stand at its sides.
            assert_eq!(
                index == 1 || index == 2 || index == 3,
                left > 0.0 && top == 0.0
            );

            // Text grows by what the picture standing on screen lost in height.
            let [width, height, ..] = rect(&read(session, "video-crop")).unwrap();
            let lost = if index == 2 {
                f64::from(state.video.width) / f64::from(width)
            } else {
                f64::from(state.video.height) / f64::from(height)
            };
            assert_sub_scale(session, &name, lost);

            // Off and on again while paused.
            set(session, false, hardware);
            until(session, "cut removed", |s| {
                read(s, "video-crop").is_empty()
                    || rect(&read(s, "video-crop")).is_some_and(|r| r[0] == 0)
            });
            assert_sub_scale(session, &name, 1.0);
            set(session, true, hardware);
            assert_cut(session, &name, *content);
            assert_sub_scale(session, &name, lost);
        }
    }

    // The next file has no bars and gets no cut from the one before.
    session
        .open_local(&plain, request(200, StartAt::Beginning, true))
        .unwrap();
    until(session, "no bars", |s| {
        s.state().bars == BarsState::NotFound
    });
    until(session, "full picture", |s| {
        let video = s.state().video;
        (video.display_width, video.display_height) == (640, 360)
    });
    println!("plain: video-crop '{}'", read(session, "video-crop"));
}

#[test]
fn real_added_audio_is_selected_survives_a_reload_and_bad_files_change_nothing() {
    let Some(lib) = require_libmpv() else { return };
    let dir = TestDir::new("added-audio");
    let video = boxed(&dir, "v.mp4", "640x360", "640:360:0:0", "", "yuv420p");
    let silent = boxed(&dir, "silent.mp4", "640x360", "640:360:0:0", "", "yuv420p");
    let wav = dir.path().join("dub.wav");
    ffmpeg(&[
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=20",
        wav.to_str().unwrap(),
    ]);
    let store = Arc::new(InMemoryProgressStore::new());
    let harness = RealSession::new(&lib, dir.path(), store, vec![]).expect("start mpv");
    let session: &PlayerSession = harness.session.as_deref().expect("session");
    session
        .open_local(&video, request(1, StartAt::Beginning, false))
        .unwrap();
    until(session, "playing", |s| s.state().duration_ms.is_some());
    let selected = |s: &PlayerSession| {
        let state = s.state();
        state
            .tracks
            .iter()
            .find(|t| t.is_selected && t.is_external)
            .map(|t| t.title.clone())
    };

    session
        .add_audio(SubtitleLocation::LocalPath(wav.clone()), None, None)
        .unwrap();
    until(session, "added by path", |s| selected(s).is_some());
    println!("by path: {:?}", selected(session));

    let error = session
        .add_audio(SubtitleLocation::LocalPath(silent), None, None)
        .unwrap_err();
    println!("no audio: {error}");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(selected(session), Some(Some("dub".into())));

    #[cfg(unix)]
    {
        use std::os::fd::IntoRawFd;
        let fd = std::fs::File::open(&wav).unwrap().into_raw_fd();
        session
            .add_audio(
                SubtitleLocation::Fd {
                    fd,
                    filename: Some("byfd.wav".into()),
                },
                None,
                None,
            )
            .unwrap();
        until(session, "added by fd", |s| {
            selected(s) == Some(Some("byfd".into()))
        });
        // A new item starts without what was added to the one before.
        session
            .open_local(&video, request(1, StartAt::Beginning, false))
            .unwrap();
        until(session, "next item has none", |s| {
            s.state().duration_ms.is_some() && selected(s).is_none()
        });
        println!(
            "after reopening: {} audio tracks",
            session
                .state()
                .tracks
                .iter()
                .filter(|t| t.is_external)
                .count()
        );
    }
}
