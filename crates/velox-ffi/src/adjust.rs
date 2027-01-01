//! Picture, sound, and subtitle settings, steps, the A-B loop, and details of
//! what is playing.

use super::{session_error, FfiHdrType, FfiPlayerSession, VeloxFfiError};
use crate::quality::add_recorded_hdr10_plus;
use velox_player::{
    AudioDetails, Deinterlace, PictureSettings, PlaybackDetails, SoundSettings, SubtitleBackground,
    SubtitlePlacement, SubtitleStyle, VideoDetails, VideoFit, EQUALIZER_BANDS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiVideoFit {
    Fit,
    Fill,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeinterlace {
    Auto,
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSubtitleBackground {
    None,
    Translucent,
    Black,
}

/// The picture panel as a whole.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiPictureSettings {
    pub fit: FfiVideoFit,
    /// Width over height, 0.1 to 10. `None` follows the file.
    pub aspect: Option<f64>,
    /// 0, 90, 180, or 270 degrees, on top of the file's own rotation.
    pub rotation: u32,
    /// These five go from -50 to 50.
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub gamma: i32,
    pub hue: i32,
    /// Send HDR to the display as it is instead of converting it to SDR.
    pub hdr_passthrough: bool,
    pub deinterlace: FfiDeinterlace,
    pub hardware_decoding: bool,
    /// Cut the black bars that are part of the file's picture.
    #[uniffi(default = false)]
    pub crop_bars: bool,
}

/// The sound panel as a whole.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiSoundSettings {
    /// 100 to 200.
    pub boost_percent: u32,
    pub night_mode: bool,
    /// Ten gains from -12 to 12 dB, for the bands of `equalizer_band_hz`.
    pub equalizer: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiSubtitleStyle {
    /// `None` uses the platform's default font.
    pub font: Option<String>,
    /// 60 to 180.
    pub size_percent: u32,
    /// How far above the bottom, 0 to 100.
    pub lift: u32,
    /// 0xRRGGBB.
    pub color: u32,
    /// 0 to 6.
    pub outline: f64,
    pub background: FfiSubtitleBackground,
}

/// Where the picture and text subtitles go, as the layout asks.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiSubtitlePlacement {
    /// Put the picture at the top and let text subtitles use the bar below it.
    pub below_picture: bool,
    /// 50 to 400, on top of the style's own size.
    pub scale_percent: u32,
    /// Keep the picture at the top wherever the subtitles go.
    #[uniffi(default = false)]
    pub picture_on_top: bool,
    /// The least lift, 0 to 100; the style's own wins when larger.
    #[uniffi(default = 0.0)]
    pub min_lift: f64,
}

/// Fields the player does not report are `None`.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiVideoDetails {
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub bit_depth: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    /// Bits per second.
    pub bitrate: Option<u64>,
    /// The format of the file's picture.
    pub hdr: Option<FfiHdrType>,
    /// Whether the picture now handed to the screen is HDR (PQ or HLG). `None`
    /// until a frame has been drawn, or where the renderer does not say.
    #[uniffi(default = None)]
    pub output_is_hdr: Option<bool>,
    pub dolby_vision_profile: Option<u32>,
    pub dolby_vision_level: Option<u32>,
    pub hardware_decoder: Option<String>,
    /// Whether decoding runs on hardware.
    pub hardware: Option<bool>,
    pub dropped_frames: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiAudioDetails {
    pub codec: Option<String>,
    pub channels: Option<u32>,
    pub sample_rate: Option<u32>,
    /// Bits per second.
    pub bitrate: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiPlaybackDetails {
    pub video: Option<FfiVideoDetails>,
    pub audio: Option<FfiAudioDetails>,
    pub container: Option<String>,
    pub file_size: Option<u64>,
    /// Of the picture and the current audio track, already in order.
    #[uniffi(default = [])]
    pub badges: Vec<crate::quality::FfiQualityBadge>,
}

/// The centre frequencies of the equalizer, in the order of its gains.
#[uniffi::export]
pub fn equalizer_band_hz() -> Vec<u32> {
    EQUALIZER_BANDS.to_vec()
}

/// What the picture panel shows before anything is changed.
#[uniffi::export]
pub fn default_picture_settings() -> FfiPictureSettings {
    PictureSettings::default().into()
}

#[uniffi::export]
pub fn default_sound_settings() -> FfiSoundSettings {
    SoundSettings::default().into()
}

#[uniffi::export]
pub fn default_subtitle_style() -> FfiSubtitleStyle {
    SubtitleStyle::default().into()
}

#[uniffi::export]
pub fn default_subtitle_placement() -> FfiSubtitlePlacement {
    SubtitlePlacement::default().into()
}

#[uniffi::export]
impl FfiPlayerSession {
    /// Applies the picture settings; they stay for later files.
    ///
    /// Thread-safe; does not wait for the player.
    pub fn set_picture(&self, picture: FfiPictureSettings) -> Result<(), VeloxFfiError> {
        self.inner
            .set_picture(picture.into())
            .map_err(session_error)
    }

    pub fn set_sound(&self, sound: FfiSoundSettings) -> Result<(), VeloxFfiError> {
        let sound = sound.try_into()?;
        self.inner.set_sound(sound).map_err(session_error)
    }

    pub fn set_subtitle_style(&self, style: FfiSubtitleStyle) -> Result<(), VeloxFfiError> {
        self.inner
            .set_subtitle_style(style.into())
            .map_err(session_error)
    }

    /// Moves text subtitles below the picture and resizes them. Takes effect
    /// at once, also while paused, and stays for later files.
    pub fn set_subtitle_placement(
        &self,
        placement: FfiSubtitlePlacement,
    ) -> Result<(), VeloxFfiError> {
        self.inner
            .set_subtitle_placement(placement.into())
            .map_err(session_error)
    }

    /// Pauses and shows the next frame.
    pub fn step_frame_forward(&self) -> Result<(), VeloxFfiError> {
        self.inner.step_frame(false).map_err(session_error)
    }

    pub fn step_frame_backward(&self) -> Result<(), VeloxFfiError> {
        self.inner.step_frame(true).map_err(session_error)
    }

    /// Jumps to the next line of the shown subtitle. Without one, nothing
    /// happens.
    pub fn next_subtitle_line(&self) -> Result<(), VeloxFfiError> {
        self.inner.step_subtitle(false).map_err(session_error)
    }

    pub fn previous_subtitle_line(&self) -> Result<(), VeloxFfiError> {
        self.inner.step_subtitle(true).map_err(session_error)
    }

    /// Sets point A of the loop. Nothing loops until B is set too.
    pub fn set_loop_start(&self, position_ms: u64) -> Result<(), VeloxFfiError> {
        self.inner
            .set_loop_start(position_ms)
            .map_err(session_error)
    }

    /// Sets point B, which has to be after A.
    pub fn set_loop_end(&self, position_ms: u64) -> Result<(), VeloxFfiError> {
        self.inner.set_loop_end(position_ms).map_err(session_error)
    }

    pub fn clear_loop(&self) -> Result<(), VeloxFfiError> {
        self.inner.clear_loop().map_err(session_error)
    }

    /// What is playing right now. Cheap enough to call once a second.
    pub fn playback_details(&self) -> FfiPlaybackDetails {
        let mut details: FfiPlaybackDetails = self.inner.playback_details().into();
        add_recorded_hdr10_plus(&mut details.badges, || {
            let (library, file_id) = (self.library.as_ref()?, self.inner.current_file_id()?);
            library.quality_badges(file_id).ok()
        });
        details
    }
}

impl From<PictureSettings> for FfiPictureSettings {
    fn from(value: PictureSettings) -> Self {
        Self {
            fit: match value.fit {
                VideoFit::Fit => FfiVideoFit::Fit,
                VideoFit::Fill => FfiVideoFit::Fill,
                VideoFit::Stretch => FfiVideoFit::Stretch,
            },
            aspect: value.aspect,
            rotation: value.rotation,
            brightness: value.brightness,
            contrast: value.contrast,
            saturation: value.saturation,
            gamma: value.gamma,
            hue: value.hue,
            hdr_passthrough: value.hdr_passthrough,
            deinterlace: match value.deinterlace {
                Deinterlace::Auto => FfiDeinterlace::Auto,
                Deinterlace::On => FfiDeinterlace::On,
                Deinterlace::Off => FfiDeinterlace::Off,
            },
            hardware_decoding: value.hardware_decoding,
            crop_bars: value.crop_bars,
        }
    }
}

impl From<FfiPictureSettings> for PictureSettings {
    fn from(value: FfiPictureSettings) -> Self {
        Self {
            fit: match value.fit {
                FfiVideoFit::Fit => VideoFit::Fit,
                FfiVideoFit::Fill => VideoFit::Fill,
                FfiVideoFit::Stretch => VideoFit::Stretch,
            },
            aspect: value.aspect,
            rotation: value.rotation,
            brightness: value.brightness,
            contrast: value.contrast,
            saturation: value.saturation,
            gamma: value.gamma,
            hue: value.hue,
            hdr_passthrough: value.hdr_passthrough,
            deinterlace: match value.deinterlace {
                FfiDeinterlace::Auto => Deinterlace::Auto,
                FfiDeinterlace::On => Deinterlace::On,
                FfiDeinterlace::Off => Deinterlace::Off,
            },
            hardware_decoding: value.hardware_decoding,
            crop_bars: value.crop_bars,
        }
    }
}

impl From<SoundSettings> for FfiSoundSettings {
    fn from(value: SoundSettings) -> Self {
        Self {
            boost_percent: value.boost_percent,
            night_mode: value.night_mode,
            equalizer: value.equalizer.to_vec(),
        }
    }
}

impl TryFrom<FfiSoundSettings> for SoundSettings {
    type Error = VeloxFfiError;

    fn try_from(value: FfiSoundSettings) -> Result<Self, Self::Error> {
        let equalizer = value
            .equalizer
            .try_into()
            .map_err(|_| VeloxFfiError::InvalidArgument {
                field: "equalizer".into(),
                reason: "needs ten gains".into(),
            })?;
        Ok(Self {
            boost_percent: value.boost_percent,
            night_mode: value.night_mode,
            equalizer,
        })
    }
}

impl From<SubtitleStyle> for FfiSubtitleStyle {
    fn from(value: SubtitleStyle) -> Self {
        Self {
            font: value.font,
            size_percent: value.size_percent,
            lift: value.lift,
            color: value.color,
            outline: value.outline,
            background: match value.background {
                SubtitleBackground::None => FfiSubtitleBackground::None,
                SubtitleBackground::Translucent => FfiSubtitleBackground::Translucent,
                SubtitleBackground::Black => FfiSubtitleBackground::Black,
            },
        }
    }
}

impl From<FfiSubtitleStyle> for SubtitleStyle {
    fn from(value: FfiSubtitleStyle) -> Self {
        Self {
            font: value.font,
            size_percent: value.size_percent,
            lift: value.lift,
            color: value.color,
            outline: value.outline,
            background: match value.background {
                FfiSubtitleBackground::None => SubtitleBackground::None,
                FfiSubtitleBackground::Translucent => SubtitleBackground::Translucent,
                FfiSubtitleBackground::Black => SubtitleBackground::Black,
            },
        }
    }
}

impl From<SubtitlePlacement> for FfiSubtitlePlacement {
    fn from(value: SubtitlePlacement) -> Self {
        Self {
            below_picture: value.below_picture,
            scale_percent: value.scale_percent,
            picture_on_top: value.picture_on_top,
            min_lift: value.min_lift,
        }
    }
}

impl From<FfiSubtitlePlacement> for SubtitlePlacement {
    fn from(value: FfiSubtitlePlacement) -> Self {
        Self {
            below_picture: value.below_picture,
            scale_percent: value.scale_percent,
            picture_on_top: value.picture_on_top,
            min_lift: value.min_lift,
        }
    }
}

impl From<VideoDetails> for FfiVideoDetails {
    fn from(value: VideoDetails) -> Self {
        Self {
            codec: value.codec,
            profile: value.profile,
            bit_depth: value.bit_depth,
            width: value.width,
            height: value.height,
            fps: value.fps,
            bitrate: value.bitrate,
            hdr: value.hdr.map(Into::into),
            output_is_hdr: value.output_is_hdr,
            dolby_vision_profile: value.dolby_vision_profile,
            dolby_vision_level: value.dolby_vision_level,
            hardware_decoder: value.hardware_decoder,
            hardware: value.hardware,
            dropped_frames: value.dropped_frames,
        }
    }
}

impl From<AudioDetails> for FfiAudioDetails {
    fn from(value: AudioDetails) -> Self {
        Self {
            codec: value.codec,
            channels: value.channels,
            sample_rate: value.sample_rate,
            bitrate: value.bitrate,
        }
    }
}

impl From<PlaybackDetails> for FfiPlaybackDetails {
    fn from(value: PlaybackDetails) -> Self {
        Self {
            badges: crate::quality::playing_badges(&value),
            video: value.video.map(Into::into),
            audio: value.audio.map(Into::into),
            container: value.container,
            file_size: value.file_size,
        }
    }
}
