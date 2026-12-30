//! Waiting for data: when it shows, and when a lost source ends the attempt.
//! This also covers a file that is still being opened, where the player would
//! go on connecting for minutes.

use super::attempt::Phase;
use super::*;

/// A seek unfinished for this long counts as waiting for data. A quick one must
/// not flash the buffering state.
const SLOW_SEEK_MS: u64 = 500;
/// How long the player may wait without anything moving once the source has
/// given up, so that a source that comes right back is not an error.
const GIVE_UP_MS: u64 = 2_000;

#[derive(Debug, Default)]
pub(super) struct Waiting {
    /// The source reported a failure and has not been healthy since. Its next
    /// try at another read does not take that back.
    pub gave_up: Option<Health>,
    /// The pending seek has taken long enough to show.
    pub slow_seek: bool,
    /// Since when the player has waited for a lost source without progress.
    starved_since: Option<u64>,
}

impl Waiting {
    /// Position or buffer moved, so the player is still getting something.
    pub fn moved(&mut self) {
        self.starved_since = None;
    }

    /// When a seek sent at `now` counts as started. One that replaces a seek
    /// already shown as waiting keeps showing it.
    pub fn seek_since(&self, now: u64) -> u64 {
        match self.slow_seek {
            true => now.saturating_sub(SLOW_SEEK_MS),
            false => now,
        }
    }
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn check_waiting(&mut self) {
        let now = self.now;
        let paused = self.paused.want;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let loaded = attempt.phase == Phase::Loaded;
        let slow = loaded
            && attempt
                .seek
                .as_ref()
                .is_some_and(|seek| now >= seek.since + SLOW_SEEK_MS);
        if slow != attempt.waiting.slow_seek {
            attempt.waiting.slow_seek = slow;
            self.dirty = true;
        }
        // Opening is waiting for data too, paused or not.
        let loading = matches!(attempt.phase, Phase::Loading(_));
        let starved = loading || loaded && !paused && (attempt.mirror.buffering || slow);
        let Some(failure) = attempt.waiting.gave_up.as_ref().filter(|_| starved) else {
            attempt.waiting.starved_since = None;
            return;
        };
        let since = *attempt.waiting.starved_since.get_or_insert(now);
        if now >= since + GIVE_UP_MS {
            // Shown with the reason the source gave up, not its latest retry.
            attempt.content.health = failure.clone();
            let error = self.cut_short();
            self.fail_playback(error);
        }
    }

    /// The next time [`Self::check_waiting`] has something to do.
    pub(super) fn next_waiting_check(&self) -> Option<u64> {
        let attempt = self.attempt.as_ref()?;
        let loaded = attempt.phase == Phase::Loaded;
        if !loaded && !matches!(attempt.phase, Phase::Loading(_)) {
            return None;
        }
        let shown = match &attempt.seek {
            Some(seek) if loaded && !attempt.waiting.slow_seek => Some(seek.since + SLOW_SEEK_MS),
            _ => None,
        };
        let given_up = attempt.waiting.starved_since.map(|at| at + GIVE_UP_MS);
        [shown, given_up].into_iter().flatten().min()
    }
}
