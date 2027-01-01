//! Picture, sound, and subtitle settings, how they map to the player, and what
//! the information panel reads back.

use crate::config::{PlayerPlatform, SubtitleFont};
use crate::state::{derive_video_info, parse_track_list, parse_video_params, HdrType, TrackType};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How the picture fills the view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoFit {
    /// The whole picture, with bars where the shapes differ.
    #[default]
    Fit,
    /// Fills the view and crops what does not fit.
    Fill,
    /// Fills the view and distorts the picture.
    Stretch,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Deinterlace {
    /// Only material marked as interlaced.
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PictureSettings {
    pub fit: VideoFit,
    /// Width divided by height; `None` follows the file.
    pub aspect: Option<f64>,
    /// Clockwise, on top of the rotation the file asks for: 0, 90, 180, or 270.
    pub rotation: u32,
    /// The five adjustments run from -50 to 50.
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
    pub hue: i32,
    /// Send HDR to the display as is; otherwise it is converted to SDR.
    pub hdr_passthrough: bool,
    pub deinterlace: Deinterlace,
    pub hardware_decoding: bool,
    /// Cut the black bars that are part of the video's own picture.
    pub crop_bars: bool,
}

impl Default for PictureSettings {
    fn default() -> Self {
        Self {
            fit: VideoFit::Fit,
            aspect: None,
            rotation: 0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: 0,
            hue: 0,
            hdr_passthrough: true,
            deinterlace: Deinterlace::Auto,
            hardware_decoding: true,
            crop_bars: false,
        }
    }
}

impl PictureSettings {
    /// The name of the first value out of range.
    pub fn invalid_field(&self) -> Option<&'static str> {
        if self
            .aspect
            .is_some_and(|ratio| !(0.1..=10.0).contains(&ratio))
        {
            return Some("aspect");
        }
        if ![0, 90, 180, 270].contains(&self.rotation) {
            return Some("rotation");
        }
        [
            ("brightness", self.brightness),
            ("contrast", self.contrast),
            ("saturation", self.saturation),
            ("gamma", self.gamma),
            ("hue", self.hue),
        ]
        .into_iter()
        .find(|(_, value)| !(-50..=50).contains(value))
        .map(|(name, _)| name)
    }

    /// Player properties for everything except HDR and hardware decoding,
    /// which belong to [`crate::PlayerConfig`].
    pub fn properties(&self) -> Vec<(&'static str, String)> {
        let fill = self.fit == VideoFit::Fill;
        let stretch = self.fit == VideoFit::Stretch;
        // Filling pushes the picture past the window's edges, and subtitles
        // placed by the picture would leave with it: place them by the window.
        let by_window = if fill { "yes" } else { "no" };
        vec![
            ("sub-use-margins", by_window.into()),
            ("sub-scale-with-window", by_window.into()),
            ("panscan", if fill { "1.0" } else { "0.0" }.into()),
            ("keepaspect", if stretch { "no" } else { "yes" }.into()),
            // "no" follows the file from mpv 0.40 on. Up to 0.39 it meant
            // square pixels, which would squash anamorphic films.
            (
                "video-aspect-override",
                self.aspect
                    .map_or_else(|| "no".into(), |ratio| format!("{ratio:.4}")),
            ),
            ("video-rotate", self.rotation.to_string()),
            ("brightness", self.brightness.to_string()),
            ("contrast", self.contrast.to_string()),
            ("saturation", self.saturation.to_string()),
            ("gamma", self.gamma.to_string()),
            ("hue", self.hue.to_string()),
            (
                "deinterlace",
                match self.deinterlace {
                    Deinterlace::Auto => "auto",
                    Deinterlace::On => "yes",
                    Deinterlace::Off => "no",
                }
                .into(),
            ),
        ]
    }
}

/// Centre frequencies of the equalizer bands in Hz.
pub const EQUALIZER_BANDS: [u32; 10] = [31, 62, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoundSettings {
    /// 100 to 200 percent.
    pub boost_percent: u32,
    /// Tames explosions and lifts dialogue.
    pub night_mode: bool,
    /// Gain per band of [`EQUALIZER_BANDS`], -12 to 12 dB.
    pub equalizer: [f64; 10],
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            boost_percent: 100,
            night_mode: false,
            equalizer: [0.0; 10],
        }
    }
}

/// A change to one stage of a running filter chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterCommand {
    pub label: String,
    pub name: &'static str,
    pub value: String,
    /// The filter inside the labelled graph that takes the command.
    pub filter: &'static str,
}

impl FilterCommand {
    /// Arguments of the player command that applies it.
    pub fn args(&self) -> Vec<String> {
        // Without a target every filter of the graph is asked, and one that
        // does not know the command makes the player report a failure.
        [
            "af-command",
            &self.label,
            self.name,
            &self.value,
            self.filter,
        ]
        .map(String::from)
        .to_vec()
    }
}

fn boost_factor(percent: u32) -> String {
    format!("{:.2}", f64::from(percent) / 100.0)
}

fn decibels(gain: f64) -> String {
    format!("{gain:.2}")
}

impl SoundSettings {
    pub fn invalid_field(&self) -> Option<&'static str> {
        if !(100..=200).contains(&self.boost_percent) {
            return Some("boost");
        }
        if !self
            .equalizer
            .iter()
            .all(|gain| (-12.0..=12.0).contains(gain))
        {
            return Some("equalizer");
        }
        None
    }

    /// Value of the player's `af` property. Empty with everything at its
    /// default, so the sound then passes untouched.
    ///
    /// Each stage is a filter of its own: the player keeps the stages whose
    /// text did not change when the value is written again.
    pub fn filter_chain(&self) -> String {
        if *self == Self::default() {
            return String::new();
        }
        // The top bands are above half the rate of low-rate files, and integer
        // samples would clip inside a band before the limiter sees them.
        let mut stages = vec!["@vfmt:lavfi=[aresample=48000,aformat=sample_fmts=fltp]".to_string()];
        for (index, (frequency, gain)) in EQUALIZER_BANDS.iter().zip(self.equalizer).enumerate() {
            stages.push(format!(
                "@veq{index}:lavfi=[equalizer=f={frequency}:t=o:w=1:g={}]",
                decibels(gain)
            ));
        }
        if self.night_mode {
            stages.push(
                "@vnight:lavfi=[acompressor=threshold=0.063:ratio=4:attack=10:release=300:makeup=2]"
                    .into(),
            );
        }
        stages.push(format!(
            "@vboost:lavfi=[volume=volume={}:precision=float]",
            boost_factor(self.boost_percent)
        ));
        // `level` would scale the output back up to full scale.
        stages.push(
            "@vlimit:lavfi=[alimiter=limit=0.97:level=false:latency=true,aformat=sample_fmts=fltp]"
                .into(),
        );
        stages.join(",")
    }

    /// Whether going to `next` adds or removes filters, so that commands to the
    /// running ones are not enough.
    pub fn needs_new_chain(&self, next: &Self) -> bool {
        let empty = Self::default();
        (*self == empty) != (*next == empty) || self.night_mode != next.night_mode
    }

    /// Commands that turn a running chain for `self` into one for `next`.
    pub fn commands_to(&self, next: &Self) -> Vec<FilterCommand> {
        let mut commands = Vec::new();
        for (index, (old, new)) in self.equalizer.iter().zip(next.equalizer).enumerate() {
            if decibels(*old) != decibels(new) {
                commands.push(FilterCommand {
                    label: format!("veq{index}"),
                    name: "gain",
                    value: decibels(new),
                    filter: "equalizer",
                });
            }
        }
        if self.boost_percent != next.boost_percent {
            commands.push(FilterCommand {
                label: "vboost".into(),
                name: "volume",
                value: boost_factor(next.boost_percent),
                filter: "volume",
            });
        }
        commands
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubtitleBackground {
    #[default]
    None,
    Translucent,
    Black,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleStyle {
    /// Font family; `None` uses the platform default.
    pub font: Option<String>,
    /// 60 to 180 percent.
    pub size_percent: u32,
    /// How far up from the usual place, 0 to 100 percent of the picture height.
    pub lift: u32,
    /// `0xRRGGBB`.
    pub color: u32,
    /// Outline width, 0 to 6.
    pub outline: f64,
    pub background: SubtitleBackground,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font: None,
            size_percent: 100,
            lift: 0,
            color: 0x00ff_ffff,
            outline: 1.65,
            background: SubtitleBackground::None,
        }
    }
}

impl SubtitleStyle {
    pub fn invalid_field(&self) -> Option<&'static str> {
        if self
            .font
            .as_ref()
            .is_some_and(|font| font.trim().is_empty() || font.contains('\0'))
        {
            return Some("font");
        }
        if !(60..=180).contains(&self.size_percent) {
            return Some("size");
        }
        if self.lift > 100 {
            return Some("position");
        }
        if self.color > 0x00ff_ffff {
            return Some("color");
        }
        if !(0.0..=6.0).contains(&self.outline) {
            return Some("outline");
        }
        None
    }

    /// What `sub-scale` is multiplied by for `default_font`: nothing when the
    /// user chose a font.
    pub fn font_scale(&self, default_font: &SubtitleFont) -> f64 {
        match self.font {
            Some(_) => 1.0,
            None => default_font.scale,
        }
    }

    pub fn properties(&self, default_font: &SubtitleFont) -> Vec<(&'static str, String)> {
        let (border, back) = match self.background {
            SubtitleBackground::None => ("outline-and-shadow", "#00000000"),
            SubtitleBackground::Translucent => ("background-box", "#80000000"),
            SubtitleBackground::Black => ("background-box", "#FF000000"),
        };
        vec![
            (
                "sub-font",
                self.font.as_ref().unwrap_or(&default_font.family).clone(),
            ),
            (
                "sub-scale",
                format!(
                    "{:.2}",
                    f64::from(self.size_percent) / 100.0 * self.font_scale(default_font)
                ),
            ),
            ("sub-pos", (100 - self.lift.min(100)).to_string()),
            ("sub-color", format!("#{:06X}", self.color)),
            ("sub-outline-size", format!("{:.2}", self.outline)),
            ("sub-border-style", border.into()),
            ("sub-back-color", back.into()),
        ]
    }
}

/// Where the picture and text subtitles go and how much larger the text is, as
/// the app's layout asks. The user's own choices are in [`SubtitleStyle`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SubtitlePlacement {
    /// Put the picture at the top of the window and let text subtitles use the
    /// black bar below it.
    pub below_picture: bool,
    /// 50 to 400 percent, on top of [`SubtitleStyle::size_percent`].
    pub scale_percent: u32,
    /// Keep the picture at the top of the window wherever the subtitles go.
    #[serde(default)]
    pub picture_on_top: bool,
    /// The least lift, 0 to 100, so that controls over the foot of the picture
    /// do not cover the subtitles. [`SubtitleStyle::lift`] wins when larger.
    #[serde(default)]
    pub min_lift: f64,
}

impl Default for SubtitlePlacement {
    fn default() -> Self {
        Self {
            below_picture: false,
            scale_percent: 100,
            picture_on_top: false,
            min_lift: 0.0,
        }
    }
}

impl SubtitlePlacement {
    pub fn invalid_field(&self) -> Option<&'static str> {
        if !(50..=400).contains(&self.scale_percent) {
            return Some("subtitle scale");
        }
        (!(0.0..=100.0).contains(&self.min_lift)).then_some("subtitle lift")
    }
}

/// Player properties for the picture and the subtitles together: some of them
/// depend on both. `graphic` says that the shown subtitle is made of pictures,
/// whose size neither the placement nor the font changes.
pub fn placed_properties(
    picture: &PictureSettings,
    style: &SubtitleStyle,
    placement: SubtitlePlacement,
    default_font: &SubtitleFont,
    graphic: bool,
) -> Vec<(&'static str, String)> {
    // A filled window has no black bars, so filling decides.
    let bars = picture.fit != VideoFit::Fill;
    let below = placement.below_picture && bars;
    let on_top = below || placement.picture_on_top && bars;
    let (scale, font_scale) = if graphic {
        (100, 1.0)
    } else {
        (placement.scale_percent, style.font_scale(default_font))
    };
    let mut properties = picture.properties();
    properties.extend(style.properties(default_font));
    for (name, value) in &mut properties {
        match *name {
            "sub-use-margins" if below => *value = "yes".into(),
            "sub-pos" => {
                let lift = f64::from(style.lift).max(placement.min_lift).min(100.0);
                *value = (100.0 - lift).to_string();
            }
            "sub-scale" => {
                let percent = f64::from(style.size_percent) * f64::from(scale);
                *value = format!("{:.2}", percent / 10_000.0 * font_scale);
            }
            _ => {}
        }
    }
    let force = if below { "yes" } else { "no" };
    properties.push(("sub-ass-force-margins", force.into()));
    properties.push(("video-align-y", if on_top { "-1" } else { "0" }.into()));
    properties
}

/// The repeated part of the file, in milliseconds. It only repeats once both
/// ends are set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbLoop {
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoDetails {
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub bit_depth: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    /// Bits per second right now.
    pub bitrate: Option<u64>,
    /// The format of the file's picture, not of what the screen gets; that is
    /// `output_is_hdr`.
    pub hdr: Option<HdrType>,
    /// Whether the picture now handed to the screen is HDR (PQ or HLG), after
    /// any tone mapping. `None` until a frame has been drawn, and where the
    /// renderer does not say (software drawing). It says nothing about whether
    /// the screen can show HDR.
    pub output_is_hdr: Option<bool>,
    pub dolby_vision_profile: Option<u32>,
    pub dolby_vision_level: Option<u32>,
    /// The hardware decoder in use; `None` with `hardware` false means software.
    pub hardware_decoder: Option<String>,
    pub hardware: Option<bool>,
    pub dropped_frames: Option<u64>,
    /// The picture is a still attached to a music file.
    pub album_art: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioDetails {
    pub codec: Option<String>,
    pub channels: Option<u32>,
    pub sample_rate: Option<u32>,
    /// Bits per second right now.
    pub bitrate: Option<u64>,
    /// As FFmpeg names it, which tells Atmos and DTS:X apart.
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackDetails {
    pub video: Option<VideoDetails>,
    pub audio: Option<AudioDetails>,
    pub container: Option<String>,
    pub file_size: Option<u64>,
}

/// Bits per sample of a pixel format name such as `yuv420p10` or `p010`.
fn bit_depth(format: &str) -> Option<u32> {
    let format = format.trim_end_matches("le").trim_end_matches("be");
    for (suffixes, depth) in [
        (&["p16", "p016"][..], 16),
        (&["p12", "p012"], 12),
        (&["p10", "p010", "x2rgb10"], 10),
        (&["p9"], 9),
    ] {
        if suffixes.iter().any(|suffix| format.ends_with(suffix)) {
            return Some(depth);
        }
    }
    let eight = [
        "420p", "422p", "440p", "444p", "411p", "410p", "nv12", "nv16", "nv24",
    ];
    (eight.iter().any(|suffix| format.ends_with(suffix))
        || ["rgb24", "bgr24", "rgba", "bgra", "gray"].contains(&format))
    .then_some(8)
}

impl PlaybackDetails {
    /// Builds the panel from player properties. What `read` cannot answer stays
    /// empty.
    pub fn read(read: impl Fn(&str) -> Option<String>) -> Self {
        let text = |name: &str| read(name).filter(|value| !value.is_empty());
        let number = |name: &str| {
            text(name)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
        };
        let whole = |name: &str| number(name).map(|value| value.round() as u64);
        let small = |name: &str| whole(name).and_then(|value| u32::try_from(value).ok());
        let positive = |name: &str| whole(name).filter(|value| *value > 0);

        let tracks = text("track-list")
            .and_then(|json| parse_track_list(&json))
            .unwrap_or_default();
        let selected = |kind| {
            tracks
                .iter()
                .find(|track| track.track_type == kind && track.is_selected)
        };

        let video = selected(TrackType::Video).map(|track| {
            let params = text("video-params").and_then(|json| parse_video_params(&json));
            let format = params.is_some().then(|| {
                text("video-params/hw-pixelformat").or_else(|| text("video-params/pixelformat"))
            });
            let level = text("track-list").and_then(|json| {
                let list: Value = serde_json::from_str(&json).ok()?;
                list.as_array()?
                    .iter()
                    .find(|item| item["type"] == "video" && item["selected"] == true)?
                    ["dolby-vision-level"]
                    .as_u64()
                    .and_then(|level| u32::try_from(level).ok())
            });
            let decoder = text("hwdec-current");
            VideoDetails {
                album_art: track.is_album_art,
                codec: text("video-format").or_else(|| track.codec.clone()),
                profile: track.codec_profile.clone(),
                bit_depth: format.flatten().and_then(|format| bit_depth(&format)),
                width: small("video-params/w"),
                height: small("video-params/h"),
                fps: number("container-fps").filter(|fps| *fps > 0.0),
                bitrate: positive("video-bitrate"),
                hdr: params
                    .as_ref()
                    .map(|params| derive_video_info(&tracks, params, None).hdr),
                output_is_hdr: text("video-target-params/gamma")
                    .map(|gamma| matches!(gamma.to_ascii_lowercase().as_str(), "pq" | "hlg")),
                dolby_vision_profile: track.dolby_vision_profile,
                dolby_vision_level: level,
                hardware: decoder.as_deref().map(|name| name != "no"),
                hardware_decoder: decoder.filter(|name| name != "no"),
                dropped_frames: whole("frame-drop-count")
                    .map(|shown| shown + whole("decoder-frame-drop-count").unwrap_or(0)),
            }
        });
        let audio = selected(TrackType::Audio).map(|track| AudioDetails {
            codec: text("audio-codec-name").or_else(|| track.codec.clone()),
            channels: small("audio-params/channel-count").or(track.channels),
            sample_rate: small("audio-params/samplerate"),
            bitrate: positive("audio-bitrate"),
            profile: text("current-tracks/audio/codec-profile")
                .or_else(|| track.codec_profile.clone()),
        });
        Self {
            video,
            audio,
            container: text("file-format"),
            file_size: positive("file-size"),
        }
    }
}

/// What is written for a video too large to render the usual way: the cheap
/// scalers, and none of the steps that cost a pass or memory of their own.
pub const LIGHT_RENDERING: [(&str, &str); 8] = [
    ("scale", "bilinear"),
    ("dscale", "bilinear"),
    ("cscale", "bilinear"),
    ("correct-downscaling", "no"),
    ("linear-downscaling", "no"),
    ("sigmoid-upscaling", "no"),
    ("dither", "no"),
    ("hdr-compute-peak", "no"),
];

/// Whether a video needs [`LIGHT_RENDERING`]: it has more pixels a second
/// than the platform renders well. An unknown frame rate counts as 60.
pub fn needs_light_rendering(
    platform: PlayerPlatform,
    width: u32,
    height: u32,
    fps: Option<f64>,
) -> bool {
    let limit_fps = match platform {
        PlayerPlatform::Macos | PlayerPlatform::Windows | PlayerPlatform::Linux => 120.0,
        PlayerPlatform::Ios
        | PlayerPlatform::Tvos
        | PlayerPlatform::Android
        | PlayerPlatform::HarmonyOs => 60.0,
    };
    let fps = fps
        .filter(|fps| fps.is_finite() && *fps > 0.0)
        .unwrap_or(60.0);
    f64::from(width) * f64::from(height) * fps > 4096.0 * 2160.0 * limit_fps
}

#[cfg(test)]
mod light_rendering_tests {
    use super::{needs_light_rendering, PlayerPlatform};

    #[test]
    fn only_more_pixels_a_second_than_the_platform_limit_count() {
        use PlayerPlatform::*;
        for platform in [Ios, Tvos, Android, HarmonyOs] {
            let needs = |w, h, fps| needs_light_rendering(platform, w, h, fps);
            assert!(!needs(4096, 2160, Some(60.0)), "{platform:?}");
            assert!(!needs(3840, 2160, Some(60.0)), "{platform:?}");
            assert!(needs(4096, 2160, Some(61.0)), "{platform:?}");
            assert!(needs(3840, 2160, Some(120.0)), "{platform:?}");
            assert!(needs(7680, 4320, Some(24.0)), "{platform:?}");
            // An unknown rate counts as 60.
            assert!(!needs(4096, 2160, None), "{platform:?}");
            assert!(needs(7680, 4320, None), "{platform:?}");
        }
        for platform in [Macos, Windows, Linux] {
            let needs = |w, h, fps| needs_light_rendering(platform, w, h, fps);
            assert!(!needs(4096, 2160, Some(120.0)), "{platform:?}");
            assert!(needs(4096, 2160, Some(121.0)), "{platform:?}");
            assert!(!needs(7680, 4320, Some(24.0)), "{platform:?}");
            assert!(needs(7680, 4320, Some(120.0)), "{platform:?}");
            assert!(!needs(4096, 2160, None), "{platform:?}");
            assert!(needs(7680, 4320, None), "{platform:?}");
        }
    }
}

#[cfg(test)]
mod output_tests {
    use super::PlaybackDetails;

    fn output_is_hdr(gamma: Option<&str>) -> Option<bool> {
        PlaybackDetails::read(|name| match name {
            "track-list" => Some(r#"[{"id":1,"type":"video","selected":true}]"#.to_string()),
            "video-target-params/gamma" => gamma.map(str::to_string),
            _ => None,
        })
        .video
        .expect("video")
        .output_is_hdr
    }

    #[test]
    fn the_output_is_hdr_for_pq_and_hlg_only() {
        assert_eq!(output_is_hdr(None), None);
        assert_eq!(output_is_hdr(Some("")), None);
        assert_eq!(output_is_hdr(Some("pq")), Some(true));
        assert_eq!(output_is_hdr(Some("hlg")), Some(true));
        assert_eq!(output_is_hdr(Some("srgb")), Some(false));
        assert_eq!(output_is_hdr(Some("bt.1886")), Some(false));
    }
}
