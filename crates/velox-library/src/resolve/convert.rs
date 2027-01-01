//! Turns the episode numbers written in file names into the season and
//! episode numbers of the library.
//!
//! One number on its own rarely says which numbering a release uses, so all
//! files of a show are looked at together, including the ones that are already
//! linked. Every file still gets its own verdict.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use velox_metadata::Numbering;

/// Extra episodes accepted past the end of the last season, because the
/// library's data may not have caught up with a season that is still airing.
const LAST_SEASON_SLACK: u32 = 3;

#[derive(Debug, Clone)]
pub(super) struct NumberedFile {
    pub id: u64,
    pub numbering: Numbering,
    pub final_season: bool,
    /// Episodes the file is already linked to; empty while it is pending.
    pub linked: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Converted {
    Mapped(Vec<(u32, u32)>),
    /// The number is understood but which episode it means needs the user.
    NeedsConversion,
    /// There is no such episode.
    Unknown,
}

/// Regular seasons as `(season_number, episode_count)`, sorted, without
/// specials or empty seasons.
pub(crate) struct Layout<'a>(pub(crate) &'a [(u32, u32)]);

impl Layout<'_> {
    fn total(&self) -> u32 {
        self.0.iter().map(|(_, count)| *count).sum()
    }

    /// Episodes in all seasons before the one at `index`.
    fn prior(&self, index: usize) -> u32 {
        self.0[..index].iter().map(|(_, count)| *count).sum()
    }

    fn index_of(&self, season: u32) -> Option<usize> {
        self.0.iter().position(|(number, _)| *number == season)
    }

    fn is_last(&self, index: usize) -> bool {
        index + 1 == self.0.len()
    }

    /// Highest episode number accepted in the season at `index`.
    fn cap(&self, index: usize) -> u32 {
        let slack = if self.is_last(index) {
            LAST_SEASON_SLACK
        } else {
            0
        };
        self.0[index].1.saturating_add(slack)
    }

    /// The episode at a position counted across all regular seasons.
    pub(crate) fn at(&self, position: u32) -> Option<(u32, u32)> {
        if position == 0 {
            return None;
        }
        let mut remaining = position;
        for (index, (season, count)) in self.0.iter().enumerate() {
            if remaining <= *count || (self.is_last(index) && remaining <= self.cap(index)) {
                return Some((*season, remaining));
            }
            remaining -= count;
        }
        None
    }

    /// Whether the numbers cover whole seasons counted continuously: they
    /// start right after a season boundary, end on one (or inside the last
    /// season) and at least four out of five numbers in between are present.
    fn covers_seasons(&self, numbers: &BTreeSet<u32>) -> bool {
        let (Some(min), Some(max)) = (numbers.first(), numbers.last()) else {
            return false;
        };
        let (min, max) = (*min, *max);
        if min == 0 {
            return false;
        }
        let starts = (0..self.0.len()).any(|index| min == self.prior(index) + 1);
        let last = self.0.len() - 1;
        let ends_on_boundary = (1..=self.0.len()).any(|index| max == self.prior(index));
        let ends_in_last =
            max > self.prior(last) && max <= self.total().saturating_add(LAST_SEASON_SLACK);
        let span = u64::from(max - min) + 1;
        starts && (ends_on_boundary || ends_in_last) && numbers.len() as u64 * 5 >= span * 4
    }

    /// Whether the numbers are the opening of a single season: they start
    /// right after a boundary, stay inside that season and at least four out
    /// of five numbers in between are present.
    fn opens_one_season(&self, numbers: &BTreeSet<u32>) -> bool {
        let (Some(min), Some(max)) = (numbers.first(), numbers.last()) else {
            return false;
        };
        let inside_one = (0..self.0.len())
            .any(|index| *min == self.prior(index) + 1 && *max <= self.prior(index + 1));
        inside_one && numbers.len() as u64 * 5 >= (u64::from(max - min) + 1) * 4
    }

    /// Whether every season named by three digit numbers is there from its
    /// first episode and at least four fifths complete.
    fn fills_named_seasons(&self, numbers: &BTreeSet<u32>) -> bool {
        let mut named: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        for (season, episode) in numbers
            .iter()
            .filter_map(|number| self.season_and_episode(*number))
        {
            named.entry(season).or_default().insert(episode);
        }
        named.iter().all(|(season, episodes)| {
            self.index_of(*season).is_some_and(|index| {
                let count = self.0[index].1;
                let listed = episodes.range(1..=count).count() as u64;
                episodes.first() == Some(&1) && listed * 5 >= u64::from(count) * 4
            })
        })
    }

    /// Reads a three digit number as season digit plus two digit episode.
    fn season_and_episode(&self, number: u32) -> Option<(u32, u32)> {
        if !(101..=999).contains(&number) {
            return None;
        }
        let (season, episode) = (number / 100, number % 100);
        let index = self.index_of(season)?;
        // A season with a hundred or more episodes cannot be written this way.
        (self.0[index].1 < 100 && episode >= 1 && episode <= self.cap(index))
            .then_some((season, episode))
    }
}

/// Verdicts for every file that carries season or running numbering. Files
/// with dates, special labels or no number are not listed.
pub(super) fn convert_numbers(
    regular: &[(u32, u32)],
    files: &[NumberedFile],
) -> HashMap<u64, Converted> {
    let layout = Layout(regular);
    let mut out = HashMap::new();
    convert_running(&layout, files, &mut out);
    convert_seasons(&layout, files, &mut out);
    out
}

fn combine(parts: impl Iterator<Item = Converted>) -> Converted {
    let mut pairs = Vec::new();
    let mut unknown = false;
    for part in parts {
        match part {
            Converted::Mapped(mapped) => pairs.extend(mapped),
            Converted::NeedsConversion => return Converted::NeedsConversion,
            Converted::Unknown => unknown = true,
        }
    }
    if unknown || pairs.is_empty() {
        Converted::Unknown
    } else {
        Converted::Mapped(pairs)
    }
}

fn convert_running(layout: &Layout<'_>, files: &[NumberedFile], out: &mut HashMap<u64, Converted>) {
    let running: Vec<(&NumberedFile, &[u32])> = files
        .iter()
        .filter_map(|file| match &file.numbering {
            Numbering::Running { episodes } => Some((file, episodes.as_slice())),
            _ => None,
        })
        .collect();
    let Some(&(first_season, first_count)) = layout.0.first() else {
        for (file, _) in running {
            out.insert(file.id, Converted::Unknown);
        }
        return;
    };
    let last_season = layout.0[layout.0.len() - 1].0;
    let limit = layout.total().saturating_add(LAST_SEASON_SLACK);
    let written: BTreeSet<u32> = running
        .iter()
        .filter(|(file, _)| !file.final_season)
        .flat_map(|(_, episodes)| episodes.iter().copied())
        .collect();
    // Numbers past the end say nothing about how the others are counted.
    let inside: BTreeSet<u32> = written
        .iter()
        .copied()
        .filter(|number| (1..=limit).contains(number))
        .collect();
    let fits_first = inside.last().is_none_or(|max| *max <= first_count) || layout.0.len() == 1;
    let continuous = layout.covers_seasons(&inside) || layout.opens_one_season(&inside);

    let spelled_out = !written.is_empty()
        && written
            .iter()
            .all(|number| layout.season_and_episode(*number).is_some());
    // Numbers that could all be counted continuously are only read as season
    // and episode when the named seasons are nearly complete, or when links
    // already read them that way.
    let season_digit = spelled_out
        && (links_read_season_digits(layout, &running)
            || written.iter().any(|number| *number > limit)
            || (!(fits_first || continuous) && layout.fills_named_seasons(&written)));
    let starts_at_one = inside.first() == Some(&1);

    let convert = |number: u32| -> Converted {
        if spelled_out {
            return match layout.season_and_episode(number) {
                Some(pair) if season_digit => Converted::Mapped(vec![pair]),
                _ => Converted::NeedsConversion,
            };
        }
        if number > limit {
            return Converted::Unknown;
        }
        if fits_first {
            return Converted::Mapped(vec![(first_season, number)]);
        }
        if continuous {
            return layout
                .at(number)
                .map_or(Converted::Unknown, |pair| Converted::Mapped(vec![pair]));
        }
        if starts_at_one && number <= first_count {
            Converted::Mapped(vec![(first_season, number)])
        } else {
            Converted::NeedsConversion
        }
    };

    for (file, episodes) in running {
        let verdict = if file.final_season {
            Converted::Mapped(episodes.iter().map(|ep| (last_season, *ep)).collect())
        } else {
            combine(episodes.iter().map(|number| convert(*number)))
        };
        out.insert(file.id, verdict);
    }
}

/// Whether at least four out of five linked files are linked as season digit
/// plus episode.
fn links_read_season_digits(layout: &Layout<'_>, running: &[(&NumberedFile, &[u32])]) -> bool {
    let linked: Vec<_> = running
        .iter()
        .filter(|(file, _)| !file.linked.is_empty())
        .collect();
    let agreeing = linked
        .iter()
        .filter(|(file, episodes)| {
            let read: Option<Vec<(u32, u32)>> = episodes
                .iter()
                .map(|number| layout.season_and_episode(*number))
                .collect();
            read.as_ref() == Some(&file.linked)
        })
        .count();
    agreeing > 0 && agreeing * 5 >= linked.len() * 4
}

/// Season numbering of the files, stacked in order, fills the library's fewer
/// seasons exactly. Returns the episodes before each file season.
fn stacked_offsets(
    layout: &Layout<'_>,
    by_season: &BTreeMap<u32, BTreeSet<u32>>,
) -> Option<BTreeMap<u32, u32>> {
    if by_season.len() <= layout.0.len() {
        return None;
    }
    let mut offsets = BTreeMap::new();
    let mut filled = 0_u32;
    let mut ends = BTreeSet::new();
    for (expected, (season, episodes)) in (1_u32..).zip(by_season) {
        let count = u32::try_from(episodes.len()).ok()?;
        let complete = episodes.first() == Some(&1) && episodes.last() == Some(&count);
        if *season != expected || !complete {
            return None;
        }
        offsets.insert(*season, filled);
        filled = filled.checked_add(count)?;
        ends.insert(filled);
    }
    let aligned = (1..=layout.0.len()).all(|index| ends.contains(&layout.prior(index)));
    (filled == layout.total() && aligned).then_some(offsets)
}

fn convert_seasons(layout: &Layout<'_>, files: &[NumberedFile], out: &mut HashMap<u64, Converted>) {
    let mut by_season: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for file in files {
        if let Numbering::Season {
            season, episodes, ..
        } = &file.numbering
        {
            if *season > 0 {
                by_season.entry(*season).or_default().extend(episodes);
            }
        }
    }
    let offsets = stacked_offsets(layout, &by_season);
    // Numbering that carries on from the earlier seasons: every file of the
    // season falls inside it once those episodes are taken off.
    let carried: BTreeMap<u32, u32> = by_season
        .iter()
        .filter_map(|(season, episodes)| {
            let index = layout.index_of(*season)?;
            let prior = layout.prior(index);
            let beyond = episodes.last().is_some_and(|max| *max > layout.0[index].1);
            let inside = episodes
                .iter()
                .all(|ep| *ep > prior && *ep - prior <= layout.cap(index));
            (prior > 0 && beyond && inside).then_some((*season, prior))
        })
        .collect();

    for file in files {
        let Numbering::Season {
            season, episodes, ..
        } = &file.numbering
        else {
            continue;
        };
        let season = *season;
        let convert = |episode: u32| -> Converted {
            if season == 0 {
                return Converted::Mapped(vec![(0, episode)]);
            }
            if let Some(offsets) = &offsets {
                return offsets
                    .get(&season)
                    .and_then(|offset| layout.at(offset + episode))
                    .map_or(Converted::Unknown, |pair| Converted::Mapped(vec![pair]));
            }
            let Some(index) = layout.index_of(season) else {
                return Converted::Unknown;
            };
            // A file marked as the final season keeps its number.
            let final_season = file.final_season && layout.is_last(index);
            if let Some(prior) = carried.get(&season).filter(|_| !final_season) {
                return Converted::Mapped(vec![(season, episode - prior)]);
            }
            if episode <= layout.cap(index) || final_season {
                Converted::Mapped(vec![(season, episode)])
            } else if layout.is_last(index) {
                Converted::Unknown
            } else {
                Converted::NeedsConversion
            }
        };
        let verdict = combine(episodes.iter().map(|episode| convert(*episode)));
        out.insert(file.id, verdict);
    }
}
