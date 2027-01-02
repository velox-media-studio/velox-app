//! Pure translation of [`PlayerCommand`]s into native player calls, so the
//! shell has nothing to decide.

use super::types::{LoadParams, LoadTrack, PlayerCommand, SeekTarget, VideoTrack};
use velox_player::SeekMode;

/// Property that carries [`PlayerCommand::Fence`]. The shell observes it as an
/// integer and reports every change as [`PlayerSignal::Fence`]. Written right
/// after a replacing command, it decides whether a replaced entry started:
/// `StartFile` of that entry precedes the fence if it happens at all.
/// Asynchronous `EndFile` events may arrive later.
///
/// [`PlayerSignal::Fence`]: super::types::PlayerSignal::Fence
pub const FENCE_PROPERTY: &str = "user-data/velox-fence";

/// One native call. The first failing call is the result of the command, except
/// that a failed `SetString`/`SetDouble`/`SetBool` before `Load` is ignored.
#[derive(Debug, Clone, PartialEq)]
pub enum BridgeCall {
    SetString(String, String),
    SetBool(&'static str, bool),
    SetDouble(&'static str, f64),
    Command(Vec<String>),
    /// Returns the playlist entry.
    Load(Vec<String>),
    /// Read these properties and parse each with [`Prop::parse`].
    ///
    /// [`Prop::parse`]: super::props::Prop::parse
    Read(&'static [&'static str]),
}

fn seconds(ms: f64) -> String {
    format!("{:.3}", ms / 1000.0)
}

fn track(id: Option<i64>) -> String {
    id.map_or_else(|| "no".into(), |id| id.to_string())
}

fn set(name: &str, value: impl Into<String>) -> BridgeCall {
    BridgeCall::SetString(name.into(), value.into())
}

fn command(args: &[&str]) -> BridgeCall {
    BridgeCall::Command(args.iter().map(ToString::to_string).collect())
}

impl PlayerCommand {
    pub fn bridge_calls(&self) -> Vec<BridgeCall> {
        let one = match self {
            Self::Load(params) => return load_calls(params),
            Self::SetSubtitlesHidden(hidden) => {
                let shown = if *hidden { "no" } else { "yes" };
                return vec![
                    set("sub-visibility", shown),
                    set("secondary-sub-visibility", shown),
                ];
            }
            Self::Stop => command(&["stop"]),
            Self::SetPaused(paused) => BridgeCall::SetBool("pause", *paused),
            Self::SetSpeed(speed) => BridgeCall::SetDouble("speed", *speed),
            Self::SetVolume(volume) => BridgeCall::SetDouble("volume", *volume),
            Self::SetMuted(muted) => BridgeCall::SetBool("mute", *muted),
            Self::SetCacheWait(ms) => {
                BridgeCall::SetDouble("cache-pause-wait", *ms as f64 / 1000.0)
            }
            Self::SetVideo(VideoTrack::Off) => set("vid", "no"),
            Self::SetVideo(VideoTrack::Auto) => set("vid", "auto"),
            Self::SetVideo(VideoTrack::Id(id)) => set("vid", id.to_string()),
            Self::SetAudio(id) => set("aid", id.to_string()),
            Self::SetSubtitle(id) => set("sid", track(*id)),
            Self::SetSecondarySubtitle(id) => set("secondary-sid", track(*id)),
            Self::SetAudioDelay(ms) => BridgeCall::SetDouble("audio-delay", *ms as f64 / 1000.0),
            Self::SetSubtitleDelay(ms) => BridgeCall::SetDouble("sub-delay", *ms as f64 / 1000.0),
            Self::Seek { target, mode } => {
                let (amount, base) = match target {
                    SeekTarget::Absolute(ms) => (seconds(*ms as f64), "absolute"),
                    SeekTarget::Relative(ms) => (seconds(*ms as f64), "relative"),
                };
                let precision = match mode {
                    SeekMode::Fast => "keyframes",
                    SeekMode::Exact => "exact",
                };
                command(&["seek", &amount, &format!("{base}+{precision}")])
            }
            Self::AddSubtitle {
                path,
                title,
                lang,
                select,
            } => {
                let flag = if *select { "select" } else { "auto" };
                command(&["sub-add", path, flag, title, lang])
            }
            Self::AddAudio {
                url,
                title,
                lang,
                select,
            } => {
                let flag = if *select { "select" } else { "auto" };
                command(&["audio-add", url, flag, title, lang])
            }
            Self::ReloadAudio => command(&["ao-reload"]),
            Self::SetOption { name, value } => set(name, value),
            Self::Query(kind) => BridgeCall::Read(kind.properties()),
            Self::Fence(number) => set(FENCE_PROPERTY, number.to_string()),
            Self::Run(args) => BridgeCall::Command(args.clone()),
        };
        vec![one]
    }
}

/// Session-wide settings are written first; everything that belongs to one file
/// travels in the options of `loadfile` and is dropped with the file.
/// How far before an exact seek's target the demuxer is asked to go.
pub(super) const SEEK_EARLY: &str = "hr-seek-demuxer-offset";
/// A transport stream has no index and its demuxer lands on a keyframe after
/// the place asked for. This covers keyframes up to this many seconds apart.
pub(super) const TRANSPORT_STREAM_SEEK_EARLY: &str = "2.5";

fn load_calls(params: &LoadParams) -> Vec<BridgeCall> {
    let mut options = Vec::new();
    if let Some(start) = params.start_ms {
        options.push(format!("start={}", seconds(start as f64)));
    }
    let tracks = [
        ("aid", params.audio),
        ("sid", params.subtitle),
        ("secondary-sid", params.secondary_subtitle),
    ];
    for (name, choice) in tracks {
        match choice {
            LoadTrack::Auto => {}
            LoadTrack::Off => options.push(format!("{name}=no")),
            LoadTrack::Id(id) => options.push(format!("{name}={id}")),
        }
    }
    for (name, codes) in [
        ("alang", &params.audio_languages),
        ("slang", &params.subtitle_languages),
    ] {
        // The length-prefixed form keeps the commas of the list.
        if let Some(codes) = codes {
            options.push(format!("{name}=%{}%{codes}", codes.len()));
        }
    }
    for (name, delay) in [
        ("audio-delay", params.audio_delay_ms),
        ("sub-delay", params.subtitle_delay_ms),
    ] {
        if delay != 0 {
            options.push(format!("{name}={}", seconds(delay as f64)));
        }
    }
    // Always written, so that the file before cannot leave its crop behind.
    options.push(format!("video-crop={}", params.video_crop));
    // Raised once a transport stream is open. As an option of the file, mpv
    // puts it back when the file ends.
    options.push(format!("{SEEK_EARLY}=0"));
    if params.gather_first {
        options.push("cache-pause-initial=yes".into());
    }
    if !params.video {
        options.push("vid=no".into());
    }
    options.push(format!(
        "pause={}",
        if params.paused { "yes" } else { "no" }
    ));
    let load = ["loadfile", &params.url, "replace", "-1", &options.join(",")];
    vec![
        set("force-media-title", params.title.clone()),
        BridgeCall::SetDouble("speed", params.speed),
        BridgeCall::SetDouble("volume", params.volume),
        BridgeCall::SetBool("mute", params.muted),
        BridgeCall::Load(load.iter().map(ToString::to_string).collect()),
    ]
}
