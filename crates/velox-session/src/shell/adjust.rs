//! Picture, sound, and subtitle settings, steps, the A-B loop, and details of
//! what is playing.

use crate::core::types::{AdjustCommand, Command};
use crate::session::{PlayerSession, SessionError};
use velox_player::{
    PictureSettings, PlaybackDetails, PlaybackStatus, SoundSettings, SubtitlePlacement,
    SubtitleStyle,
};

impl PlayerSession {
    /// Applies the picture settings as a whole; only changes reach the player.
    pub fn set_picture(&self, picture: PictureSettings) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::Picture(picture))
    }

    pub fn set_sound(&self, sound: SoundSettings) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::Sound(sound))
    }

    pub fn set_subtitle_style(&self, style: SubtitleStyle) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::SubtitleStyle(style))
    }

    /// Where text subtitles go, for a layout with room below the picture.
    pub fn set_subtitle_placement(&self, placement: SubtitlePlacement) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::SubtitlePlacement(placement))
    }

    /// Pauses and shows the next or the previous frame.
    pub fn step_frame(&self, backward: bool) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::StepFrame { backward })
    }

    /// Jumps to the next or previous subtitle line, if there is one.
    pub fn step_subtitle(&self, backward: bool) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::StepSubtitle { backward })
    }

    pub fn set_loop_start(&self, position_ms: u64) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::SetLoopStart(position_ms))
    }

    pub fn set_loop_end(&self, position_ms: u64) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::SetLoopEnd(position_ms))
    }

    pub fn clear_loop(&self) -> Result<(), SessionError> {
        self.adjust(AdjustCommand::ClearLoop)
    }

    /// Reads what is playing right now. Asks the player directly, without the
    /// session lock, so it can be called once a second.
    pub fn playback_details(&self) -> PlaybackDetails {
        let status = self.state().status;
        if matches!(status, PlaybackStatus::Idle | PlaybackStatus::Error) {
            return PlaybackDetails::default();
        }
        PlaybackDetails::read(|name| self.get_property_string(name).ok().flatten())
    }

    fn adjust(&self, command: AdjustCommand) -> Result<(), SessionError> {
        self.inner().send_command(Command::Adjust(command))
    }
}
