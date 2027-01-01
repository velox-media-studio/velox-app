//! Opens that have work to do before there is anything to resolve, and what
//! lives exactly as long as the current media.

use super::{CoreState, Handle, Inner};
use crate::core::types::{Command, MediaId, OpenSpec, OpenTarget};
use crate::core::OpenOutcome;
use crate::queue::{QueueItem, QueueStart};
use crate::session::PlaybackWatch;
use crate::session::{
    MediaHold, MediaResolver, OpenRequest, PlayerSession, ResolvedMedia, SessionError, StartAt,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// A place in line for an open. Any later open, `stop` or `close` cancels it,
/// and a cancelled one never loads anything.
pub struct PendingOpen {
    cancel: CancellationToken,
}

impl PendingOpen {
    /// Fires when this open no longer counts.
    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

/// The media that is current, and what it holds.
#[derive(Default)]
pub(super) struct Current {
    media: Option<(MediaId, Arc<ResolvedMedia>)>,
    mark: Option<MediaHold>,
    watch: Option<Box<dyn PlaybackWatch>>,
}

/// Holds that were given up. Drop them without any lock held: they call back
/// into the platform.
#[derive(Default)]
#[must_use]
pub(super) struct Released {
    _hold: Option<MediaHold>,
    _mark: Option<MediaHold>,
    _watch: Option<Box<dyn PlaybackWatch>>,
    _media: Option<Arc<ResolvedMedia>>,
}

impl Current {
    fn clear(&mut self) -> Released {
        let media = self.media.take().map(|(_, media)| media);
        Released {
            _hold: media.as_ref().and_then(|media| media.take_hold()),
            _mark: self.mark.take(),
            _watch: self.watch.take(),
            _media: media,
        }
    }
}

/// Whether a command replaces or ends what a waiting open would replace.
pub(super) fn supersedes(command: &Command<Handle>) -> bool {
    matches!(
        command,
        Command::Open(_)
            | Command::OpenQueue { .. }
            | Command::Jump(_)
            | Command::Next
            | Command::Previous
            | Command::Stop
            | Command::Close
    )
}

impl Inner {
    /// Follows the core's current media. Run after each core step, before its
    /// releases are carried out.
    pub(super) fn follow_current(&self, state: &CoreState) -> Released {
        let now = state.core.current_media();
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut released = Released::default();
        if current.media.as_ref().map(|(id, _)| *id) != now.map(|(id, _)| id) {
            released = current.clear();
            current.media = now.and_then(|(id, _)| Some((id, self.resources.media(id)?)));
        }
        // The mark is held only while the media can be playing.
        if now.is_some_and(|(_, can_play)| can_play) {
            if current.mark.is_none() {
                current.mark = current
                    .media
                    .as_ref()
                    .and_then(|(_, media)| media.make_playing_mark());
            }
        } else if let Some(mark) = current.mark.take() {
            released._mark = Some(mark);
        }
        if now.is_some_and(|(_, can_play)| can_play) {
            let current = &mut *current;
            if current.watch.is_none() {
                current.watch = current
                    .media
                    .as_ref()
                    .and_then(|(_, media)| media.make_watch());
            }
            if let (Some(watch), Some((position_ms, paused))) =
                (current.watch.as_mut(), state.core.watch_point())
            {
                watch.at(position_ms, paused);
            }
        } else if let Some(watch) = current.watch.take() {
            released._watch = Some(watch);
        }
        released
    }

    pub(super) fn release_current(&self) {
        let released = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        drop(released);
    }

    pub(super) fn cancel_claims(&self) {
        self.claim
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cancel();
    }

    /// Waits for the player to answer the load of `open_id`.
    fn wait_loaded(&self, open_id: u64) -> Result<(), SessionError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            match state.core.open_outcome(open_id) {
                Some(OpenOutcome::Loaded) => return Ok(()),
                Some(OpenOutcome::Superseded) => return Err(SessionError::Cancelled),
                Some(OpenOutcome::Failed(error)) => return Err(SessionError::Io(error.message)),
                None => {
                    state = self
                        .step_cv
                        .wait(state)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            }
        }
    }
}

impl PlayerSession {
    /// Claims the next open. This cancels the opens still waiting; what is
    /// playing now carries on until the new media is opened.
    pub fn begin_open(&self) -> Result<PendingOpen, SessionError> {
        if self.inner.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SessionError::Closed);
        }
        let mut claim = self
            .inner
            .claim
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        claim.cancel();
        *claim = CancellationToken::new();
        Ok(PendingOpen {
            cancel: claim.clone(),
        })
    }

    /// Opens media for a pending open and returns its `open_id` once the player
    /// has taken it. The id is given out here, so a cancelled open never takes
    /// one.
    ///
    /// Blocks while the media loads; do not call it from the thread that runs
    /// the player's commands.
    pub fn open_pending(
        &self,
        pending: PendingOpen,
        resolver: Arc<dyn MediaResolver>,
        request: OpenRequest,
    ) -> Result<u64, SessionError> {
        let spec = OpenSpec {
            source: resolver,
            target: OpenTarget::Resolver,
            title: request.title,
            file_id: request.file_id,
            start_at: request.start_at,
            paused: request.paused,
        };
        let open_id = self
            .inner
            .send_claimed(&pending.cancel, Command::Open(spec))?;
        self.inner.wait_loaded(open_id)?;
        Ok(open_id)
    }

    /// [`Self::open_pending`] for a whole queue: returns the `open_id` once the
    /// started item has been handed to the player, or the error that stopped
    /// it.
    pub fn open_pending_queue(
        &self,
        pending: PendingOpen,
        items: Vec<QueueItem>,
        start: impl Into<QueueStart>,
        start_at: StartAt,
        paused: bool,
    ) -> Result<u64, SessionError> {
        let command = Command::OpenQueue {
            items: Self::core_items(items),
            start: start.into(),
            start_at,
            paused,
        };
        let open_id = self.inner.send_claimed(&pending.cancel, command)?;
        self.inner.wait_loaded(open_id)?;
        Ok(open_id)
    }
}
