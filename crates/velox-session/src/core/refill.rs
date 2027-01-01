//! How much to buffer before playing on after running out.
//!
//! mpv plays on after a second of data, which on a link slower than the file
//! means stopping again a second later. The wait it uses, `cache-pause-wait`,
//! is read on every check, so it is set here from how fast data has been
//! arriving and how fast this part of the file uses it up.
//!
//! `cache-pause-wait` counts seconds of the film, not of the clock: a link at a
//! third of the file's rate takes three seconds to gather one. The limits here
//! are on the clock, and turned into the film's seconds at the measured speed.

use velox_protocol::Demand;

/// What mpv does by itself, and what a fast link keeps.
pub(crate) const PLAIN_WAIT_MS: u64 = 1_000;
/// Shortest and longest time a wait on a slow link should take.
const LEAST_WAIT_MS: f64 = 2_000.0;
const MOST_WAIT_MS: u64 = 15_000;
/// The most after opening or seeking, where someone is watching for a picture.
const MOST_AFTER_JUMP_MS: u64 = 5_000;
/// A wait should buy about this long without another.
const UNBROKEN_MS: f64 = 30_000.0;
/// A link this many times faster than the file needs no longer wait.
const AMPLE: f64 = 1.5;
/// Playing on this far ends the time after a jump.
const SETTLED_MS: u64 = 1_000;
/// A smaller change is not worth writing to the player.
const STEP_MS: u64 = 500;

/// One reading of the player's cache, with what the source measured.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CacheSample {
    /// Buffered ahead of the position, in time and in bytes.
    pub buffered_ms: u64,
    pub bytes: u64,
    /// The player is not reading: its cache is full, or the file is all read.
    pub idle: bool,
    /// Bytes per second the source delivers while read.
    pub speed: Option<u64>,
    /// Length of the whole file in bytes.
    pub length: Option<u64>,
}

impl CacheSample {
    /// Reads mpv's `demuxer-cache-state`.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let state = value.as_object()?;
        let number = |key: &str| state.get(key).and_then(serde_json::Value::as_f64);
        Some(Self {
            buffered_ms: (number("cache-duration").unwrap_or(0.0).max(0.0) * 1000.0) as u64,
            bytes: number("fw-bytes").unwrap_or(0.0).max(0.0) as u64,
            idle: state.get("idle").and_then(serde_json::Value::as_bool) == Some(true),
            speed: None,
            length: None,
        })
    }

    /// How badly more connections are wanted.
    pub(crate) fn demand(&self) -> Demand {
        match self.buffered_ms {
            _ if self.idle => Demand::Sated,
            60_000.. => Demand::Sated,
            30_000.. => Demand::Steady,
            10_000.. => Demand::Short,
            _ => Demand::Starved,
        }
    }

    /// Bytes per second of playback: what is buffered says it for the part
    /// coming up, the whole file otherwise.
    fn need(&self, duration_ms: Option<u64>) -> Option<f64> {
        if self.buffered_ms >= 500 && self.bytes > 0 {
            return Some(self.bytes as f64 * 1000.0 / self.buffered_ms as f64);
        }
        let duration = duration_ms.filter(|&ms| ms > 0)?;
        Some(self.length? as f64 * 1000.0 / duration as f64)
    }
}

/// The seconds of film to gather, in milliseconds, on a link delivering `speed`
/// to a file using `need`.
fn wait_ms(speed: Option<u64>, need: Option<f64>, jumped: bool) -> u64 {
    let (Some(speed), Some(need)) = (speed.filter(|&speed| speed > 0), need) else {
        return PLAIN_WAIT_MS;
    };
    let ratio = speed as f64 / need.max(1.0);
    if ratio >= AMPLE {
        return PLAIN_WAIT_MS;
    }
    // With this much buffered, the shortfall takes that long to use it up.
    let film = (UNBROKEN_MS * (1.0 - ratio)).max(0.0);
    let clock = (film / ratio)
        .clamp(LEAST_WAIT_MS, MOST_WAIT_MS as f64)
        .min(longest(jumped) as f64);
    ((clock * ratio).round() as u64).max(PLAIN_WAIT_MS)
}

/// The longest a wait may last.
fn longest(jumped: bool) -> u64 {
    match jumped {
        true => MOST_AFTER_JUMP_MS,
        false => MOST_WAIT_MS,
    }
}

/// The waiting of one file.
#[derive(Debug, Clone)]
pub(crate) struct Refill {
    /// Just opened or sought, and not yet playing on from there.
    jumped: bool,
    from: Option<u64>,
    buffered_ms: u64,
    target_ms: u64,
    waiting_since: Option<u64>,
    /// How long the last wait for data took.
    pub last_wait_ms: u64,
}

impl Default for Refill {
    fn default() -> Self {
        Self {
            jumped: true,
            from: None,
            buffered_ms: 0,
            target_ms: PLAIN_WAIT_MS,
            waiting_since: None,
            last_wait_ms: 0,
        }
    }
}

impl Refill {
    pub fn jumped(&mut self) {
        self.jumped = true;
        self.from = None;
    }

    /// The player started or stopped waiting for data.
    pub fn waiting(&mut self, waiting: bool, now: u64) {
        match (waiting, self.waiting_since) {
            (true, None) => self.waiting_since = Some(now),
            (false, Some(since)) => {
                self.last_wait_ms = now.saturating_sub(since);
                self.waiting_since = None;
            }
            _ => {}
        }
    }

    /// The wait the player should use now, when it differs enough from `set`.
    pub fn sample(
        &mut self,
        sample: CacheSample,
        position_ms: u64,
        duration_ms: Option<u64>,
        restarted: bool,
        set: u64,
        now: u64,
    ) -> Option<u64> {
        if self.jumped && restarted && self.waiting_since.is_none() {
            match self.from {
                None => self.from = Some(position_ms),
                Some(from) if position_ms >= from + SETTLED_MS => self.jumped = false,
                Some(_) => {}
            }
        }
        self.buffered_ms = sample.buffered_ms;
        self.target_ms = wait_ms(sample.speed, sample.need(duration_ms), self.jumped);
        // The speed was judged too high: play on with what has arrived.
        let overdue = self
            .waiting_since
            .is_some_and(|since| now.saturating_sub(since) >= longest(self.jumped));
        if overdue {
            self.target_ms = self.target_ms.min(sample.buffered_ms.max(PLAIN_WAIT_MS));
        }
        let differs = self.target_ms.abs_diff(set) >= STEP_MS || (overdue && self.target_ms < set);
        differs.then_some(self.target_ms)
    }

    /// How much of the wait is still to go, from 1 down to 0.
    pub fn missing(&self) -> Option<f64> {
        self.waiting_since?;
        let missing = 1.0 - self.buffered_ms as f64 / self.target_ms as f64;
        Some((missing.clamp(0.0, 1.0) * 100.0).round() / 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(buffered_ms: u64, need: u64, speed: u64) -> CacheSample {
        CacheSample {
            buffered_ms,
            bytes: need * buffered_ms / 1000,
            idle: false,
            speed: Some(speed),
            length: None,
        }
    }

    #[test]
    fn a_link_well_ahead_of_the_file_waits_a_second() {
        assert_eq!(wait_ms(Some(1_500), Some(1_000.0), false), 1_000);
        assert_eq!(wait_ms(Some(40_000_000), Some(370_000.0), true), 1_000);
    }

    #[test]
    fn the_slower_the_link_the_longer_the_wait() {
        let wait = |speed| wait_ms(Some(speed), Some(1_000.0), false);
        // Two seconds of the clock at least, fifteen at most.
        assert_eq!(wait(1_400), 2_800);
        assert_eq!(wait(1_000), 2_000);
        assert_eq!(wait(800), 6_000);
        assert_eq!(wait(600), 9_000);
        assert_eq!(wait(100), 1_500);
        // Five after a jump, and never less than mpv's own second.
        assert_eq!(wait_ms(Some(600), Some(1_000.0), true), 3_000);
        assert_eq!(wait_ms(Some(100), Some(1_000.0), true), 1_000);
    }

    #[test]
    fn nothing_measured_keeps_the_plain_wait() {
        assert_eq!(wait_ms(None, Some(1_000.0), false), 1_000);
        assert_eq!(wait_ms(Some(100), None, false), 1_000);
    }

    #[test]
    fn the_need_comes_from_what_is_buffered_or_else_the_whole_file() {
        assert_eq!(sample(2_000, 900, 1).need(Some(1_000)), Some(900.0));
        let empty = CacheSample {
            length: Some(3_000),
            ..CacheSample::default()
        };
        assert_eq!(empty.need(Some(10_000)), Some(300.0));
        assert_eq!(empty.need(None), None);
    }

    #[test]
    fn the_cap_after_a_jump_ends_once_it_has_played_on() {
        let mut refill = Refill::default();
        let slow = sample(1_000, 1_000, 600);
        assert_eq!(refill.sample(slow, 0, None, false, 1_000, 0), Some(3_000));
        refill.waiting(true, 100);
        assert_eq!(refill.sample(slow, 0, None, true, 3_000, 200), None);
        assert_eq!(refill.missing(), Some(0.67));
        refill.waiting(false, 4_100);
        assert_eq!(refill.last_wait_ms, 4_000);
        assert_eq!(refill.missing(), None);
        assert_eq!(refill.sample(slow, 0, None, true, 3_000, 4_200), None);
        assert_eq!(
            refill.sample(slow, 1_200, None, true, 3_000, 5_400),
            Some(9_000)
        );
        refill.jumped();
        assert_eq!(
            refill.sample(slow, 9_000, None, true, 9_000, 6_000),
            Some(3_000)
        );
    }

    #[test]
    fn a_wait_that_runs_over_plays_on_with_what_has_arrived() {
        let mut refill = Refill::default();
        let slow = sample(2_000, 1_000, 600);
        refill.waiting(true, 0);
        assert_eq!(
            refill.sample(slow, 0, None, true, 1_000, 4_999),
            Some(3_000)
        );
        assert_eq!(
            refill.sample(slow, 0, None, true, 3_000, 5_000),
            Some(2_000)
        );
        assert_eq!(refill.missing(), Some(0.0));
    }

    #[test]
    fn demand_follows_what_is_buffered() {
        let at = |buffered_ms| sample(buffered_ms, 1, 1).demand();
        assert_eq!(at(2_000), Demand::Starved);
        assert_eq!(at(20_000), Demand::Short);
        assert_eq!(at(45_000), Demand::Steady);
        assert_eq!(at(90_000), Demand::Sated);
        let full = CacheSample {
            idle: true,
            ..sample(2_000, 1, 1)
        };
        assert_eq!(full.demand(), Demand::Sated);
    }

    #[test]
    fn reads_the_players_cache_state() {
        let text = r#"{"cache-duration":2.5,"fw-bytes":4096,"idle":false,"eof":false}"#;
        let parsed = CacheSample::parse(text).expect("an object");
        assert_eq!((parsed.buffered_ms, parsed.bytes), (2_500, 4_096));
        assert!(!parsed.idle);
    }
}
