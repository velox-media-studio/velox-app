//! The end of a file: is it real, and what comes next. Also queue moves and
//! resolving the next item ahead of time.

use super::attempt::{HeadStart, JobPurpose, Origin, Phase, Prefetch, StartRule};
use super::player::{interrupted, MPV_ERROR_LOADING_FAILED};
use super::types::Health;
use super::*;
use velox_player::{
    ended_far_from_duration, error_from_mpv, PlayerErrorInfo, QueueMode, SeekMode, SleepTimer,
};

/// The next item is resolved when this much of the current one is left.
const PREFETCH_MS: u64 = 60_000;

/// Shortest time between two automatic starts, so that very short files do not
/// spin.
const AUTO_START_GAP_MS: u64 = 1_000;

/// A local file has been read to its end when no more than this share of its
/// bytes, or `END_SLACK_BYTES` if that is more, lies beyond the position reached.
const END_SLACK_DIVISOR: u64 = 20;
const END_SLACK_BYTES: u64 = 1 << 20;

/// The player reports the end while the device still has about 200 ms to play.
/// Seeking back right away would cut it off; loading another file does not.
const REPLAY_DELAY_MS: u64 = 300;

impl<R: Clone> SessionCore<R> {
    /// The player ran out of data. A proxied source must first confirm that
    /// this is the end and not a broken connection.
    pub(super) fn check_end(&mut self) {
        let Some(attempt) = self.attempt.as_ref() else {
            return;
        };
        if attempt.phase != Phase::Loaded || attempt.end_check.is_some() {
            return;
        }
        let media = attempt.content.media.filter(|_| attempt.content.local);
        let work = match (attempt.content.registration, media) {
            (Some(registration), _) => Work::CheckEnd { registration },
            (None, Some(media)) => Work::MeasureFile { media },
            (None, None) => return self.conclude_end(true),
        };
        let purpose = JobPurpose::Attempt(attempt.id);
        let job = self.start_job(purpose, work);
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.end_check = Some(job);
        }
    }

    pub(super) fn conclude_end(&mut self, delivered: bool) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.phase != Phase::Loaded {
            return;
        }
        // A local file is all there is of itself, whatever its header claims,
        // so what counts is how much of it was read. A read that failed on the
        // way looks like an end to the player. A file that got shorter since it
        // was opened was cut off, wherever the player is in what is left of it.
        let content = &attempt.content;
        let shrunk = content
            .bytes_now
            .zip(content.opened_bytes)
            .is_some_and(|(now, opened)| now < opened);
        let short = shrunk
            || match attempt.end_bytes.filter(|_| content.local) {
                Some((size, reached)) => {
                    // The longer of what it was and what it is.
                    let length = size.max(content.opened_bytes.max(content.bytes_now).unwrap_or(0));
                    length.saturating_sub(reached)
                        > (length / END_SLACK_DIVISOR).max(END_SLACK_BYTES)
                }
                None => ended_far_from_duration(attempt.position_ms(), attempt.mirror.duration_ms),
            };
        if !delivered || short || !attempt.position_known {
            return self.fail_playback(self.cut_short());
        }
        attempt.phase = Phase::Ended;
        attempt.ended_at = self.now;
        attempt.seek = None;
        attempt.unseen = None;
        self.dirty = true;
        self.force_position = true;
        self.save_progress(true);
        self.after_end();
    }

    /// The error for a file that stopped before its end.
    pub(super) fn cut_short(&self) -> PlayerErrorInfo {
        let healthy = self
            .attempt
            .as_ref()
            .is_none_or(|attempt| attempt.content.health == Health::Healthy);
        if healthy {
            interrupted()
        } else {
            // The source is what broke, not the player.
            error_from_mpv(MPV_ERROR_LOADING_FAILED)
        }
    }

    pub(super) fn fail_playback(&mut self, error: PlayerErrorInfo) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        // Keep the last real position, not the target of a seek that showed
        // nothing. A retry goes to the target all the same.
        let mut wanted = attempt
            .seek
            .take()
            .filter(|seek| !seek.initial && !seek.replay)
            .map(|seek| seek.target_ms);
        if let Some(unseen) = attempt.unseen.take() {
            attempt.mirror.position_ms = unseen.was;
            // A seek still pending is the newer wish.
            wanted = wanted.or(Some(unseen.target));
        }
        // What is left of a local file does not reach further than before.
        attempt.wanted_ms = wanted.filter(|_| !attempt.content.local);
        attempt.mirror.seeking = false;
        attempt.waiting.slow_seek = false;
        if !attempt.position_known {
            attempt.mirror.position_ms = attempt.start_ms();
        }
        if let Some(job) = attempt.end_check.take() {
            self.abandon_job(job);
        }
        if let Some(attempt) = self.attempt.as_mut() {
            attempt.phase = Phase::PlayFailed(error);
        }
        self.silence_player();
        self.dirty = true;
        self.force_position = true;
        self.save_progress(true);
    }

    /// Clears everything that only holds while a file rests at its end.
    pub(super) fn leave_end(&mut self) {
        if self.finished || self.close_requested {
            self.finished = false;
            self.close_requested = false;
            self.queue_dirty = true;
        }
    }

    fn after_end(&mut self) {
        self.queue_dirty = true;
        if self.sleep.timer == SleepTimer::EndOfItem {
            return self.fire_sleep();
        }
        match self.after {
            AfterPlayback::Close => self.close_requested = true,
            AfterPlayback::Pause => self.paused.want = true,
            AfterPlayback::Next => {
                let again = self.repeats_current();
                let next = self.order.peek_auto_key();
                if !again && next.is_none() {
                    self.finished = true;
                    self.cancel_prefetch();
                } else if !self.wait_to_start(again) {
                    self.last_auto_start = Some(self.now);
                    match next {
                        _ if again => self.replay(),
                        Some(key) => self.advance_to(key),
                        None => {}
                    }
                }
            }
        }
    }

    /// Returns true when it is too early for the next automatic start.
    fn wait_to_start(&mut self, again: bool) -> bool {
        let spaced = self.last_auto_start.map_or(0, |at| at + AUTO_START_GAP_MS);
        let Some(attempt) = self.attempt.as_mut() else {
            return false;
        };
        let tail = if again {
            attempt.ended_at + REPLAY_DELAY_MS
        } else {
            0
        };
        let at = spaced.max(tail);
        attempt.end_wait = (at > self.now).then_some(at);
        attempt.end_wait.is_some()
    }

    /// Runs the end handling again once the wait is over, so that whatever the
    /// user changed meanwhile counts.
    pub(super) fn check_end_wait(&mut self) {
        let now = self.now;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.end_wait.is_some_and(|at| at <= now) {
            attempt.end_wait = None;
            self.dirty = true;
            self.force_position = true;
            self.after_end();
        }
    }

    fn repeats_current(&mut self) -> bool {
        self.order.current.is_some()
            && match self.order.mode {
                QueueMode::RepeatOne => true,
                QueueMode::RepeatAll => self.order.peek_auto_key() == self.order.current,
                _ => false,
            }
    }

    /// Plays the ended file from the beginning.
    pub(super) fn replay(&mut self) {
        if self.can_seek() {
            self.seek(SeekTarget::Absolute(0), SeekMode::Exact);
        } else {
            self.reload(StartRule::Beginning);
        }
    }

    /// Moves to the next item; the pause wish carries over.
    pub(super) fn advance(&mut self) {
        self.order.remember_current_for_history();
        if let Some(key) = self.order.next_key() {
            self.open_key(key);
        }
    }

    /// Moves on by itself to `key`, which `peek_auto_key` named.
    fn advance_to(&mut self, key: String) {
        self.order.remember_current_for_history();
        if self.order.mode == QueueMode::Shuffle {
            self.order.next_key();
        }
        self.open_key(key);
    }

    /// Makes `key` current and opens it.
    pub(super) fn open_key(&mut self, key: String) {
        self.order.set_current(key.clone());
        self.queue_dirty = true;
        let Some(item) = self.order.item(&key) else {
            return;
        };
        let origin = Origin {
            source: item.source.clone(),
            title: Some(item.title.clone()),
            display_title: Some(item.title.clone()),
            file_id: item.file_id,
            key,
        };
        let head = self.take_prefetch(&origin.key);
        self.begin(origin, StartRule::Auto, head);
    }

    fn take_prefetch(&mut self, key: &str) -> Option<HeadStart> {
        self.prefetch_failed = None;
        if self.prefetch.as_ref().is_some_and(|next| next.key == key) {
            return self.prefetch.take().map(|next| next.head);
        }
        self.cancel_prefetch();
        None
    }

    pub(super) fn cancel_prefetch(&mut self) {
        self.prefetch_failed = None;
        match self.prefetch.take().map(|next| next.head) {
            Some(HeadStart::Job(job)) => self.abandon_job(job),
            Some(HeadStart::Media(resolved)) => self.release(Resource::Media(resolved.media)),
            None => {}
        }
    }

    /// The queue changed without touching the attempt.
    pub(super) fn on_queue_edited(&mut self) {
        if let Some(attempt) = &self.attempt {
            self.order.adopt_current(&attempt.origin.key);
        }
        self.prefetch_failed = None;
        // Any edit may change which item follows, especially after a removal
        // or in shuffle mode, so the early resolution is let go.
        self.cancel_prefetch();
        if self.order.peek_auto_key().is_some() {
            self.finished = false;
        }
        self.queue_dirty = true;
    }

    /// Whether playback goes on to another item by itself.
    fn wants_next(&mut self) -> bool {
        self.after == AfterPlayback::Next
            && self.sleep.timer != SleepTimer::EndOfItem
            && !self.repeats_current()
    }

    pub(super) fn pump_prefetch(&mut self) {
        let wanted = self.wants_next();
        let Some(attempt) = &self.attempt else {
            return;
        };
        let Some(duration) = attempt.mirror.duration_ms else {
            return;
        };
        let left = duration.saturating_sub(attempt.position_ms());
        if attempt.phase != Phase::Loaded
            || !attempt.position_known
            || left == 0
            || left > PREFETCH_MS
            || self.prefetch.is_some()
            || self.closing
            || !wanted
        {
            return;
        }
        let Some(key) = self.order.peek_auto_key() else {
            return;
        };
        if self.order.current.as_ref() == Some(&key) || self.prefetch_failed.as_ref() == Some(&key)
        {
            return;
        }
        let Some(source) = self.order.item(&key).map(|item| item.source.clone()) else {
            return;
        };
        let job = self.start_job(
            JobPurpose::Prefetch,
            Work::Resolve {
                source,
                again: false,
            },
        );
        self.prefetch = Some(Prefetch {
            key,
            head: HeadStart::Job(job),
        });
    }

    pub(super) fn on_prefetched(&mut self, job: JobId, result: JobResult) {
        let Some(prefetch) = self.prefetch.take() else {
            return;
        };
        if !matches!(prefetch.head, HeadStart::Job(waiting) if waiting == job) {
            self.prefetch = Some(prefetch);
            return;
        }
        match result {
            JobResult::Resolved(resolved) => {
                self.prefetch = Some(Prefetch {
                    key: prefetch.key,
                    head: HeadStart::Media(resolved),
                });
            }
            // Opening the item later tries again and reports the error.
            _ => self.prefetch_failed = Some(prefetch.key),
        }
    }
}
