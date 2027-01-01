//! A choice of tracks carried to the next file by a real player.

use super::support::{require_libmpv, EventSink, RealMpvBridge, TestDir};
use super::{wait_for_session, NoopListener};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use velox_model::tracks::TrackChoices;
use velox_player::{
    MpvBridge, PlaybackStatus, PlayerConfig, PlayerEvent, PlayerPlatform, PropertyFormat,
    PropertyValue,
};
use velox_protocol::source::BoxFuture;
use velox_session::{
    MediaLocation, MediaResolver, PlayerSession, QueueItem, Recalled, ResolvedMedia, SessionError,
    SessionOptions, StartAt, TrackMemory, TrackWrite,
};

/// What the player was told and what it reported, in order.
#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Load(String),
    Set(String, String),
    Start,
    Selected(String, String),
    FirstFrame,
}

type Log = Arc<Mutex<Vec<Seen>>>;

struct Recording {
    mpv: Arc<RealMpvBridge>,
    log: Log,
}

impl Recording {
    fn note(&self, seen: Seen) {
        self.log.lock().expect("log").push(seen);
    }
}

impl MpvBridge for Recording {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.mpv.set_option(name, value)
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        if matches!(name, "aid" | "sid") {
            self.note(Seen::Set(name.into(), value.into()));
        }
        self.mpv.set_property_string(name, value)
    }

    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.mpv.set_property_bool(name, value)
    }

    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        self.mpv.set_property_double(name, value)
    }

    fn command(&self, args: &[String]) -> Result<(), String> {
        self.mpv.command(args)
    }

    fn initialize(&self) -> Result<(), String> {
        self.mpv.initialize()?;
        for name in ["aid", "sid"] {
            self.mpv.observe_property(name, PropertyFormat::String)?;
        }
        Ok(())
    }

    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String> {
        self.mpv.observe_property(name, format)
    }

    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        self.note(Seen::Load(args.join(" ")));
        self.mpv.load_file(args)
    }

    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        self.mpv.get_property_string(name)
    }
}

struct Sink {
    session: Arc<PlayerSession>,
    log: Log,
}

impl EventSink for Sink {
    fn on_event(&self, event: PlayerEvent) {
        let seen = match event {
            PlayerEvent::StartFile { .. } => Some(Seen::Start),
            PlayerEvent::PlaybackRestart => Some(Seen::FirstFrame),
            _ => None,
        };
        if let Some(seen) = seen {
            self.log.lock().expect("log").push(seen);
        }
        let _ = self.session.on_event(event);
    }

    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        if matches!(name, "aid" | "sid") {
            if let PropertyValue::Text(text) = &value {
                let seen = Seen::Selected(name.into(), text.clone());
                self.log.lock().expect("log").push(seen);
            }
            return;
        }
        let _ = self.session.on_property_changed(name, value);
    }
}

/// One memory for every item, as the episodes of one show have.
#[derive(Default)]
pub(super) struct Shared(Mutex<TrackChoices>);

impl TrackMemory for Shared {
    fn recall(&self) -> Recalled {
        Recalled {
            choices: self.0.lock().expect("choices").clone(),
            ..Recalled::default()
        }
    }

    fn bars(&self) -> Option<velox_session::bars::FoundBars> {
        None
    }

    fn write(&self, write: TrackWrite) -> Result<(), String> {
        if let TrackWrite::Choice(slot, choice) = write {
            self.0.lock().expect("choices").set(slot, choice);
        }
        Ok(())
    }
}

pub(super) struct File {
    pub(super) path: PathBuf,
    pub(super) memory: Arc<Shared>,
}

impl MediaResolver for File {
    fn resolve<'a>(
        &'a self,
        _cancel: tokio_util::sync::CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        Box::pin(async move {
            let media = ResolvedMedia::new(
                MediaLocation::LocalPath(self.path.clone()),
                self.path.file_name().unwrap_or_default().to_string_lossy(),
            );
            Ok(media.with_track_memory(self.memory.clone()))
        })
    }
}

/// A short video with two audio and two subtitle tracks in these languages.
fn make_video(path: &Path, languages: [&str; 2]) {
    let srt = path.with_extension("txt");
    std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:05,000\nHello\n\n").expect("write srt");
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-hide_banner", "-loglevel", "error", "-y"]);
    for source in [
        "color=size=64x36:rate=10:duration=6",
        "sine=frequency=440:duration=6",
        "sine=frequency=660:duration=6",
    ] {
        ffmpeg.args(["-f", "lavfi", "-i", source]);
    }
    for _ in 0..2 {
        ffmpeg.args(["-f", "srt", "-i"]).arg(&srt);
    }
    ffmpeg.args([
        "-map", "0", "-map", "1", "-map", "2", "-map", "3", "-map", "4",
    ]);
    ffmpeg.args(["-c:v", "mpeg4", "-c:a", "aac", "-c:s", "srt"]);
    for (index, language) in languages.iter().enumerate() {
        for kind in ["a", "s"] {
            ffmpeg.arg(format!("-metadata:s:{kind}:{index}"));
            ffmpeg.arg(format!("language={language}"));
        }
    }
    let made = ffmpeg.arg(path).status().expect("run ffmpeg");
    assert!(made.success(), "ffmpeg: {made}");
    std::fs::remove_file(srt).expect("remove srt");
}

/// What was seen from the last load up to the first frame after it.
fn opening(log: &Log) -> Vec<Seen> {
    let log = log.lock().expect("log");
    let load = log
        .iter()
        .rposition(|seen| matches!(seen, Seen::Load(_)))
        .expect("a load");
    let rest = &log[load..];
    let start = rest
        .iter()
        .position(|seen| *seen == Seen::Start)
        .expect("the file started");
    let end = rest[start..]
        .iter()
        .position(|seen| *seen == Seen::FirstFrame)
        .expect("a first frame");
    let mut seen = vec![rest[0].clone()];
    seen.extend_from_slice(&rest[start..=start + end]);
    seen
}

/// No track but `audio` and `subtitle` was ever selected while opening.
fn assert_only(opening: &[Seen], audio: &str, subtitle: &str) {
    for seen in opening {
        let (Seen::Set(name, value) | Seen::Selected(name, value)) = seen else {
            continue;
        };
        if value.parse::<i64>().is_ok() {
            let wanted = if name == "aid" { audio } else { subtitle };
            assert_eq!(value, wanted, "{name} in {opening:#?}");
        }
    }
}

#[test]
fn real_session_the_next_file_starts_with_the_chosen_tracks() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("session-memory");
    let memory = Arc::new(Shared::default());
    let items: Vec<QueueItem> = [
        ("one", ["jpn", "eng"]),
        ("two", ["jpn", "eng"]),
        ("three", ["eng", "jpn"]),
    ]
    .into_iter()
    .zip(1..)
    .map(|((name, languages), id)| {
        let path = dir.path().join(format!("{name}.mkv"));
        make_video(&path, languages);
        QueueItem {
            key: name.into(),
            title: name.into(),
            subtitle: None,
            file_id: Some(id),
            resolver: Arc::new(File {
                path,
                memory: memory.clone(),
            }),
        }
    })
    .collect();

    let log: Log = Log::default();
    let mpv = Arc::new(RealMpvBridge::new(&lib).expect("mpv"));
    let bridge = Arc::new(Recording {
        mpv: mpv.clone(),
        log: log.clone(),
    });
    let config = PlayerConfig::for_platform(PlayerPlatform::Linux);
    let options = SessionOptions::new(config, dir.path().join("cache"));
    let session =
        PlayerSession::with_options(bridge, Arc::new(NoopListener), options).expect("session");
    let pump = mpv.spawn_pump(Arc::new(Sink {
        session: session.clone(),
        log: log.clone(),
    }));

    let playing = |title: &'static str, audio: i64, subtitle: i64| {
        let description = format!("{title} with audio {audio} and subtitle {subtitle}");
        wait_for_session(&session, &description, Duration::from_secs(10), |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing
                && state.queue.and_then(|queue| queue.current_key).as_deref() == Some(title)
                && state.active_audio_track_id == Some(audio)
                && state.active_subtitle_track_id == Some(subtitle)
        });
        // Anything still on its way arrives before the next step.
        std::thread::sleep(Duration::from_millis(300));
    };

    session
        .open_queue(items, 0, StartAt::Beginning, false)
        .expect("open queue");
    wait_for_session(
        &session,
        "one playing",
        Duration::from_secs(10),
        |session| {
            let state = session.state();
            state.status == PlaybackStatus::Playing && state.tracks.len() >= 5
        },
    );
    session.select_audio_track(2).expect("audio");
    session.select_subtitle_track(Some(2)).expect("subtitle");
    playing("one", 2, 2);

    session.next().expect("next");
    playing("two", 2, 2);
    let seen = opening(&log);
    assert!(
        matches!(&seen[0], Seen::Load(args) if args.contains("alang=") && args.contains("slang=")),
        "{seen:#?}"
    );
    assert_only(&seen, "2", "2");

    // The languages change places, so the other numbers are the right ones.
    session.next().expect("next");
    playing("three", 1, 1);
    assert_only(&opening(&log), "1", "1");

    // The very file the choice was made in: its track numbers go with the load.
    session.jump("one").expect("back to one");
    playing("one", 2, 2);
    let seen = opening(&log);
    assert!(
        matches!(&seen[0], Seen::Load(args) if args.contains("aid=2") && args.contains("sid=2")),
        "{seen:#?}"
    );
    assert_only(&seen, "2", "2");

    session.close().expect("close");
    mpv.quit();
    pump.join().expect("pump");
}
