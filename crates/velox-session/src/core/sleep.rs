//! Sleep timer and fade. The volume sent to the player is always the user's
//! volume times the fade factor, computed in one place.

use super::attempt::Phase;
use super::*;
use velox_player::SleepTimer;

const FADE_MS: u64 = 10_000;
const FADE_STEP_MS: u64 = 200;

#[derive(Debug, Default)]
pub(super) struct Sleep {
    pub timer: SleepTimer,
    deadline: Option<u64>,
    /// Remaining whole seconds shown to the user, in milliseconds.
    pub shown_ms: Option<u64>,
}

impl<R: Clone> SessionCore<R> {
    pub(super) fn set_sleep(&mut self, timer: SleepTimer) {
        self.sleep.timer = timer;
        self.sleep.deadline = match timer {
            SleepTimer::Minutes(minutes) => Some(self.now + u64::from(minutes) * 60_000),
            _ => None,
        };
        if timer == SleepTimer::EndOfItem {
            self.cancel_prefetch();
        }
        self.queue_dirty = true;
    }

    pub(super) fn expire_sleep(&mut self) {
        if self
            .sleep
            .deadline
            .is_some_and(|deadline| deadline <= self.now)
        {
            self.fire_sleep();
        }
    }

    /// Pauses whatever is playing or about to play and turns the timer off.
    pub(super) fn fire_sleep(&mut self) {
        self.set_sleep(SleepTimer::Off);
        let going = |attempt: &Attempt<R>| !attempt.has_failed();
        if self.attempt.as_ref().is_some_and(going) {
            self.pause();
        }
    }

    pub(super) fn effective_volume(&self) -> f64 {
        let left = match self.sleep.timer {
            SleepTimer::Off => None,
            SleepTimer::Minutes(_) => self
                .sleep
                .deadline
                .map(|deadline| deadline.saturating_sub(self.now)),
            SleepTimer::EndOfItem => self.attempt.as_ref().and_then(|attempt| {
                let duration = attempt.mirror.duration_ms?;
                let playing = attempt.phase == Phase::Loaded;
                playing.then(|| duration.saturating_sub(attempt.position_ms()))
            }),
        };
        match left {
            Some(left) if left < FADE_MS => self.volume * left as f64 / FADE_MS as f64,
            _ => self.volume,
        }
    }

    /// Next moment the countdown or the fade changes by itself.
    pub(super) fn next_sleep_tick(&self) -> Option<u64> {
        let deadline = self.sleep.deadline?;
        let left = deadline.saturating_sub(self.now);
        let step = if left <= FADE_MS {
            FADE_STEP_MS
        } else {
            (left % 1_000 + 1).min(left - FADE_MS)
        };
        Some((self.now + step).min(deadline))
    }

    pub(super) fn refresh_countdown(&mut self) {
        let left = self.sleep.deadline.map(|at| at.saturating_sub(self.now));
        let shown = left.map(|left| left / 1_000 * 1_000);
        if shown != self.sleep.shown_ms {
            self.sleep.shown_ms = shown;
            self.dirty = true;
        }
    }
}
