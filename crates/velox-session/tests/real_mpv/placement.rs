//! Where subtitles land in a window whose shape differs from the video's. The
//! player draws into memory at any window size through libmpv's software render
//! API; `screenshot-raw` has no black bars. Media is made with `ffmpeg`.

use super::support::{require_libmpv, RealMpvBridge, TestDir};
use super::{request, wait_for_session, RealSession};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use velox_player::{
    MpvBridge, PictureSettings, PlaybackStatus, SeekMode, SubtitleStyle, TrackType, VideoFit,
};
use velox_session::{InMemoryProgressStore, PlayerSession, StartAt, SubtitleLocation};

const LIMIT: Duration = Duration::from_secs(10);
/// mpv's own defaults, which put text subtitles in the black bars.
const WINDOW_RELATIVE: [(&str, &str); 2] =
    [("sub-use-margins", "yes"), ("sub-scale-with-window", "yes")];

/// A box in window pixels, with `right` and `bottom` past the end.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

/// Where a video of this shape sits in the window.
fn picture((width, height): (usize, usize), video: (usize, usize)) -> Area {
    let w = width.min(height * video.0 / video.1);
    let h = height.min(width * video.1 / video.0);
    let (left, top) = ((width - w) / 2, (height - h) / 2);
    Area {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}

struct Scene {
    harness: RealSession,
    dir: TestDir,
}

impl Scene {
    /// A paused dark video, `width` by 360. `options` replace the player's.
    fn new(label: &str, width: usize, options: &[(&str, &str)]) -> Option<Self> {
        let lib = require_libmpv()?;
        let dir = TestDir::new(label);
        let video = dir.path().join("dark.mp4");
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!(
                "color=0x101060:size={width}x360:rate=30:duration=20"
            ))
            .args(["-c:v", "libx264", "-preset", "ultrafast"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&video)
            .status()
            .expect("ffmpeg is needed to make test media");
        assert!(status.success(), "ffmpeg");

        let bridge = Arc::new(RealMpvBridge::new(&lib).expect("load mpv"));
        bridge.draw_into_windows();
        let store = Arc::new(InMemoryProgressStore::new());
        let harness =
            RealSession::with_bridge(bridge.clone(), dir.path(), store, vec![]).expect("start mpv");
        for (name, value) in options {
            bridge.set_property_string(name, value).expect(name);
        }
        let session = harness.session();
        session
            .open_local(video, request(401, StartAt::Beginning, true))
            .expect("open");
        wait(session, "loaded", |s| {
            !s.state().tracks.is_empty() && s.state().status == PlaybackStatus::Paused
        });
        session.seek_to(3_000, SeekMode::Exact).expect("seek");
        wait(session, "seek", |s| {
            !s.state().seeking && s.state().position_ms >= 2_900
        });
        Some(Self { harness, dir })
    }

    fn session(&self) -> &PlayerSession {
        self.harness.session()
    }

    /// Adds a subtitle file and returns its track, once it is there.
    fn add(&self, stem: &str, content: &str, select: bool) -> i64 {
        let path: PathBuf = self
            .dir
            .path()
            .join(format!("{stem}.{}", extension(content)));
        std::fs::write(&path, content).expect("write subtitle");
        let session = self.session();
        session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, select)
            .expect("add subtitle");
        let mut id = None;
        wait(session, stem, |s| {
            let tracks = s.state().tracks;
            let track = tracks.iter().find(|track| {
                track.track_type == TrackType::Subtitle && track.title.as_deref() == Some(stem)
            });
            id = track.map(|track| track.id);
            id.is_some()
        });
        id.expect("track")
    }

    /// Adds and selects a subtitle file, and waits for its line to be current.
    fn subtitle(&self, stem: &str, content: &str) -> i64 {
        let id = self.add(stem, content, true);
        wait(self.session(), stem, |s| has_text(s, "sub-text"));
        id
    }

    fn style(&self, style: SubtitleStyle) {
        let pos = f64::from(100 - style.lift);
        let scale = f64::from(style.size_percent) / 100.0;
        let session = self.session();
        session.set_subtitle_style(style).expect("style");
        wait(session, "style", |s| {
            number(s, "sub-pos") == Some(pos) && number(s, "sub-scale") == Some(scale)
        });
    }

    /// The box of the lit pixels, once the video and the text are both drawn
    /// and two renders in a row agree.
    fn lit(&self, window: (usize, usize)) -> Area {
        let bridge = self.harness.bridge.as_ref().expect("bridge");
        let deadline = Instant::now() + LIMIT;
        let mut last = None;
        loop {
            let pixels = bridge.render_window(window.0, window.1).expect("render");
            let centre = (window.1 / 2 * window.0 + window.0 / 2) * 4;
            let mut area: Option<Area> = None;
            for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                if pixel[..3].iter().all(|value| *value <= 128) {
                    continue;
                }
                let (x, y) = (index % window.0, index / window.0);
                let a = area.get_or_insert(Area {
                    left: x,
                    top: y,
                    right: x + 1,
                    bottom: y + 1,
                });
                a.left = a.left.min(x);
                a.right = a.right.max(x + 1);
                a.bottom = y + 1;
            }
            // The video is blue: without it there is no frame yet.
            if let Some(area) = area.filter(|_| pixels[centre + 2] > 48) {
                if last == Some(area) {
                    return area;
                }
                last = Some(area);
            }
            assert!(Instant::now() < deadline, "no text drawn in {window:?}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn wait(session: &PlayerSession, what: &str, predicate: impl FnMut(&PlayerSession) -> bool) {
    wait_for_session(session, what, LIMIT, predicate);
}

fn property(session: &PlayerSession, name: &str) -> Option<String> {
    session.get_property_string(name).expect("read property")
}

fn has_text(session: &PlayerSession, name: &str) -> bool {
    property(session, name).is_some_and(|text| !text.is_empty())
}

fn number(session: &PlayerSession, name: &str) -> Option<f64> {
    property(session, name)?.parse().ok()
}

fn extension(content: &str) -> &'static str {
    if content.starts_with("[Script Info]") {
        "ass"
    } else {
        "srt"
    }
}

fn srt(text: &str) -> String {
    format!("1\n00:00:01,000 --> 00:00:15,000\n{text}\n")
}

fn assert_inside(text: Area, picture: Area, what: &str) {
    eprintln!("{what}: text {text:?}, picture {picture:?}");
    assert!(
        text.left >= picture.left
            && text.right <= picture.right
            && text.top >= picture.top
            && text.bottom <= picture.bottom,
        "{what}: {text:?} leaves the picture {picture:?}"
    );
}

/// The main subtitle at three lifts, then with a second one above it.
fn check_stays_in_picture(label: &str, window: (usize, usize), video_width: usize) {
    let Some(scene) = Scene::new(label, video_width, &[]) else {
        return;
    };
    let picture = picture(window, (video_width, 360));
    let main_id = scene.subtitle("main", &srt("HHHH"));
    let mut above = picture.bottom;
    for lift in [0, 50, 100] {
        scene.style(SubtitleStyle {
            lift,
            ..Default::default()
        });
        let text = scene.lit(window);
        assert_inside(text, picture, &format!("{window:?} lift {lift}"));
        assert!(text.bottom < above, "lift {lift} did not raise the text");
        above = text.bottom;
    }

    scene.style(SubtitleStyle::default());
    let main = scene.lit(window);
    let second_id = scene.add("second", &srt("MMMM"), false);
    let session = scene.session();
    session
        .select_secondary_subtitle(Some(second_id))
        .expect("second");
    wait(session, "both", |s| {
        s.state().secondary_subtitle_track_id == Some(second_id)
            && s.state().active_subtitle_track_id == Some(main_id)
            && has_text(s, "sub-text")
            && has_text(s, "secondary-sub-text")
    });
    let both = scene.lit(window);
    assert_inside(both, picture, &format!("{window:?} with a second one"));
    let middle = (picture.top + picture.bottom) / 2;
    assert!(
        both.top < middle && both.bottom == main.bottom,
        "{main:?} {both:?}"
    );
}

#[test]
fn real_subtitles_stay_in_a_wide_picture_in_a_tall_window() {
    check_stays_in_picture("place-tall", (400, 900), 640);
}

#[test]
fn real_subtitles_stay_in_a_narrow_picture_in_a_wide_window() {
    check_stays_in_picture("place-wide", (2000, 400), 480);
}

#[test]
fn real_subtitle_size_follows_the_picture() {
    let Some(scene) = Scene::new("place-size", 640, &[]) else {
        return;
    };
    scene.subtitle("main", &srt("HHHH"));
    // Large letters, so that one pixel of rounding stays well under the limit.
    scene.style(SubtitleStyle {
        size_percent: 180,
        ..Default::default()
    });
    let shares = [(1600, 900), (800, 900), (800, 450)].map(|window| {
        let text = scene.lit(window);
        let picture = picture(window, (640, 360));
        let share = (text.bottom - text.top) as f64 / (picture.bottom - picture.top) as f64;
        eprintln!("{window:?}: text {text:?}, picture {picture:?}, share {share:.4}");
        share
    });
    let smallest = shares.into_iter().fold(f64::MAX, f64::min);
    let largest = shares.into_iter().fold(0.0, f64::max);
    assert!(largest / smallest <= 1.05, "{shares:.4?}");
}

#[test]
fn real_styled_subtitles_are_placed_as_before() {
    let ass = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, Alignment, \
MarginL, MarginR, MarginV, Outline\nStyle: Default,Arial,32,&H00FFFFFF,&H00000000,2,10,10,20,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Text\n\
Dialogue: 0,0:00:01.00,0:00:15.00,Default,MMMM\n\
Dialogue: 0,0:00:01.00,0:00:15.00,Default,{\\pos(120,60)}HHHH\n";
    let Some(before) = Scene::new("place-ass-before", 640, &WINDOW_RELATIVE) else {
        return;
    };
    let Some(after) = Scene::new("place-ass-after", 640, &[]) else {
        return;
    };
    before.subtitle("styled", ass);
    after.subtitle("styled", ass);
    let styles = [
        SubtitleStyle::default(),
        SubtitleStyle {
            size_percent: 150,
            lift: 30,
            ..Default::default()
        },
    ];
    for style in styles {
        before.style(style.clone());
        after.style(style);
        for window in [(400, 900), (2000, 400), (800, 450)] {
            let (old, new) = (before.lit(window), after.lit(window));
            eprintln!("{window:?}: styled {old:?} -> {new:?}");
            assert_eq!(old, new, "{window:?}");
        }
    }
}

/// A second styled subtitle keeps its colours, and its ordinary dialogue
/// still stands above the first.
#[test]
fn real_second_styled_subtitle_keeps_its_style_at_the_top() {
    let Some(scene) = Scene::new("place-second-ass", 640, &[]) else {
        return;
    };
    let window = (800, 450);
    scene.subtitle("main", &srt("HHHH"));
    let main = scene.lit(window);
    let ass = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, Alignment, \
MarginL, MarginR, MarginV, Outline\nStyle: Default,Arial,32,&H0000FFFF,&H00000000,2,10,10,20,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Text\n\
Dialogue: 0,0:00:01.00,0:00:15.00,Default,MMMM\n";
    let second_id = scene.add("second", ass, false);
    let session = scene.session();
    session
        .select_secondary_subtitle(Some(second_id))
        .expect("second");
    wait(session, "both", |s| {
        s.state().secondary_subtitle_track_id == Some(second_id)
            && has_text(s, "secondary-sub-text")
    });
    let both = scene.lit(window);
    assert!(
        both.top < window.1 / 4 && both.bottom == main.bottom,
        "{main:?} {both:?}"
    );
    // The file's yellow, which the plain text mpv strips to does not have.
    let bridge = scene.harness.bridge.as_ref().expect("bridge");
    let pixels = bridge.render_window(window.0, window.1).expect("render");
    let yellow = pixels[..window.0 * window.1 * 2]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[1] > 200 && (p[0] > 200) != (p[2] > 200))
        .count();
    assert!(yellow > 20, "{yellow} yellow pixels in the top half");
}

/// Filling crops the picture, so there the window is what subtitles stay in.
#[test]
fn real_subtitles_stay_in_the_window_when_the_picture_fills_it() {
    let Some(scene) = Scene::new("place-fill", 640, &[]) else {
        return;
    };
    scene.subtitle("main", &srt("HHHH HHHH HHHH HHHH HHHH HHHH HHHH HHHH"));
    let session = scene.session();
    let fit = |fit, panscan| {
        session
            .set_picture(PictureSettings {
                fit,
                ..Default::default()
            })
            .expect("picture");
        wait(session, "fit", |s| number(s, "panscan") == Some(panscan));
    };
    fit(VideoFit::Fill, 1.0);
    for window in [(2000, 400), (400, 900)] {
        let text = scene.lit(window);
        eprintln!("fill {window:?}: text {text:?}");
        assert!(
            text.left > 0 && text.right < window.0 && text.bottom < window.1,
            "{window:?}: {text:?} is cut off"
        );
    }
    fit(VideoFit::Fit, 0.0);
    let window = (400, 900);
    assert_inside(scene.lit(window), picture(window, (640, 360)), "fit again");
}
