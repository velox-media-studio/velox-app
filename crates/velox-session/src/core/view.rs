//! What the user sees: the public state and when to publish it.

use super::attempt::{Attempt, Phase};
use super::props::Mirror;
use super::*;
use velox_player::{
    derive_video_info, same_non_progress_state, selected_audio, selected_secondary_subtitle,
    selected_subtitle, BarsState, ConnectionState, PlaybackStatus, PlayerErrorInfo,
    PlayerErrorKind, TrackType,
};
use velox_preview::bars::{Bars, FoundBars};

const POSITION_INTERVAL_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreviewFacts {
    pub open_id: u64,
    pub media: MediaId,
    pub ready: bool,
    pub has_video: bool,
    pub seekable: bool,
    pub duration_ms: Option<u64>,
    pub position_ms: u64,
    /// Where the buffer ends.
    pub buffered_ms: Option<u64>,
    /// Black bars are to be cut.
    pub crop_bars: bool,
    /// The bars already known for this media.
    pub bars: Option<Bars>,
}

impl<R: Clone> SessionCore<R> {
    /// Where the current media is and whether it is paused, once that is
    /// known and no seek is under way.
    pub(crate) fn watch_point(&self) -> Option<(u64, bool)> {
        let attempt = self.attempt.as_ref()?;
        (attempt.position_known && !attempt.mirror.seeking)
            .then(|| (self.shown_position().0, self.paused.want))
    }

    pub(super) fn status(&self) -> PlaybackStatus {
        let Some(attempt) = &self.attempt else {
            return PlaybackStatus::Idle;
        };
        match &attempt.phase {
            Phase::Resolving(_) | Phase::Preparing(_) if attempt.reload => PlaybackStatus::Loading,
            Phase::Resolving(_) | Phase::Preparing(_) => PlaybackStatus::Opening,
            Phase::Loading(_) => PlaybackStatus::Loading,
            // About to play on by itself, so it does not show as ended.
            Phase::Ended if attempt.end_wait.is_some() && !self.paused.want => {
                PlaybackStatus::Playing
            }
            Phase::Ended if attempt.end_wait.is_some() => PlaybackStatus::Paused,
            Phase::Ended => PlaybackStatus::Ended,
            Phase::OpenFailed(_) | Phase::PlayFailed(_) => PlaybackStatus::Error,
            Phase::Loaded if self.paused.want => PlaybackStatus::Paused,
            Phase::Loaded if attempt.mirror.buffering || attempt.waiting.slow_seek => {
                PlaybackStatus::Buffering
            }
            Phase::Loaded => PlaybackStatus::Playing,
        }
    }

    /// The registration of the network source being played, if it is one.
    pub(crate) fn current_registration(&self) -> Option<RegistrationId> {
        self.attempt.as_ref()?.content.registration
    }

    /// How long the last wait for data took, zero before there was one.
    pub(crate) fn last_wait_ms(&self) -> u64 {
        self.attempt
            .as_ref()
            .map_or(0, |attempt| attempt.refill.last_wait_ms)
    }

    /// The current media, and whether it can still play.
    pub(crate) fn current_media(&self) -> Option<(MediaId, bool)> {
        let attempt = self.attempt.as_ref()?;
        let can_play = !matches!(
            attempt.phase,
            Phase::Ended | Phase::OpenFailed(_) | Phase::PlayFailed(_)
        );
        Some((attempt.content.media?, can_play))
    }

    /// What the seek bar pictures follow.
    pub(crate) fn preview_facts(&self) -> Option<PreviewFacts> {
        let attempt = self.attempt.as_ref()?;
        let mirror = &attempt.mirror;
        if matches!(attempt.phase, Phase::OpenFailed(_) | Phase::PlayFailed(_)) {
            return None;
        }
        let (position_ms, buffered_ms) = self.shown_position();
        Some(PreviewFacts {
            open_id: self.open_id,
            media: attempt.content.media?,
            // The first frame is out.
            ready: attempt.restarted && matches!(attempt.phase, Phase::Loaded | Phase::Ended),
            has_video: has_video(mirror),
            seekable: mirror.seekable,
            duration_ms: mirror.duration_ms.filter(|&ms| ms > 0),
            position_ms,
            buffered_ms,
            crop_bars: self.adjust.picture.crop_bars,
            bars: attempt.content.bars.map(|found| found.bars),
        })
    }

    /// The resolver of the media that is current.
    pub(crate) fn current_resolver(&self) -> Option<R> {
        self.attempt
            .as_ref()
            .map(|attempt| attempt.origin.source.clone())
    }

    /// How the open numbered `open_id` went; `None` while it is under way.
    pub(crate) fn open_outcome(&self, open_id: u64) -> Option<OpenOutcome> {
        let attempt = self.attempt.as_ref().filter(|_| self.open_id == open_id);
        match attempt.map(|attempt| &attempt.phase) {
            None => Some(OpenOutcome::Superseded),
            Some(Phase::Resolving(_) | Phase::Preparing(_)) => None,
            Some(Phase::Loading(load)) if self.sent.contains_key(load) => None,
            Some(Phase::OpenFailed(error)) => Some(OpenOutcome::Failed(error.clone())),
            Some(_) => Some(OpenOutcome::Loaded),
        }
    }

    /// Zero while nothing is open.
    fn shown_open_id(&self) -> u64 {
        match self.attempt {
            Some(_) => self.open_id,
            None => 0,
        }
    }

    fn bars_state(&self, attempt: &Attempt<R>) -> BarsState {
        if !self.adjust.picture.crop_bars {
            return BarsState::Unknown;
        }
        if let Some(FoundBars { bars, .. }) = attempt.content.bars {
            return match bars.is_none() {
                true => BarsState::NotFound,
                false => BarsState::Found {
                    top: bars.top,
                    bottom: bars.bottom,
                    left: bars.left,
                    right: bars.right,
                },
            };
        }
        // Nothing to look at: no picture, or no way to move about in it.
        let started = attempt.restarted && matches!(attempt.phase, Phase::Loaded | Phase::Ended);
        let mirror = &attempt.mirror;
        let searchable =
            has_video(mirror) && mirror.seekable && mirror.duration_ms.is_some_and(|ms| ms > 0);
        match started && !searchable {
            true => BarsState::NotFound,
            false => BarsState::Finding,
        }
    }

    pub(super) fn derive(&self) -> PlayerState {
        let mut state = PlayerState {
            open_id: self.shown_open_id(),
            status: self.status(),
            speed: self.speed.want,
            volume: self.volume,
            is_muted: self.muted.want,
            video_enabled: self.video.want,
            picture: self.picture_settings(),
            sound: self.adjust.sound.clone(),
            subtitle_style: self.adjust.style.clone(),
            subtitle_placement: self.adjust.placement,
            queue: self.queue_view.clone().map(|mut queue| {
                queue.sleep_timer = self.sleep.timer;
                queue.sleep_remaining_ms = self.sleep.shown_ms;
                queue
            }),
            ..PlayerState::default()
        };
        let Some(attempt) = &self.attempt else {
            return state;
        };
        state.paused = self.paused.want;
        state.ab_loop = attempt.content.ab_loop;
        (state.position_ms, state.buffered_ms) = self.shown_position();
        if attempt.mirror.buffering {
            state.refill = attempt.refill.missing();
        }
        match &attempt.phase {
            Phase::Resolving(_) | Phase::Preparing(_) if !attempt.reload => {
                state.title = shown_title(&attempt.origin.display_title);
                state.current_url = attempt.url.clone();
                state.connection = attempt.connection.clone();
            }
            Phase::Resolving(_) | Phase::Preparing(_) | Phase::Loading(_) if attempt.reload => {
                state.title = shown_title(&attempt.mirror.title)
                    .or_else(|| shown_title(&attempt.origin.display_title));
                state.current_url = attempt.url.clone();
                state.connection = attempt.connection.clone();
                apply_mirror(&mut state, attempt);
                state.bars = self.bars_state(attempt);
            }
            Phase::Resolving(_) | Phase::Preparing(_) | Phase::Loading(_) => {
                state.title = shown_title(&attempt.origin.display_title);
                state.current_url = attempt.url.clone();
                state.connection = attempt.connection.clone();
            }
            Phase::OpenFailed(error) => {
                state.paused = false;
                state.title = shown_title(&attempt.origin.display_title);
                state.open_error = Some(error.clone());
                state.error = Some(PlayerErrorInfo {
                    kind: PlayerErrorKind::Other,
                    code: 0,
                    message: error.message.clone(),
                });
            }
            Phase::Loaded | Phase::Ended | Phase::PlayFailed(_) => {
                if let Phase::PlayFailed(error) = &attempt.phase {
                    state.error = Some(error.clone());
                }
                state.current_url = attempt.url.clone();
                // The requested title stands until the player has answered.
                state.title = shown_title(&attempt.mirror.title)
                    .or_else(|| shown_title(&attempt.origin.display_title));
                apply_mirror(&mut state, attempt);
                state.bars = self.bars_state(attempt);
                state.connection = attempt.connection.clone();
            }
        }
        state
    }

    /// Recomputes the shown connection from the source health, so an old value
    /// can never come back.
    fn refresh_connection(&mut self) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let connection = match &attempt.content.health {
            Health::Healthy => ConnectionState::Ok,
            Health::Reconnecting { attempts } => ConnectionState::Reconnecting {
                attempts: *attempts,
                buffered_left_ms: attempt
                    .mirror
                    .buffered_ms
                    .map(|end| end.saturating_sub(attempt.position_ms())),
            },
            Health::Failed { category, message } => ConnectionState::Lost {
                category: *category,
                message: message.clone(),
            },
        };
        if connection != attempt.connection {
            attempt.connection = connection;
            self.dirty = true;
        }
    }

    fn refresh_queue_view(&mut self) {
        // An emptied queue still has to say that the player should close.
        let shown = !self.order.items.is_empty() || self.close_requested;
        let next_key = shown.then(|| self.order.peek_next_key()).flatten();
        self.queue_view = shown.then(|| QueueState {
            current_key: self.order.current.clone(),
            index: self.order.current_index(),
            total: self.order.items.len(),
            has_previous: self.order.has_previous(),
            has_next: self.order.has_next(),
            next_title: next_key
                .as_ref()
                .and_then(|key| self.order.item(key).map(|item| item.title.clone())),
            next_key,
            revision: self.order.revision,
            mode: self.order.mode,
            after_playback: self.after,
            sleep_timer: self.sleep.timer,
            sleep_remaining_ms: None,
            finished: self.finished,
            close_requested: self.close_requested,
        });
    }

    fn is_resolving(&self) -> bool {
        self.status() == PlaybackStatus::Opening
    }

    fn shown_position(&self) -> (u64, Option<u64>) {
        match &self.attempt {
            // The last position heard may be a little short of the end. This is
            // only what is shown: what is saved stays where the player was.
            Some(attempt) if attempt.phase == Phase::Ended && attempt.seek.is_none() => (
                attempt
                    .mirror
                    .duration_ms
                    .unwrap_or_else(|| attempt.position_ms()),
                attempt.mirror.buffered_ms,
            ),
            Some(attempt) if attempt.is_open() || matches!(attempt.phase, Phase::PlayFailed(_)) => {
                (attempt.position_ms(), attempt.mirror.buffered_ms)
            }
            // A reload keeps the old position and buffer so the bar does not empty.
            Some(attempt) if attempt.reload => (attempt.position_ms(), attempt.mirror.buffered_ms),
            // A retry keeps the place it is going back to.
            Some(attempt) if attempt.again => (attempt.start_ms(), None),
            // A fresh open starts at zero until the media is found.
            Some(attempt) if !self.is_resolving() => (attempt.start_ms(), None),
            _ => (0, None),
        }
    }

    pub(super) fn publish(&mut self) {
        self.refresh_countdown();
        if self.queue_dirty {
            self.queue_dirty = false;
            self.refresh_queue_view();
            self.dirty = true;
        }
        let mut position_due = false;
        if self.dirty || self.position_moved || self.force_position {
            position_due = self.force_position
                || self.now - self.position_published_at >= POSITION_INTERVAL_MS
                || self.status() != PlaybackStatus::Playing;
            if self.dirty || position_due {
                self.refresh_connection();
            }
        }
        if self.dirty {
            self.dirty = false;
            let state = self.derive();
            if !same_non_progress_state(&self.published, &state) {
                self.published = state.clone();
                self.emit(Effect::Publish(Box::new(state)));
            }
        }
        if position_due {
            self.position_moved = false;
            self.force_position = false;
            let position = self.shown_position();
            if position != self.published_position {
                self.published_position = position;
                self.position_published_at = self.now;
                self.emit(Effect::PublishPosition {
                    position_ms: position.0,
                    buffered_ms: position.1,
                    open_id: self.shown_open_id(),
                });
            }
        }
    }
}

fn apply_mirror<R>(state: &mut PlayerState, attempt: &Attempt<R>) {
    let mirror = &attempt.mirror;
    state.duration_ms = mirror.duration_ms;
    state.seeking = mirror.seeking || attempt.seek.as_ref().is_some_and(|seek| !seek.initial);
    state.seekable = mirror.seekable;
    state.chapters = mirror.chapters.clone();
    state.current_chapter = mirror.chapter;
    state.video = derive_video_info(&mirror.tracks, &mirror.video_params, mirror.container_fps);
    if let Some((width, height)) = mirror.display_size {
        state.video.display_width = width;
        state.video.display_height = height;
    }
    state.audio_delay_ms = attempt.content.audio_delay_ms;
    state.subtitle_delay_ms = attempt.content.subtitle_delay_ms;
    state.hwdec_active = mirror.hwdec.clone();
    state.gpu_context = mirror.gpu_context.clone();
    state.active_audio_track_id = selected_audio(&mirror.tracks);
    state.active_subtitle_track_id = selected_subtitle(&mirror.tracks);
    state.secondary_subtitle_track_id = selected_secondary_subtitle(&mirror.tracks);
    state.tracks = mirror.tracks.clone();
}

fn has_video(mirror: &Mirror) -> bool {
    mirror
        .tracks
        .iter()
        .any(|track| track.track_type == TrackType::Video && !track.is_album_art)
}

fn shown_title(title: &Option<String>) -> Option<String> {
    title.clone().filter(|title| !title.is_empty())
}
