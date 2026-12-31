//! Pure queue ordering: which item comes next, before, or after a removal.
//!
//! Nothing here knows about playback.

use super::types::CommandError;
use crate::queue::{PlaysOnItsOwn, QueueStart};
use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use velox_player::QueueMode;

#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hash = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = hash;
    }
}

type FastSet<T> = HashSet<T, BuildHasherDefault<FastHasher>>;

/// Anything identified by a stable, unique queue key.
pub(crate) trait Keyed {
    fn key(&self) -> &str;

    fn plays_on_its_own(&self) -> PlaysOnItsOwn {
        PlaysOnItsOwn::Always
    }
}

/// Whether playing in order goes on to the item.
fn follows<T: Keyed>(item: &T) -> bool {
    item.plays_on_its_own() == PlaysOnItsOwn::Always
}

/// Whether repeating the list and shuffle may start the item.
fn shuffles<T: Keyed>(item: &T) -> bool {
    item.plays_on_its_own() != PlaysOnItsOwn::Never
}

/// Items plus everything needed to walk them in the selected mode.
pub(crate) struct QueueOrder<T> {
    pub items: Vec<T>,
    pub current: Option<String>,
    pub mode: QueueMode,
    /// Goes up whenever the listed items or their order change.
    pub revision: u64,
    history: Vec<String>,
    played: FastSet<String>,
    remaining: Vec<String>,
    /// Surviving neighbours of a removed current item, in old queue order.
    anchor_after: VecDeque<String>,
    anchor_before: Vec<String>,
    /// The old queue was replaced with no surviving old items, so the first
    /// item of the new queue is the next one.
    fresh_list: bool,
    seed: u64,
    rng: u64,
}

impl<T: Keyed> QueueOrder<T> {
    pub fn new(seed: u64) -> Self {
        Self {
            items: Vec::new(),
            current: None,
            mode: QueueMode::Sequential,
            revision: 0,
            history: Vec::new(),
            played: FastSet::default(),
            remaining: Vec::new(),
            anchor_after: VecDeque::new(),
            anchor_before: Vec::new(),
            fresh_list: false,
            seed,
            rng: normalize_seed(seed),
        }
    }

    pub fn position_of(&self, key: &str) -> Option<usize> {
        self.items.iter().position(|item| item.key() == key)
    }

    pub fn current_index(&self) -> Option<usize> {
        self.position_of(self.current.as_deref()?)
    }

    pub fn item(&self, key: &str) -> Option<&T> {
        self.items.get(self.position_of(key)?)
    }

    fn first_key(&self) -> Option<String> {
        self.items.first().map(|item| item.key().to_string())
    }

    fn last_key(&self) -> Option<String> {
        self.items.last().map(|item| item.key().to_string())
    }

    pub fn validate(items: &[T]) -> Result<(), CommandError> {
        let mut keys: FastSet<&str> =
            FastSet::with_capacity_and_hasher(items.len(), BuildHasherDefault::default());
        for item in items {
            if !keys.insert(item.key()) {
                return Err(CommandError::invalid("queue", "duplicate queue key"));
            }
        }
        Ok(())
    }

    /// Validates an explicit queue open and returns the start index.
    pub fn resolve_start(items: &[T], start: &QueueStart) -> Result<usize, CommandError> {
        Self::validate(items)?;
        match start {
            QueueStart::Index(index) if *index < items.len() => Ok(*index),
            QueueStart::Index(_) => Err(CommandError::invalid(
                "queue start",
                "index is out of range",
            )),
            QueueStart::Key(key) => items
                .iter()
                .position(|item| item.key() == key)
                .ok_or_else(|| CommandError::invalid("queue start", "key is not in the queue")),
        }
    }

    /// Replaces all items with validated ones. Returns the old items.
    pub fn open(&mut self, items: Vec<T>, start_index: usize) -> Vec<T> {
        let old = std::mem::replace(&mut self.items, items);
        self.revision += 1;
        self.current = self.items.get(start_index).map(|i| i.key().to_string());
        self.forget_walk();
        if self.mode == QueueMode::Shuffle {
            self.rng = normalize_seed(self.seed);
            self.reset_shuffle_cycle();
        }
        old
    }

    pub fn clear(&mut self) -> Vec<T> {
        if !self.items.is_empty() {
            self.revision += 1;
        }
        self.current = None;
        self.forget_walk();
        std::mem::take(&mut self.items)
    }

    fn forget_walk(&mut self) {
        self.history.clear();
        self.played.clear();
        self.remaining.clear();
        self.anchor_after.clear();
        self.anchor_before.clear();
        self.fresh_list = false;
    }

    /// Replaces the items, keeping the current one when it is still present.
    /// Otherwise its surviving neighbours decide what is next. Returns the old
    /// items.
    pub fn replace(&mut self, items: Vec<T>) -> Result<Vec<T>, CommandError> {
        Self::validate(&items)?;
        let keys_unchanged = self.items.len() == items.len()
            && self
                .items
                .iter()
                .zip(&items)
                .all(|(old, new)| old.key() == new.key());
        let new_keys: FastSet<&str> = items.iter().map(Keyed::key).collect();
        let current_present = self
            .current
            .as_deref()
            .is_some_and(|key| new_keys.contains(key));
        if current_present {
            self.anchor_after.clear();
            self.anchor_before.clear();
            self.fresh_list = false;
        } else if let Some(index) = self.current_index() {
            let survives = |item: &&T| new_keys.contains(item.key());
            let (before, rest) = self.items.split_at(index);
            self.anchor_after = rest[1..]
                .iter()
                .filter(survives)
                .map(|item| item.key().to_string())
                .collect();
            self.anchor_before = before
                .iter()
                .filter(survives)
                .map(|item| item.key().to_string())
                .collect();
        } else {
            // The current item was already gone: its neighbours still count.
            self.anchor_after.retain(|k| new_keys.contains(k.as_str()));
            self.anchor_before.retain(|k| new_keys.contains(k.as_str()));
        }
        if !current_present {
            self.current = None;
        }
        if !keys_unchanged {
            self.history.retain(|key| new_keys.contains(key.as_str()));
        }
        drop(new_keys);
        let old = std::mem::replace(&mut self.items, items);
        self.revision += 1;
        if !current_present {
            self.fresh_list = !self.items.is_empty()
                && self.anchor_after.is_empty()
                && self.anchor_before.is_empty();
        }
        if !keys_unchanged {
            self.sync_shuffle_membership();
        }
        Ok(old)
    }

    /// Makes `key` current again after it was removed and added back.
    pub fn adopt_current(&mut self, key: &str) {
        if self.current.is_none() && self.position_of(key).is_some() {
            self.set_current(key.to_string());
        }
    }

    pub fn move_item(&mut self, key: &str, new_position: usize) -> Result<(), CommandError> {
        let Some(old_position) = self.position_of(key) else {
            return Err(CommandError::invalid(
                "queue item",
                "key is not in the queue",
            ));
        };
        let target = new_position.min(self.items.len() - 1);
        if target != old_position {
            let item = self.items.remove(old_position);
            self.items.insert(target, item);
            self.revision += 1;
        }
        Ok(())
    }

    pub fn set_mode(&mut self, mode: QueueMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        // Who follows a removed current item does not depend on the mode.
        self.history.clear();
        self.played.clear();
        self.remaining.clear();
        if mode == QueueMode::Shuffle {
            self.rng = normalize_seed(self.seed);
            self.reset_shuffle_cycle();
        }
    }

    /// Returns whether the change affects the current walk.
    pub fn set_seed(&mut self, seed: u64) -> bool {
        self.seed = seed;
        if self.mode != QueueMode::Shuffle {
            return false;
        }
        self.rng = normalize_seed(seed);
        self.history.clear();
        self.reset_shuffle_cycle();
        true
    }

    fn next_u64(&mut self) -> u64 {
        // SplitMix64-style generator: deterministic and adequate for shuffling.
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn shuffle(&mut self, keys: &mut [String]) {
        for i in (1..keys.len()).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            keys.swap(i, j);
        }
    }

    fn reset_shuffle_cycle(&mut self) {
        self.played.clear();
        self.remaining.clear();
        let current = self.current.clone();
        if let Some(key) = current.as_ref() {
            self.played.insert(key.clone());
        }
        let mut keys: Vec<String> = self
            .items
            .iter()
            .filter(|item| shuffles(*item))
            .map(|item| item.key())
            .filter(|key| Some(*key) != current.as_deref())
            .map(str::to_string)
            .collect();
        self.shuffle(&mut keys);
        self.remaining = keys;
    }

    fn sync_shuffle_membership(&mut self) {
        if self.mode != QueueMode::Shuffle {
            return;
        }
        let valid: FastSet<&str> = self.items.iter().map(Keyed::key).collect();
        self.played.retain(|key| valid.contains(key.as_str()));
        if let Some(current) = self.current.as_ref() {
            if valid.contains(current.as_str()) {
                self.played.insert(current.clone());
            }
        }
        self.remaining
            .retain(|key| valid.contains(key.as_str()) && !self.played.contains(key));
        if self.played.len() + self.remaining.len() == self.items.len() {
            return;
        }
        let listed: FastSet<&str> = self.remaining.iter().map(String::as_str).collect();
        let mut additions: Vec<String> = self
            .items
            .iter()
            .filter(|item| shuffles(*item))
            .map(|item| item.key())
            .filter(|key| !self.played.contains(*key) && !listed.contains(key))
            .map(str::to_string)
            .collect();
        if !additions.is_empty() {
            self.shuffle(&mut additions);
            self.remaining.extend(additions);
        }
    }

    /// Items besides the current one that shuffle may pick.
    fn shuffle_has_candidates(&self) -> bool {
        let current = self.current.as_deref();
        self.items
            .iter()
            .any(|item| shuffles(item) && Some(item.key()) != current)
    }

    fn peek_shuffle_key(&mut self) -> Option<String> {
        if !self.shuffle_has_candidates() {
            return None;
        }
        if self.remaining.is_empty() {
            self.reset_shuffle_cycle();
        }
        self.remaining.last().cloned()
    }

    /// Next key in list order after the current item was removed.
    fn next_after_removal(&self) -> Option<String> {
        let after = self.anchor_after.front();
        if self.mode == QueueMode::RepeatAll {
            return after.cloned().or_else(|| self.first_key());
        }
        if let Some(key) = after {
            return Some(key.clone());
        }
        if self.fresh_list {
            return self.first_key();
        }
        None
    }

    /// Returns the key `next_key` would select, without moving.
    pub fn peek_next_key(&mut self) -> Option<String> {
        if self.mode == QueueMode::Shuffle {
            return self.peek_shuffle_key();
        }
        if self.current.is_none() {
            return self.next_after_removal();
        }
        let index = self.current_index()?;
        if self.mode == QueueMode::RepeatAll && self.items.len() > 1 {
            return Some(self.items[(index + 1) % self.items.len()].key().to_string());
        }
        self.items.get(index + 1).map(|item| item.key().to_string())
    }

    /// The item playing on by itself goes to; the current one when it is the
    /// only one to repeat. Which items it may be depends on the mode: see
    /// `PlaysOnItsOwn`.
    pub fn peek_auto_key(&mut self) -> Option<String> {
        if self.mode == QueueMode::Shuffle {
            return self.peek_shuffle_key();
        }
        if self.mode != QueueMode::RepeatAll {
            return self.peek_next_key().filter(|key| {
                let index = self.position_of(key);
                index.is_some_and(|index| follows(&self.items[index]))
            });
        }
        let len = self.items.len();
        let from = match (self.current_index(), &self.current) {
            (Some(index), _) => index + 1,
            (None, Some(_)) => return None,
            (None, None) => {
                let next = self.next_after_removal();
                match next.filter(|_| len > 0) {
                    Some(key) if self.item(&key).is_some_and(shuffles) => {
                        return Some(key)
                    }
                    Some(key) => self.position_of(&key)?,
                    None => return None,
                }
            }
        };
        // Comes round to the current item last, which then repeats.
        (0..len)
            .map(|step| &self.items[(from + step) % len])
            .find(|item| shuffles(*item))
            .map(|item| item.key().to_string())
    }

    /// Returns whether a user-triggered `next` can move somewhere.
    pub fn has_next(&self) -> bool {
        if self.mode == QueueMode::Shuffle {
            return self.shuffle_has_candidates();
        }
        if self.current.is_none() {
            return self.next_after_removal().is_some();
        }
        match self.mode {
            QueueMode::RepeatAll => self.items.len() > 1,
            _ => self
                .current_index()
                .is_some_and(|index| index + 1 < self.items.len()),
        }
    }

    pub fn has_previous(&self) -> bool {
        if self.mode == QueueMode::Shuffle {
            let current = self.current.as_ref();
            return self.history.iter().rev().any(|key| Some(key) != current);
        }
        if self.current.is_none() {
            return self.previous_after_removal().is_some();
        }
        match self.mode {
            QueueMode::RepeatAll => self.items.len() > 1,
            _ => self.current_index().is_some_and(|index| index > 0),
        }
    }

    fn previous_after_removal(&self) -> Option<String> {
        let before = self.anchor_before.last();
        if self.mode == QueueMode::RepeatAll {
            return before
                .or_else(|| self.anchor_after.back())
                .cloned()
                .or_else(|| self.last_key());
        }
        before.cloned()
    }

    /// Picks the next key. In shuffle mode the key counts as played.
    pub fn next_key(&mut self) -> Option<String> {
        let key = self.peek_next_key()?;
        if self.mode == QueueMode::Shuffle {
            self.remaining.pop();
            self.played.insert(key.clone());
        }
        Some(key)
    }

    pub fn previous_key(&mut self) -> Option<String> {
        if self.mode == QueueMode::Shuffle {
            // Removals can leave the current item on top of its own history.
            while let Some(key) = self.history.pop() {
                if Some(&key) != self.current.as_ref() {
                    return Some(key);
                }
            }
            return None;
        }
        if self.current.is_none() {
            return self.previous_after_removal();
        }
        let index = self.current_index()?;
        let target = match self.mode {
            QueueMode::RepeatAll if self.items.len() <= 1 => return None,
            QueueMode::RepeatAll if index == 0 => self.items.len() - 1,
            _ if index == 0 => return None,
            _ => index - 1,
        };
        Some(self.items[target].key().to_string())
    }

    /// Records leaving the current item for shuffle navigation history.
    pub fn remember_current_for_history(&mut self) {
        if self.mode == QueueMode::Shuffle {
            if let Some(current) = self.current.clone() {
                if self.history.last() != Some(&current) {
                    self.history.push(current);
                }
            }
        }
    }

    pub fn set_current(&mut self, key: String) {
        if self.mode == QueueMode::Shuffle {
            self.remaining.retain(|existing| existing != &key);
            self.played.insert(key.clone());
        }
        self.current = Some(key);
        self.anchor_after.clear();
        self.anchor_before.clear();
        self.fresh_list = false;
    }
}

fn normalize_seed(seed: u64) -> u64 {
    if seed == 0 {
        0x9e37_79b9_7f4a_7c15
    } else {
        seed
    }
}
