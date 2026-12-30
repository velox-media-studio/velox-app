use super::*;

pub(super) fn regular_positions_for_numbering(
    show: &LibraryShow,
    numbering: &Numbering,
) -> Option<Vec<i64>> {
    match numbering {
        Numbering::Season {
            season, episodes, ..
        } if *season > 0 && !episodes.is_empty() => {
            let mut out = Vec::new();
            for episode in episodes {
                out.push(show_position(show, *season, *episode)?);
            }
            Some(out)
        }
        Numbering::Running { episodes } if !episodes.is_empty() => {
            let regular = regular_seasons(show);
            if regular.is_empty() {
                return None;
            }
            let total: i64 = regular.iter().map(|(_, count)| *count as i64).sum();
            if episodes.iter().any(|episode| *episode as i64 > total + 3) {
                return None;
            }
            Some(episodes.iter().map(|episode| *episode as i64).collect())
        }
        _ => None,
    }
}

pub(super) fn filename_expected_season(show: &LibraryShow, numbering: &Numbering) -> Option<u32> {
    match numbering {
        Numbering::Season { season, .. } if *season > 0 => Some(*season),
        Numbering::Running { .. } => regular_seasons(show).first().map(|(season, _)| *season),
        _ => None,
    }
}

pub(super) fn parse_date(value: &str) -> Option<(i32, u32, u32)> {
    let mut parts = value.trim().split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    Some((year, month, day))
}

pub(super) fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year as i64 - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn dated_seasons(show: &LibraryShow, written: Option<u32>) -> Vec<u32> {
    let mut season_numbers: Vec<u32> = match written {
        Some(season) => vec![season],
        None => show
            .seasons
            .iter()
            .filter(|item| item.episode_count > 0)
            .map(|item| item.season_number)
            .collect(),
    };
    season_numbers.sort_unstable();
    season_numbers
}

type AirDate = (i32, u32, u32);

/// `(season, episode, air date)` of every dated episode in the seasons.
async fn air_dates(
    show_tmdb: u64,
    session: &TmdbSession,
    season_numbers: &[u32],
    cache: &mut HashMap<u32, LibrarySeason>,
) -> Result<Vec<(u32, u32, AirDate)>, TmdbError> {
    let mut episodes = Vec::new();
    for season_number in season_numbers {
        let season_data = if let Some(cached) = cache.get(season_number) {
            cached.clone()
        } else {
            let fetched = match session
                .library_season_for(show_tmdb, *season_number, &[])
                .await
            {
                Ok(data) => data,
                Err(TmdbError::NotFound) => LibrarySeason {
                    season: SeasonScrape {
                        season_number: *season_number,
                        title: None,
                        overview: None,
                        images: Vec::new(),
                    },
                    episodes: Vec::new(),
                },
                Err(error) => return Err(error),
            };
            cache.insert(*season_number, fetched.clone());
            fetched
        };
        for episode in &season_data.episodes {
            if let Some(date) = episode.air_date.as_deref().and_then(parse_date) {
                episodes.push((*season_number, episode.episode_number, date));
            }
        }
    }
    Ok(episodes)
}

/// Years written by the other dated files of a folder.
pub(super) fn folder_years(group: &MatchGroup, folder: &str) -> Vec<i32> {
    let mut years: Vec<i32> = group
        .files
        .iter()
        .filter(|item| item.file.folder == folder)
        .filter_map(|item| match item.parsed.numbering {
            Numbering::Date { year, .. } => Some(i32::from(year)),
            _ => None,
        })
        .collect();
    years.sort_unstable();
    years.dedup();
    years
}

/// Links a month and day only when a single episode aired on it. Years from
/// the folder narrow the choice; a run that crosses New Year may be one off.
pub(super) async fn map_month_day(
    show: &LibraryShow,
    show_tmdb: u64,
    session: &TmdbSession,
    numbering: &Numbering,
    part_override: Option<u32>,
    years: &[i32],
    cache: &mut HashMap<u32, LibrarySeason>,
) -> Result<Option<Vec<(u32, u32)>>, TmdbError> {
    let Numbering::MonthDay {
        season,
        month,
        day,
        part,
        ..
    } = numbering
    else {
        return Ok(None);
    };
    let season_numbers = dated_seasons(show, *season);
    let on_day: Vec<(u32, u32, AirDate)> = air_dates(show_tmdb, session, &season_numbers, cache)
        .await?
        .into_iter()
        .filter(|(_, _, (_, m, d))| *m == u32::from(*month) && *d == u32::from(*day))
        .collect();
    let within = |reach: u32| -> Vec<(u32, u32, AirDate)> {
        on_day
            .iter()
            .filter(|(_, _, (year, ..))| years.iter().any(|known| known.abs_diff(*year) <= reach))
            .copied()
            .collect()
    };
    let mut chosen = if years.is_empty() {
        on_day.clone()
    } else {
        Some(within(0))
            .filter(|found| !found.is_empty())
            .unwrap_or_else(|| within(1))
    };
    chosen.sort_unstable();
    let one_day = chosen.windows(2).all(|pair| pair[0].2 == pair[1].2);
    let pick = match (*part).or(part_override) {
        Some(part) if one_day => chosen.get((part as usize).saturating_sub(1)),
        _ => chosen.first().filter(|_| chosen.len() == 1),
    };
    Ok(pick.map(|(season, episode, _)| vec![(*season, *episode)]))
}

pub(super) async fn map_date_numbering(
    show: &LibraryShow,
    show_tmdb: u64,
    session: &TmdbSession,
    numbering: &Numbering,
    part_override: Option<u32>,
    cache: &mut HashMap<u32, LibrarySeason>,
) -> Result<Option<Vec<(u32, u32)>>, TmdbError> {
    let Numbering::Date {
        season,
        year,
        month,
        day,
        part,
        issue,
    } = numbering
    else {
        return Ok(None);
    };
    let season_numbers = dated_seasons(show, *season);
    let target_days = days_from_civil(*year as i32, *month as u32, *day as u32);
    let episodes: Vec<(u32, u32, i64)> = air_dates(show_tmdb, session, &season_numbers, cache)
        .await?
        .into_iter()
        .map(|(season, episode, (y, m, d))| (season, episode, days_from_civil(y, m, d)))
        .collect();
    let part = (*part).or(part_override);
    let mut exact: Vec<(u32, u32)> = episodes
        .iter()
        .filter(|(_, _, days)| *days == target_days)
        .map(|(season, ep, _)| (*season, *ep))
        .collect();
    exact.sort_unstable();
    if let Some(part) = part {
        if !exact.is_empty() {
            let index = (part as usize).saturating_sub(1);
            if let Some(selected) = exact.get(index) {
                return Ok(Some(vec![*selected]));
            }
        }
    }
    if exact.len() == 1 {
        return Ok(Some(exact));
    }
    let near: Vec<(u32, u32)> = episodes
        .iter()
        .filter(|(_, _, days)| (*days - target_days).abs() == 1)
        .map(|(season, ep, _)| (*season, *ep))
        .collect();
    if exact.is_empty() && near.len() == 1 {
        return Ok(Some(near));
    }
    if let Some(issue) = issue {
        for season_number in &season_numbers {
            if let Some(cached) = cache.get(season_number) {
                let matches_year = cached.episodes.iter().any(|episode| {
                    episode
                        .air_date
                        .as_deref()
                        .and_then(parse_date)
                        .is_some_and(|(y, _, _)| y == *year as i32)
                });
                if matches_year {
                    return Ok(Some(vec![(*season_number, *issue)]));
                }
            }
        }
    }
    Ok(None)
}

pub(super) fn regular_seasons(show: &LibraryShow) -> Vec<(u32, u32)> {
    let mut list: Vec<(u32, u32)> = show
        .seasons
        .iter()
        .filter(|season| season.season_number > 0 && season.episode_count > 0)
        .map(|season| (season.season_number, season.episode_count))
        .collect();
    list.sort_by_key(|(number, _)| *number);
    list
}

pub(super) fn season_count(show: &LibraryShow, season: u32) -> Option<u32> {
    if season == 0 {
        return Some(
            show.seasons
                .iter()
                .find(|item| item.season_number == 0)
                .map(|item| item.episode_count)
                .unwrap_or(0),
        );
    }
    show.seasons
        .iter()
        .find(|item| item.season_number == season)
        .map(|item| item.episode_count)
}

pub(super) fn show_position(show: &LibraryShow, season: u32, episode: u32) -> Option<i64> {
    if season == 0 {
        return Some(episode as i64);
    }
    let regular = regular_seasons(show);
    if !regular.iter().any(|(number, _)| *number == season) {
        return None;
    }
    let mut offset = 0_i64;
    for (number, count) in regular {
        if number < season {
            offset += count as i64;
        } else if number == season {
            return Some(offset + episode as i64);
        }
    }
    None
}

pub(super) fn position_to_episode(show: &LibraryShow, position: i64) -> Option<(u32, u32)> {
    if position <= 0 {
        return None;
    }
    let regular = regular_seasons(show);
    if regular.is_empty() {
        return None;
    }
    let mut remaining = position;
    for (index, (season, count)) in regular.iter().enumerate() {
        let count = *count as i64;
        if remaining <= count {
            return Some((*season, remaining as u32));
        }
        remaining -= count;
        if index + 1 == regular.len() && remaining <= 3 {
            return Some((*season, (count + remaining) as u32));
        }
    }
    None
}
