//! Audio files the user adds beside the video.
//!
//! An added file belongs to the item: it is given to the player again after a
//! reload or retry, and let go with the item.

use super::attempt::Content;
use super::player::Sent;
use super::*;
use velox_model::tracks::TrackSlot;
use velox_player::TrackType;

#[derive(Debug, Clone)]
pub(super) struct AddedAudio {
    pub id: SubtitleSourceId,
    /// What the player is given.
    pub url: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    /// The command adding it, while unanswered.
    sent: Option<CommandId>,
    in_player: bool,
    /// The caller waiting to hear whether it could be added.
    request: Option<RequestId>,
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn add_audio(
        &mut self,
        request: RequestId,
        id: SubtitleSourceId,
        url: String,
        title: Option<String>,
        lang: Option<String>,
    ) {
        let Some(attempt) = self.attempt.as_mut() else {
            self.release(Resource::Audio(id));
            return self.reply(request, Err(RequestError::Cancelled));
        };
        attempt.content.audio_files.push(AddedAudio {
            id,
            url,
            title,
            lang,
            sent: None,
            in_player: false,
            request: Some(request),
        });
    }

    /// Gives the player the files it does not have yet, once it can take them.
    pub(super) fn add_waiting_audio(&mut self) {
        let waiting = |added: &AddedAudio| added.sent.is_none() && !added.in_player;
        if !self
            .attempt
            .as_ref()
            .is_some_and(|a| a.content.audio_files.iter().any(waiting))
        {
            return;
        }
        // A remembered choice must not take over from the file added.
        self.apply_memory();
        let Some(attempt) = self.attempt.as_ref() else {
            return;
        };
        let chosen = attempt.content.audio_file;
        let commands: Vec<_> = attempt
            .content
            .audio_files
            .iter()
            .filter(|added| waiting(added))
            .map(|added| {
                // A new file is selected; one added again only if it was.
                let select = added.request.is_some() || chosen == Some(added.id);
                let command = PlayerCommand::AddAudio {
                    url: added.url.clone(),
                    title: added.title.clone().unwrap_or_default(),
                    lang: added.lang.clone().unwrap_or_default(),
                    select,
                };
                (added.id, select, command)
            })
            .collect();
        for (file, select, command) in commands {
            if select {
                self.bake_sound();
            }
            let command = self.send(command, Sent::AudioFile(file, select));
            if let Some(added) = self.audio_file_mut(file) {
                added.sent = Some(command);
            }
        }
    }

    fn audio_file_mut(&mut self, id: SubtitleSourceId) -> Option<&mut AddedAudio> {
        let attempt = self.attempt.as_mut()?;
        attempt
            .content
            .audio_files
            .iter_mut()
            .find(|added| added.id == id)
    }

    pub(super) fn on_audio_added(
        &mut self,
        command: CommandId,
        id: SubtitleSourceId,
        selected: bool,
        error: Option<String>,
    ) {
        // An answer about a player load that is gone changes nothing.
        let Some(added) = self
            .audio_file_mut(id)
            .filter(|added| added.sent == Some(command))
        else {
            return;
        };
        added.sent = None;
        added.in_player = error.is_none();
        let request = added.request.take();
        let result = match error {
            None => Ok(()),
            Some(message) => {
                if let Some(attempt) = self.attempt.as_mut() {
                    let content = &mut attempt.content;
                    content.audio_files.retain(|added| added.id != id);
                    content.audio_file = content.audio_file.filter(|&chosen| chosen != id);
                }
                self.release(Resource::Audio(id));
                Err(RequestError::Player(format!(
                    "could not add the audio file, which may not open or hold no audio: {message}"
                )))
            }
        };
        if result.is_ok() && selected {
            if let Some(attempt) = self.attempt.as_mut() {
                attempt.content.audio_file = Some(id);
                // Its number is not the same after a reload; the file is.
                attempt.content.audio = None;
                attempt.content.memory.settle(TrackSlot::Audio);
            }
        }
        if let Some(request) = request {
            self.reply(request, result);
        }
        self.dirty = true;
    }

    /// Notes which added file, if any, the track the user picked stands for.
    /// True when it is one.
    pub(super) fn choose_audio_file(&mut self, track: i64) -> bool {
        let Some(attempt) = self.attempt.as_mut() else {
            return false;
        };
        let url = attempt
            .mirror
            .tracks
            .iter()
            .find(|t| t.track_type == TrackType::Audio && t.id == track)
            .and_then(|t| t.external_filename.as_deref());
        attempt.content.audio_file = attempt
            .content
            .audio_files
            .iter()
            .find(|added| Some(added.url.as_str()) == url)
            .map(|added| added.id);
        attempt.content.audio_file.is_some()
    }

    /// The player is losing the file: what was added is added again.
    pub(super) fn requeue_audio(&mut self, content: &mut Content) {
        for added in &mut content.audio_files {
            added.sent = None;
            added.in_player = false;
        }
    }

    pub(super) fn cancel_audio(&mut self, content: &mut Content) {
        content.audio_file = None;
        for added in std::mem::take(&mut content.audio_files) {
            if let Some(request) = added.request {
                self.reply(request, Err(RequestError::Cancelled));
            }
            self.release(Resource::Audio(added.id));
        }
    }
}
