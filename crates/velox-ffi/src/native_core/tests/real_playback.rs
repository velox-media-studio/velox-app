//! A file of a WebDAV source played by a real `libmpv` loaded from
//! `VELOX_LIBMPV`. Skipped when the variable is unset.

use std::sync::Arc;

use tokio::task::block_in_place;
use velox_player::{MpvBridge, PlayerEvent, PropertyValue};

use super::mpv::{require_libmpv, write_wav, EventSink, RealMpvBridge};
use super::playback::Clips;
use super::*;
use crate::{
    default_player_config, FfiMpvBridge, FfiPlaybackStatus, FfiPlayerListener, FfiPlayerPlatform,
    FfiPlayerSession, FfiPlayerState, FfiPropertyFormat, FfiStartAt, VeloxFfiError,
};

use crate::quality::FfiQualityBadge;

pub(super) struct Mpv(pub(super) Arc<RealMpvBridge>);

fn bridged<T>(result: Result<T, String>) -> Result<T, VeloxFfiError> {
    result.map_err(|detail| VeloxFfiError::Callback { detail })
}

impl FfiMpvBridge for Mpv {
    fn set_option(&self, name: String, value: String) -> Result<(), VeloxFfiError> {
        bridged(self.0.set_option(&name, &value))
    }
    fn set_property_string(&self, name: String, value: String) -> Result<(), VeloxFfiError> {
        bridged(self.0.set_property_string(&name, &value))
    }
    fn set_property_bool(&self, name: String, value: bool) -> Result<(), VeloxFfiError> {
        bridged(self.0.set_property_bool(&name, value))
    }
    fn set_property_double(&self, name: String, value: f64) -> Result<(), VeloxFfiError> {
        bridged(self.0.set_property_double(&name, value))
    }
    fn command(&self, args: Vec<String>) -> Result<(), VeloxFfiError> {
        bridged(self.0.command(&args))
    }
    fn initialize(&self) -> Result<(), VeloxFfiError> {
        bridged(self.0.initialize())
    }
    fn observe_property(
        &self,
        name: String,
        format: FfiPropertyFormat,
    ) -> Result<(), VeloxFfiError> {
        bridged(self.0.observe_property(&name, format.into()))
    }
    fn load_file(&self, args: Vec<String>) -> Result<i64, VeloxFfiError> {
        bridged(self.0.load_file(&args))
    }
    fn get_property_string(&self, name: String) -> Result<Option<String>, VeloxFfiError> {
        bridged(self.0.get_property_string(&name))
    }
}

pub(super) struct Silent;

impl FfiPlayerListener for Silent {
    fn on_state_changed(&self, _: FfiPlayerState) {}
    fn on_position_changed(&self, _: u64, _: Option<u64>, _: u64) {}
}

pub(super) struct Events(pub(super) Arc<FfiPlayerSession>);

impl EventSink for Events {
    fn on_event(&self, event: PlayerEvent) {
        let _ = self.0.inner.on_event(event);
    }
    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.0.inner.on_property_changed(name, value);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_webdav_file_really_plays() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let app = App::new();
    let sound = app.dir.join("sound.wav");
    write_wav(&sound, 6_000);
    // Served under a video name; the player goes by the content.
    let clips = Clips::serving(std::fs::read(&sound).unwrap()).await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let mpv = Arc::new(RealMpvBridge::new(&library).expect("libmpv"));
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

    let open_id = session
        .open_source_file(
            Arc::clone(&core),
            source,
            "Clips/a.mkv".into(),
            None,
            None,
            FfiStartAt::Beginning,
            false,
        )
        .await
        .unwrap();
    until("sound playing from the proxy", || {
        let state = session.state();
        state.status == FfiPlaybackStatus::Playing && state.position_ms >= 500
    })
    .await;
    let state = session.state();
    assert_eq!(state.open_id, open_id);
    assert_eq!(state.duration_ms, Some(6_000));
    assert!(state.current_url.unwrap().starts_with("http://127.0.0.1:"));

    block_in_place(|| {
        session.shutdown().unwrap();
        mpv.quit();
        pump.join().unwrap();
    });
}

/// Needs `ffmpeg`, which the playback checks install next to `libmpv`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_playback_details_carry_badges_of_what_plays() {
    let Some(library) = require_libmpv() else {
        return;
    };
    let app = App::new();
    let movie = app.dir.join("sixty.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=1280x720:rate=60")
        .args(["-f", "lavfi", "-i"])
        .arg("anullsrc=channel_layout=5.1:sample_rate=48000")
        .args(["-t", "6", "-c:v", "libx264", "-preset", "ultrafast"])
        .args([
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-movflags",
            "+faststart",
        ])
        .arg(&movie)
        .status()
        .expect("ffmpeg");
    assert!(made.success(), "ffmpeg");
    let clips = Clips::serving(std::fs::read(&movie).unwrap()).await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let mpv = Arc::new(RealMpvBridge::new(&library).expect("libmpv"));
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

    session
        .open_source_file(
            Arc::clone(&core),
            source,
            "Clips/a.mkv".into(),
            None,
            None,
            FfiStartAt::Beginning,
            false,
        )
        .await
        .unwrap();
    let expected = vec![
        FfiQualityBadge::Hd720,
        FfiQualityBadge::Surround51,
        FfiQualityBadge::FrameRate { fps: 60 },
    ];
    let mut seen = Vec::new();
    for _ in 0..400 {
        seen = block_in_place(|| session.playback_details()).badges;
        if seen == expected {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(seen, expected);

    block_in_place(|| {
        session.shutdown().unwrap();
        mpv.quit();
        pump.join().unwrap();
    });
}
