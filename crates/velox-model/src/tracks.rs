//! What a user chose to hear and read, described so that the same choice can
//! be found again in another file.

use serde::{Deserialize, Serialize};

/// What a choice of tracks applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackScope {
    /// Every episode of a show.
    Show(u64),
    /// Every version and part of a movie.
    Movie(u64),
    /// The files of one folder that belong to no movie or episode.
    Folder { source_id: u64, folder: String },
}

impl TrackScope {
    pub fn key(&self) -> String {
        match self {
            Self::Show(id) => format!("show:{id}"),
            Self::Movie(id) => format!("movie:{id}"),
            Self::Folder { source_id, folder } => format!("folder:{source_id}:{folder}"),
        }
    }

    /// The source a folder belongs to.
    pub fn source_id(&self) -> Option<u64> {
        match self {
            Self::Folder { source_id, .. } => Some(*source_id),
            Self::Show(_) | Self::Movie(_) => None,
        }
    }
}

/// Which of the selections a choice is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackSlot {
    Audio,
    Subtitle,
    SecondarySubtitle,
}

/// The broad kind of a codec.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackCodec {
    #[default]
    Other,
    Lossless,
    Dolby,
    Dts,
    Aac,
    Text,
    Ass,
    Bitmap,
}

/// A track as it was when it was chosen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackDescription {
    /// Lower-case code, `zh-hans` and `zh-hant` kept apart; `None` when the
    /// track is not labelled.
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: TrackCodec,
    pub channels: Option<u32>,
    pub commentary: bool,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Loaded from a file of its own.
    pub external: bool,
    /// What the name of that file says after the name of the video.
    pub external_tag: Option<String>,
    /// Place among the tracks of its kind, from 0, and how many there were.
    pub ordinal: u32,
    pub count: u32,
    /// The file it was chosen in, and its number there.
    pub file_id: Option<u64>,
    pub track_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackChoice {
    /// Subtitles turned off.
    Off,
    Track(TrackDescription),
}

/// Everything remembered for one scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackChoices {
    pub audio: Option<TrackChoice>,
    pub subtitle: Option<TrackChoice>,
    pub secondary: Option<TrackChoice>,
}

impl TrackChoices {
    pub fn is_empty(&self) -> bool {
        self.audio.is_none() && self.subtitle.is_none() && self.secondary.is_none()
    }

    pub fn slot(&self, slot: TrackSlot) -> Option<&TrackChoice> {
        match slot {
            TrackSlot::Audio => self.audio.as_ref(),
            TrackSlot::Subtitle => self.subtitle.as_ref(),
            TrackSlot::SecondarySubtitle => self.secondary.as_ref(),
        }
    }

    pub fn set(&mut self, slot: TrackSlot, choice: TrackChoice) {
        *match slot {
            TrackSlot::Audio => &mut self.audio,
            TrackSlot::Subtitle => &mut self.subtitle,
            TrackSlot::SecondarySubtitle => &mut self.secondary,
        } = Some(choice);
    }
}
