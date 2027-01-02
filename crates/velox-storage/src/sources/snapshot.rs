use super::FastHasher;
use std::hash::Hasher;

const EMPTY_SLOT: u32 = u32::MAX;
const NO_ETAG: u16 = u16::MAX;

const FLAG_HAS_MODIFIED: u8 = 1 << 0;
const FLAG_MISSING: u8 = 1 << 1;
const FLAG_SEEN_IN_SCAN: u8 = 1 << 2;
const FLAG_IN_LIBRARY: u8 = 1 << 3;
/// Set once this existing file has been observed during the current scan
/// (either matched unchanged in memory or queued for `write_scan_batch`).
const FLAG_OBSERVED: u8 = 1 << 4;
/// Set when matched unchanged in memory (can be reverted if suppressed by `.aria2`).
const FLAG_UNCHANGED: u8 = 1 << 5;

#[derive(Clone, Copy)]
struct CompactFile {
    id: u64,
    size_bytes: u64,
    modified: i64,
    loc_off: u32,
    etag_off: u32,
    next: u32,
    loc_len: u16,
    etag_len: u16,
    flags: u8,
}

/// Outcome of matching a scanned file against [`ScanSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotMatch {
    /// Already observed earlier in this scan (duplicate directory entry).
    Duplicate,
    /// Exact match with the stored row; no SQLite write needed.
    Unchanged,
    /// File is new or its stored metadata/membership/missing state changed.
    NeedsWrite,
}

/// Contiguous, arena-backed snapshot of existing files in a source.
///
/// Stores all locator and etag bytes in a single `Vec<u8>` arena and indexes
/// rows with an intrusive flat bucket table, reducing 1M-row heap allocations
/// from ~2,000,000 to 3 and eliminating per-entry `Drop` overhead.
#[derive(Default)]
pub struct ScanSnapshot {
    buckets: Vec<u32>,
    mask: usize,
    entries: Vec<CompactFile>,
    arena: Vec<u8>,
}

#[inline]
fn hash_str(s: &str) -> u64 {
    let mut h = FastHasher::default();
    h.write(s.as_bytes());
    h.finish()
}

impl ScanSnapshot {
    pub fn with_capacity(expected_rows: usize) -> Self {
        if expected_rows == 0 {
            return Self::default();
        }
        // ~0.5 load factor for short probe chains in a compact 4-byte bucket table.
        let bucket_count = (expected_rows.saturating_mul(2))
            .next_power_of_two()
            .max(16);
        Self {
            buckets: vec![EMPTY_SLOT; bucket_count],
            mask: bucket_count - 1,
            entries: Vec::with_capacity(expected_rows),
            // Typical locator + optional etag is ~48 bytes.
            arena: Vec::with_capacity(expected_rows.saturating_mul(48)),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn push(
        &mut self,
        id: u64,
        locator: &str,
        size_bytes: u64,
        modified_at_epoch_sec: Option<i64>,
        etag: Option<&str>,
        missing: bool,
        seen_in_scan: bool,
        in_library: bool,
    ) {
        let Ok(loc_len) = u16::try_from(locator.len()) else {
            return;
        };
        let Ok(loc_off) = u32::try_from(self.arena.len()) else {
            return;
        };
        self.arena.extend_from_slice(locator.as_bytes());

        let (etag_off, etag_len) = match etag {
            Some(tag) => {
                if let (Ok(off), Ok(len)) =
                    (u32::try_from(self.arena.len()), u16::try_from(tag.len()))
                {
                    if len < NO_ETAG {
                        self.arena.extend_from_slice(tag.as_bytes());
                        (off, len)
                    } else {
                        (0, NO_ETAG)
                    }
                } else {
                    (0, NO_ETAG)
                }
            }
            None => (0, NO_ETAG),
        };

        let mut flags = 0_u8;
        let modified = match modified_at_epoch_sec {
            Some(m) => {
                flags |= FLAG_HAS_MODIFIED;
                m
            }
            None => 0,
        };
        if missing {
            flags |= FLAG_MISSING;
        }
        if seen_in_scan {
            flags |= FLAG_SEEN_IN_SCAN;
        }
        if in_library {
            flags |= FLAG_IN_LIBRARY;
        }

        if self.buckets.is_empty() {
            self.buckets = vec![EMPTY_SLOT; 16];
            self.mask = 15;
        } else if self.entries.len() * 2 >= self.buckets.len() {
            self.rehash();
        }

        let idx = self.entries.len() as u32;
        let bucket = (hash_str(locator) as usize) & self.mask;
        let next = self.buckets[bucket];
        self.buckets[bucket] = idx;
        self.entries.push(CompactFile {
            id,
            size_bytes,
            modified,
            loc_off,
            etag_off,
            next,
            loc_len,
            etag_len,
            flags,
        });
    }

    fn rehash(&mut self) {
        let new_len = (self.buckets.len() * 2).max(16);
        let new_mask = new_len - 1;
        let mut new_buckets = vec![EMPTY_SLOT; new_len];
        for (idx, entry) in self.entries.iter_mut().enumerate() {
            let start = entry.loc_off as usize;
            let end = start + entry.loc_len as usize;
            let loc = &self.arena[start..end];
            let mut h = FastHasher::default();
            h.write(loc);
            let bucket = (h.finish() as usize) & new_mask;
            entry.next = new_buckets[bucket];
            new_buckets[bucket] = idx as u32;
        }
        self.buckets = new_buckets;
        self.mask = new_mask;
    }

    #[inline]
    fn find_index(&self, locator: &str) -> Option<usize> {
        if self.buckets.is_empty() {
            return None;
        }
        let target = locator.as_bytes();
        let mut idx = self.buckets[(hash_str(locator) as usize) & self.mask];
        while idx != EMPTY_SLOT {
            let entry = &self.entries[idx as usize];
            if entry.loc_len as usize == target.len() {
                let start = entry.loc_off as usize;
                if &self.arena[start..start + target.len()] == target {
                    return Some(idx as usize);
                }
            }
            idx = entry.next;
        }
        None
    }

    /// Checks `locator` against the snapshot and marks it observed in place.
    #[inline]
    pub fn match_file(
        &mut self,
        locator: &str,
        size_bytes: u64,
        modified_at_epoch_sec: Option<i64>,
        etag: Option<&str>,
        included: bool,
    ) -> SnapshotMatch {
        let Some(idx) = self.find_index(locator) else {
            return SnapshotMatch::NeedsWrite;
        };
        let entry = &mut self.entries[idx];
        if (entry.flags & FLAG_OBSERVED) != 0 {
            return SnapshotMatch::Duplicate;
        }
        entry.flags |= FLAG_OBSERVED;

        let seen_in_scan = (entry.flags & FLAG_SEEN_IN_SCAN) != 0;
        let missing = (entry.flags & FLAG_MISSING) != 0;
        let in_library = (entry.flags & FLAG_IN_LIBRARY) != 0;
        let stored_modified = if (entry.flags & FLAG_HAS_MODIFIED) != 0 {
            Some(entry.modified)
        } else {
            None
        };
        let etag_matches = match (entry.etag_len == NO_ETAG, etag) {
            (true, None) => true,
            (false, Some(tag)) => {
                let len = entry.etag_len as usize;
                if len != tag.len() {
                    false
                } else {
                    let start = entry.etag_off as usize;
                    &self.arena[start..start + len] == tag.as_bytes()
                }
            }
            _ => false,
        };

        if seen_in_scan
            && !missing
            && in_library == included
            && entry.size_bytes == size_bytes
            && stored_modified == modified_at_epoch_sec
            && etag_matches
        {
            entry.flags |= FLAG_UNCHANGED;
            SnapshotMatch::Unchanged
        } else {
            SnapshotMatch::NeedsWrite
        }
    }

    /// Forgets that `locator` was listed (e.g. when its `.aria2` sidecar
    /// arrives), whatever the match was, so the file counts as unseen. A file
    /// written before the sidecar arrived is no longer missing in the database,
    /// so the entry stops counting as missing and the finish can mark it again.
    /// Returns `true` if it had been counted as unchanged.
    pub fn unobserve(&mut self, locator: &str) -> bool {
        let Some(idx) = self.find_index(locator) else {
            return false;
        };
        let entry = &mut self.entries[idx];
        let unchanged = (entry.flags & FLAG_UNCHANGED) != 0;
        entry.flags &= !(FLAG_OBSERVED | FLAG_UNCHANGED | FLAG_MISSING);
        unchanged
    }

    /// Collects `(unseen_all_ids, unseen_present_in_library_ids)` in one
    /// sequential scan over the compact entry array.
    pub fn collect_unseen(&self) -> (Vec<u64>, Vec<u64>) {
        let mut all = Vec::new();
        let mut present = Vec::new();
        for entry in &self.entries {
            if (entry.flags & FLAG_OBSERVED) == 0 && (entry.flags & FLAG_SEEN_IN_SCAN) != 0 {
                all.push(entry.id);
                if (entry.flags & FLAG_IN_LIBRARY) != 0 && (entry.flags & FLAG_MISSING) == 0 {
                    present.push(entry.id);
                }
            }
        }
        (all, present)
    }
}
