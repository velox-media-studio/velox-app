//! Controls, track selection, subtitles, and the sleep timer.

use super::resources::StoredSubtitleSource;
use super::Inner;
use crate::core::types::{Command, Input, Resource};
use crate::session::{PlayerSession, SessionError, SubtitleLocation};
use velox_player::{SeekMode, SleepTimer};

impl PlayerSession {
    /// Enables or disables video output while audio keeps playing.
    pub fn set_video_enabled(&self, enabled: bool) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetVideoEnabled(enabled))
    }

    /// Reopens the current audio output when playback is active.
    pub fn reload_audio_output(&self) -> Result<(), SessionError> {
        self.inner().send_command(Command::ReloadAudioOutput)
    }

    /// Starts or resumes playback.
    pub fn play(&self) -> Result<(), SessionError> {
        self.inner().send_command(Command::Play)
    }

    /// Pauses playback and saves progress.
    pub fn pause(&self) -> Result<(), SessionError> {
        self.inner().send_command(Command::Pause)
    }

    /// Toggles play/pause.
    pub fn toggle_play_pause(&self) -> Result<(), SessionError> {
        self.inner().send_command(Command::TogglePlayPause)
    }

    /// Seeks to an absolute position.
    pub fn seek_to(&self, position_ms: u64, mode: SeekMode) -> Result<(), SessionError> {
        self.inner()
            .send_command(Command::SeekTo { position_ms, mode })
    }

    /// Seeks relative to the current position.
    pub fn seek_relative(&self, delta_ms: i64, mode: SeekMode) -> Result<(), SessionError> {
        self.inner()
            .send_command(Command::SeekBy { delta_ms, mode })
    }

    /// Sets playback speed (0.25-4.0).
    pub fn set_speed(&self, speed: f64) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetSpeed(speed))
    }

    /// Sets volume (0-130).
    pub fn set_volume(&self, volume: f64) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetVolume(volume))
    }

    /// Sets mute state.
    pub fn set_muted(&self, muted: bool) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetMuted(muted))
    }

    /// Selects an audio track by mpv track ID.
    pub fn select_audio_track(&self, track_id: i64) -> Result<(), SessionError> {
        self.inner().send_command(Command::SelectAudio(track_id))
    }

    /// Selects the primary subtitle track, or disables it with `None`.
    pub fn select_subtitle_track(&self, track_id: Option<i64>) -> Result<(), SessionError> {
        self.inner().send_command(Command::SelectSubtitle(track_id))
    }

    /// Selects the secondary subtitle track, or disables it with `None`.
    pub fn select_secondary_subtitle(&self, track_id: Option<i64>) -> Result<(), SessionError> {
        self.inner()
            .send_command(Command::SelectSecondarySubtitle(track_id))
    }

    /// Forgets the track choices kept for what is playing. What plays stays
    /// as it is.
    pub fn forget_track_choices(&self) -> Result<(), SessionError> {
        self.inner().send_command(Command::ForgetTrackChoices)
    }

    /// Sets audio delay in milliseconds.
    pub fn set_audio_delay(&self, delay_ms: i64) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetAudioDelay(delay_ms))
    }

    /// Sets subtitle delay in milliseconds.
    pub fn set_subtitle_delay(&self, delay_ms: i64) -> Result<(), SessionError> {
        self.inner()
            .send_command(Command::SetSubtitleDelay(delay_ms))
    }

    /// Hides the subtitles for a while: during a seek bar drag, or under a
    /// notice. Not saved; a change of file, a stop and a reconnect show them.
    pub fn set_subtitles_hidden(&self, hidden: bool) -> Result<(), SessionError> {
        self.inner()
            .send_command(Command::SetSubtitlesHidden(hidden))
    }

    /// Seeks to the start of chapter `index` (0-based).
    pub fn seek_to_chapter(&self, index: u32) -> Result<(), SessionError> {
        self.inner().send_command(Command::SeekToChapter(index))
    }

    /// Sets the sleep timer.
    pub fn set_sleep_timer(&self, timer: SleepTimer) -> Result<(), SessionError> {
        self.inner().send_command(Command::SetSleepTimer(timer))
    }

    /// Re-evaluates the sleep timer against the session clock.
    pub fn refresh_sleep_timer(&self) {
        self.inner().feed_input(Input::Timer);
    }

    /// Adds an external subtitle. Blocks until the player answered or the work
    /// was cancelled.
    pub fn add_subtitle(
        &self,
        location: SubtitleLocation,
        title: Option<String>,
        lang: Option<String>,
        select: bool,
    ) -> Result<(), SessionError> {
        if self
            .inner()
            .closed
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            // Dropping the input closes an owned descriptor.
            drop(StoredSubtitleSource::from_location(location)?);
            return Err(SessionError::Closed);
        }
        let name = match &location {
            SubtitleLocation::LocalPath(path) => path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string),
            SubtitleLocation::Fd { filename, .. } => filename.clone(),
            SubtitleLocation::Source { filename, .. } => Some(filename.clone()),
        };
        let source = StoredSubtitleSource::from_location(location)?;
        let source_id = self.inner().resources.next_subtitle_source_id();
        self.inner()
            .resources
            .subtitle_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(source_id, source);
        let request = self.inner().next_request_id();
        let rx = self.inner().register_waiter(request);
        let result = self.inner().send_command(Command::AddSubtitle {
            request,
            source: source_id,
            name,
            title,
            lang,
            select,
        });
        if let Err(error) = result {
            self.inner().cancel_waiter(request);
            let source = self
                .inner()
                .resources
                .subtitle_sources
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&source_id);
            drop(source);
            return Err(error);
        }
        match rx.recv() {
            Ok(result) => {
                if result.is_err() {
                    let source = self
                        .inner()
                        .resources
                        .subtitle_sources
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .remove(&source_id);
                    drop(source);
                }
                Inner::reply_error(result)
            }
            Err(_) => {
                self.inner().cancel_waiter(request);
                Err(SessionError::Cancelled)
            }
        }
    }

    /// Adds an audio file beside the video and switches to it. It stays with
    /// the item through reloads and retries. A file that does not open or has
    /// no audio is an error, and what is playing goes on. Blocks until the
    /// player answered or the item was left.
    pub fn add_audio(
        &self,
        location: SubtitleLocation,
        title: Option<String>,
        lang: Option<String>,
    ) -> Result<(), SessionError> {
        let inner = self.inner();
        let id = inner.resources.next_subtitle_source_id();
        let unreadable = |reason: String| SessionError::InvalidArgument {
            field: "audio file",
            reason,
        };
        // Taken first: a refused call still closes an owned descriptor.
        let (url, filename) = match location {
            SubtitleLocation::LocalPath(path) => {
                let meta = std::fs::metadata(&path)
                    .and_then(|meta| std::fs::File::open(&path).map(|_| meta))
                    .map_err(|error| unreadable(format!("cannot be opened: {error}")))?;
                if !meta.is_file() {
                    return Err(unreadable("is not a file".into()));
                }
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                (path.to_string_lossy().into_owned(), name)
            }
            #[cfg(unix)]
            SubtitleLocation::Fd { fd, filename } => {
                use std::os::fd::AsRawFd;
                let file = super::descriptors::adopt(fd)?;
                let url = format!("fd://{}", file.as_raw_fd());
                inner.resources.keep_audio_file(id, file);
                (url, filename)
            }
            _ => return Err(unreadable("must be a path or a descriptor".into())),
        };
        if inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            inner.resources.release(Resource::Audio(id));
            return Err(SessionError::Closed);
        }
        let title = title.or_else(|| {
            let name = std::path::Path::new(filename.as_deref()?);
            Some(name.file_stem()?.to_string_lossy().into_owned())
        });
        let request = inner.next_request_id();
        let rx = inner.register_waiter(request);
        let sent = inner.send_command(Command::AddAudio {
            request,
            source: id,
            url,
            title,
            lang,
        });
        if let Err(error) = sent {
            inner.cancel_waiter(request);
            inner.resources.release(Resource::Audio(id));
            return Err(error);
        }
        match rx.recv() {
            Ok(result) => Inner::reply_error(result),
            Err(_) => {
                inner.cancel_waiter(request);
                Err(SessionError::Cancelled)
            }
        }
    }

    /// Stops the download asked for with `download_companion_subtitle`, which
    /// then returns `Cancelled`.
    pub fn cancel_companion_download(&self, path: &str) -> Result<(), SessionError> {
        self.inner().send_command(Command::CancelCompanionDownload {
            path: path.to_string(),
        })
    }

    /// Downloads a previously skipped companion subtitle and selects it.
    /// Blocks until it is shown or the download failed or was cancelled.
    pub fn download_companion_subtitle(&self, path: &str) -> Result<(), SessionError> {
        self.inner()
            .run_subtitle_command(|request| Command::DownloadCompanion {
                request,
                path: path.to_string(),
            })
    }
}
