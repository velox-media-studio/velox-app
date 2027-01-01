//! Saving watch progress.

use super::attempt::Phase;
use super::*;
use crate::progress::{enqueue_sample, ProgressSample};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Write {
    Pending,
    /// Refused; written again on `Background`, `Flush`, and `Close`.
    Refused,
    /// Written, but kept to be written again after an earlier refused one.
    Done,
}

struct Unsaved {
    /// Oldest sequence this sample stands for that the store has not answered.
    since: u64,
    seq: u64,
    sample: ProgressSample,
    write: Write,
}

/// Samples the store has not confirmed, per file and oldest first. A file has
/// at most a completed record and a newer position.
#[derive(Default)]
pub(super) struct Saves {
    last_seq: u64,
    unsaved: BTreeMap<u64, Vec<Unsaved>>,
    flushes: Vec<(RequestId, u64)>,
}

impl Saves {
    /// Saved position of a file whose newest sample may not be in the store yet.
    /// The inner `None` means it was completed.
    #[allow(clippy::option_option)]
    pub fn unsaved(&self, file_id: u64) -> Option<Option<(u64, Option<u64>)>> {
        let sample = &self.unsaved.get(&file_id)?.last()?.sample;
        Some((!sample.completed).then_some((sample.position_ms, sample.duration_ms)))
    }

    fn writing_up_to(&self, seq: u64) -> bool {
        let mut all = self.unsaved.values().flatten();
        all.any(|u| u.write == Write::Pending && u.since <= seq)
    }

    pub fn is_idle(&self) -> bool {
        !self.writing_up_to(u64::MAX) && self.flushes.is_empty()
    }
}

impl<R: Clone> SessionCore<R> {
    /// Saves the position of the current file. `leaving` also accepts the
    /// target of an unfinished seek, because no later chance may come.
    pub(super) fn save_progress(&mut self, leaving: bool) {
        let paused = self.paused.want;
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        let completed = match attempt.phase {
            Phase::Ended => true,
            Phase::Loaded | Phase::PlayFailed(_) => false,
            _ => return,
        };
        let Some(file_id) = attempt.origin.file_id else {
            return;
        };
        if !attempt.position_known
            // Not proven to hold anything yet; saved once it is.
            || (!leaving && attempt.unseen.is_some())
            || (completed && attempt.completed_saved)
            || attempt
                .seek
                .as_ref()
                .is_some_and(|seek| !leaving || seek.replay)
        {
            return;
        }
        let position_ms = attempt.position_ms();
        // Writing the same paused position again would pass it off as newer
        // than what another device may have played in the meantime.
        if paused && !completed && attempt.saved_at_rest == Some(position_ms) {
            return;
        }
        attempt.saved_at_rest = (paused && !completed).then_some(position_ms);
        attempt.completed_saved = completed;
        attempt.last_save = self.now;
        let sample = ProgressSample {
            file_id,
            position_ms,
            duration_ms: attempt.mirror.duration_ms,
            completed,
            urgent: leaving || completed || paused,
        };
        self.submit(sample);
    }

    pub(super) fn save_periodically(&mut self) {
        let due = self.attempt.as_ref().is_some_and(|attempt| {
            !attempt.mirror.seeking
                && !attempt.mirror.buffering
                && self.now - attempt.last_save >= self.options.progress_interval_ms
        });
        if due && !self.paused.want {
            self.save_progress(false);
        }
    }

    fn submit(&mut self, sample: ProgressSample) {
        self.saves.last_seq += 1;
        let seq = self.saves.last_seq;
        let queue = self.saves.unsaved.entry(sample.file_id).or_default();
        let unsaved = Unsaved {
            since: seq,
            seq,
            sample: sample.clone(),
            write: Write::Pending,
        };
        let replaced = enqueue_sample(queue, unsaved, |u| u.sample.completed);
        // Whoever waits for a replaced sample now waits for this one.
        let waiting = replaced.iter().filter(|u| u.write == Write::Pending);
        if let (Some(since), Some(last)) = (waiting.map(|u| u.since).min(), queue.last_mut()) {
            last.since = since;
        }
        self.emit(Effect::Save { seq, sample });
    }

    /// Writes samples again that the store refused earlier, along with the
    /// newer ones of the same file so that the order holds.
    pub(super) fn retry_failed_saves(&mut self) {
        let saves = &mut self.saves;
        let mut again = Vec::new();
        for queue in saves.unsaved.values_mut() {
            if !queue.iter().any(|u| u.write == Write::Refused) {
                continue;
            }
            for unsaved in queue {
                saves.last_seq += 1;
                if unsaved.write != Write::Pending {
                    unsaved.since = saves.last_seq;
                }
                unsaved.seq = saves.last_seq;
                unsaved.write = Write::Pending;
                again.push((unsaved.seq, unsaved.sample.clone()));
            }
        }
        for (seq, sample) in again {
            self.emit(Effect::Save { seq, sample });
        }
    }

    pub(super) fn on_progress_saved(&mut self, file_id: u64, seq: u64, ok: bool) {
        let Some(queue) = self.saves.unsaved.get_mut(&file_id) else {
            return;
        };
        let answered = queue
            .iter_mut()
            .find(|u| u.write == Write::Pending && (u.since..=u.seq).contains(&seq));
        match answered {
            Some(unsaved) if unsaved.seq == seq => {
                unsaved.write = if ok { Write::Done } else { Write::Refused };
            }
            // A replaced sample: only its flush waiters are served.
            Some(unsaved) => unsaved.since = seq + 1,
            None => {}
        }
        let done = queue.iter().take_while(|u| u.write == Write::Done).count();
        queue.drain(..done);
        if queue.is_empty() {
            self.saves.unsaved.remove(&file_id);
        }
    }

    pub(super) fn flush(&mut self, request: RequestId) {
        self.retry_failed_saves();
        self.save_progress(true);
        self.saves.flushes.push((request, self.saves.last_seq));
    }

    /// Answers flushes whose samples were all written (or refused).
    pub(super) fn answer_flushes(&mut self) {
        let mut flushes = std::mem::take(&mut self.saves.flushes);
        flushes.retain(|(request, seq)| {
            let waiting = self.saves.writing_up_to(*seq);
            if !waiting {
                self.reply(*request, Ok(()));
            }
            waiting
        });
        self.saves.flushes = flushes;
    }
}
