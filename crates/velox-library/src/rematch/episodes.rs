//! The table the user checks before a show is applied: which season and
//! episode each file is. Every edit is worked out here, so that all
//! platforms give the same result.

use crate::resolve::Layout;

/// Why a row cannot be applied as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowProblem {
    NoEpisodeNumber,
    NoSuchSeason { seasons: u32 },
    NoSuchEpisode { season: u32, episodes: u32 },
    Duplicate,
}

/// Episodes an earlier row already has.
struct Taken {
    season: u32,
    first: u32,
    last: u32,
    here: Option<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeRow {
    pub file_id: u64,
    pub file_name: String,
    /// The regular season and episode. They are kept while the row is a
    /// special, which goes to season 0 whatever they say.
    pub season: u32,
    pub episode: Option<u32>,
    /// Set when the file holds several episodes in a row.
    pub last_episode: Option<u32>,
    pub special: bool,
    /// The number in season 0, when the name, the library or the user gave
    /// one. Without it the special gets a free number when applied.
    pub special_number: Option<u32>,
    /// Left out of the show.
    pub excluded: bool,
    /// The number the file had before it was converted from a total count.
    pub converted_from: Option<u32>,
    /// Where the file is linked now, in this same show.
    pub linked: Option<(u32, u32)>,
    pub problem: Option<RowProblem>,
}

impl EpisodeRow {
    fn included(&self) -> bool {
        !self.excluded && !self.special
    }

    fn last(&self, episode: u32) -> u32 {
        self.last_episode.unwrap_or(episode).max(episode)
    }

    /// Whether applying the show links this row.
    pub fn ready(&self) -> bool {
        !self.excluded && self.problem.is_none() && (self.special || self.episode.is_some())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeEdit {
    Set {
        file_id: u64,
        season: u32,
        episode: Option<u32>,
    },
    Special {
        file_id: u64,
        special: bool,
    },
    Exclude {
        file_id: u64,
        excluded: bool,
    },
    /// Moves every regular row one or more episodes earlier or later.
    Shift {
        by: i32,
    },
    /// Reads numbers beyond the first season as a total count.
    Convert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditError {
    /// There is nothing before the first episode.
    BeforeFirst,
    UnknownFile,
    NothingToConvert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeTable {
    /// Regular seasons as `(season_number, episode_count)`, in order.
    pub seasons: Vec<(u32, u32)>,
    pub rows: Vec<EpisodeRow>,
}

impl EpisodeTable {
    pub fn new(seasons: &[(u32, u32)], rows: Vec<EpisodeRow>) -> Self {
        let mut seasons: Vec<(u32, u32)> = seasons
            .iter()
            .copied()
            .filter(|(season, count)| *season > 0 && *count > 0)
            .collect();
        seasons.sort_unstable();
        let mut table = Self { seasons, rows };
        table.check();
        table
    }

    /// The season and episode a row would convert to, if it reads as a total
    /// count.
    fn conversion(&self, row: &EpisodeRow) -> Option<((u32, u32), (u32, u32))> {
        let (first, count) = *self.seasons.first()?;
        let episode = row.episode?;
        if !row.included() || row.converted_from.is_some() || row.season != first {
            return None;
        }
        if episode <= count {
            return None;
        }
        let layout = Layout(&self.seasons);
        let exists = |(season, number): (u32, u32)| {
            self.seasons
                .iter()
                .any(|(s, c)| *s == season && number <= *c)
        };
        let from = layout.at(episode).filter(|spot| exists(*spot))?;
        let to = layout
            .at(row.last(episode))
            .filter(|spot| exists(*spot) && spot.0 == from.0)?;
        Some((from, to))
    }

    /// How many rows reading the numbers as a total count would change.
    pub fn convertible(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| self.conversion(row).is_some())
            .count()
    }

    pub fn edit(&self, edit: EpisodeEdit) -> Result<EpisodeTable, EditError> {
        let mut table = self.clone();
        match edit {
            EpisodeEdit::Set {
                file_id,
                season,
                episode,
            } => {
                let row = table.row(file_id)?;
                row.excluded = false;
                if season == 0 {
                    row.special = true;
                    row.special_number = episode.filter(|n| *n > 0).or(row.special_number);
                    table.check();
                    return Ok(table);
                }
                let span = row
                    .episode
                    .map_or(0, |first| row.last(first).saturating_sub(first));
                row.season = season;
                row.special = false;
                row.episode = episode.filter(|number| *number > 0);
                row.last_episode = row
                    .episode
                    .filter(|_| span > 0)
                    .map(|first| first.saturating_add(span));
                row.converted_from = None;
            }
            EpisodeEdit::Special { file_id, special } => {
                let row = table.row(file_id)?;
                row.special = special;
                if special {
                    row.excluded = false;
                }
            }
            EpisodeEdit::Exclude { file_id, excluded } => {
                table.row(file_id)?.excluded = excluded;
            }
            EpisodeEdit::Shift { by } => table.shift(by)?,
            EpisodeEdit::Convert => {
                if table.convertible() == 0 {
                    return Err(EditError::NothingToConvert);
                }
                for index in 0..table.rows.len() {
                    if let Some((from, to)) = self.conversion(&self.rows[index]) {
                        let row = &mut table.rows[index];
                        row.converted_from = row.episode;
                        row.season = from.0;
                        row.episode = Some(from.1);
                        row.last_episode = (to.1 > from.1).then_some(to.1);
                    }
                }
            }
        }
        table.check();
        Ok(table)
    }

    fn row(&mut self, file_id: u64) -> Result<&mut EpisodeRow, EditError> {
        self.rows
            .iter_mut()
            .find(|row| row.file_id == file_id)
            .ok_or(EditError::UnknownFile)
    }

    /// Only rows that point at a real episode move; the others have no place
    /// in the running order to move from.
    fn shift(&mut self, by: i32) -> Result<(), EditError> {
        let seasons = self.seasons.clone();
        let total: u32 = seasons.iter().map(|(_, count)| *count).sum();
        let spot = |position: u32| -> (u32, u32) {
            let mut left = position;
            for (season, count) in &seasons {
                if left <= *count {
                    return (*season, left);
                }
                left -= count;
            }
            // Past the end: stays in the last season and gets flagged.
            let (season, count) = seasons.last().copied().unwrap_or((1, total));
            (season, count.saturating_add(left))
        };
        for row in &mut self.rows {
            let (true, Some(episode)) = (row.included(), row.episode) else {
                continue;
            };
            if !matches!(row.problem, None | Some(RowProblem::Duplicate)) {
                continue;
            }
            let Some(index) = seasons.iter().position(|(season, _)| *season == row.season) else {
                continue;
            };
            let prior: u32 = seasons[..index].iter().map(|(_, count)| *count).sum();
            let position = i64::from(prior) + i64::from(episode) + i64::from(by);
            if position < 1 {
                return Err(EditError::BeforeFirst);
            }
            let span = row.last(episode) - episode;
            let (season, moved) = spot(u32::try_from(position).unwrap_or(u32::MAX));
            row.season = season;
            row.episode = Some(moved);
            row.last_episode = (span > 0).then(|| moved.saturating_add(span));
            row.converted_from = None;
        }
        Ok(())
    }

    /// Marks the rows that cannot be applied.
    fn check(&mut self) {
        let mut taken: Vec<Taken> = Vec::new();
        for row in &mut self.rows {
            row.problem = None;
            if !row.included() {
                continue;
            }
            let Some(episode) = row.episode else {
                row.problem = Some(RowProblem::NoEpisodeNumber);
                continue;
            };
            let last = row.last(episode);
            let season = row.season;
            let Some((_, count)) = self.seasons.iter().find(|(s, _)| *s == season) else {
                row.problem = Some(RowProblem::NoSuchSeason {
                    seasons: self.seasons.len() as u32,
                });
                continue;
            };
            if last > *count {
                row.problem = Some(RowProblem::NoSuchEpisode {
                    season,
                    episodes: *count,
                });
                continue;
            }
            // Files already linked to the same episode are versions of it.
            let here = row.linked.filter(|spot| *spot == (season, episode));
            let clash = taken.iter().any(|other| {
                other.season == season
                    && episode <= other.last
                    && other.first <= last
                    && !(here.is_some() && other.here == here)
            });
            if clash {
                row.problem = Some(RowProblem::Duplicate);
            } else {
                taken.push(Taken {
                    season,
                    first: episode,
                    last,
                    here,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(file_id: u64, season: u32, episode: Option<u32>) -> EpisodeRow {
        EpisodeRow {
            file_id,
            file_name: format!("{file_id}.mkv"),
            season,
            episode,
            last_episode: None,
            special: season == 0,
            special_number: None,
            excluded: false,
            converted_from: None,
            linked: None,
            problem: None,
        }
    }

    fn spots(table: &EpisodeTable) -> Vec<(u32, Option<u32>)> {
        table.rows.iter().map(|r| (r.season, r.episode)).collect()
    }

    #[test]
    fn total_numbers_convert_only_inside_known_seasons() {
        let table = EpisodeTable::new(
            &[(2, 10), (0, 3), (1, 12)],
            [12, 13, 22, 23]
                .into_iter()
                .enumerate()
                .map(|(i, n)| row(i as u64, 1, Some(n)))
                .collect(),
        );
        assert_eq!(table.convertible(), 2);
        let converted = table.edit(EpisodeEdit::Convert).unwrap();
        assert_eq!(
            spots(&converted),
            vec![(1, Some(12)), (2, Some(1)), (2, Some(10)), (1, Some(23))]
        );
        assert_eq!(converted.rows[1].converted_from, Some(13));
        assert_eq!(
            converted.rows[3].problem,
            Some(RowProblem::NoSuchEpisode {
                season: 1,
                episodes: 12
            })
        );
        assert_eq!(
            converted.edit(EpisodeEdit::Convert),
            Err(EditError::NothingToConvert)
        );
    }

    #[test]
    fn shifting_crosses_seasons_and_stops_before_the_first() {
        let table = EpisodeTable::new(
            &[(1, 2), (2, 2)],
            vec![row(1, 1, Some(2)), row(2, 2, Some(1))],
        );
        let later = table.edit(EpisodeEdit::Shift { by: 1 }).unwrap();
        assert_eq!(spots(&later), vec![(2, Some(1)), (2, Some(2))]);
        assert_eq!(later.edit(EpisodeEdit::Shift { by: -1 }).unwrap(), table);
        let first = EpisodeTable::new(&[(1, 2)], vec![row(1, 1, Some(1)), row(2, 1, Some(2))]);
        assert_eq!(
            first.edit(EpisodeEdit::Shift { by: -1 }),
            Err(EditError::BeforeFirst)
        );
    }

    #[test]
    fn problems_specials_and_row_edits() {
        let table = EpisodeTable::new(
            &[(1, 3)],
            vec![
                row(1, 1, None),
                row(2, 3, Some(1)),
                row(3, 1, Some(2)),
                row(4, 1, Some(2)),
                row(5, 0, None),
            ],
        );
        let problems: Vec<_> = table.rows.iter().map(|r| r.problem).collect();
        assert_eq!(
            problems,
            vec![
                Some(RowProblem::NoEpisodeNumber),
                Some(RowProblem::NoSuchSeason { seasons: 1 }),
                None,
                Some(RowProblem::Duplicate),
                None,
            ]
        );
        assert!(table.rows[4].ready());
        let edited = table
            .edit(EpisodeEdit::Special {
                file_id: 1,
                special: true,
            })
            .and_then(|t| {
                t.edit(EpisodeEdit::Set {
                    file_id: 2,
                    season: 1,
                    episode: Some(3),
                })
            })
            .and_then(|t| {
                t.edit(EpisodeEdit::Exclude {
                    file_id: 4,
                    excluded: true,
                })
            })
            .unwrap();
        assert!(edited.rows.iter().all(|r| r.problem.is_none()));
        // Marking a row special and taking that back leaves it as it was.
        for file_id in [1, 2, 3, 4] {
            let toggled = table
                .edit(EpisodeEdit::Special {
                    file_id,
                    special: true,
                })
                .and_then(|t| {
                    t.edit(EpisodeEdit::Special {
                        file_id,
                        special: false,
                    })
                })
                .unwrap();
            assert_eq!(toggled, table);
        }
        assert_eq!(edited.rows.iter().filter(|r| r.ready()).count(), 4);
        assert_eq!(
            table.edit(EpisodeEdit::Exclude {
                file_id: 9,
                excluded: true
            }),
            Err(EditError::UnknownFile)
        );
    }

    #[test]
    fn files_already_on_one_episode_stay_versions_of_it() {
        let mut a = row(1, 1, Some(1));
        a.linked = Some((1, 1));
        let mut b = row(2, 1, Some(1));
        b.linked = Some((1, 1));
        let table = EpisodeTable::new(&[(1, 2)], vec![a, b]);
        assert!(table.rows.iter().all(EpisodeRow::ready));
    }
}
