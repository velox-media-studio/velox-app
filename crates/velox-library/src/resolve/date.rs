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
    let mut season_numbers: Vec<u32> = match season {
        Some(season) => vec![*season],
        None => show
            .seasons
            .iter()
            .filter(|item| item.episode_count > 0)
            .map(|item| item.season_number)
            .collect(),
    };
    season_numbers.sort_unstable();
    let target_days = days_from_civil(*year as i32, *month as u32, *day as u32);
    let mut episodes: Vec<(u32, u32, i64)> = Vec::new();
    for season_number in &season_numbers {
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
            if let Some((y, m, d)) = episode.air_date.as_deref().and_then(parse_date) {
                episodes.push((
                    *season_number,
                    episode.episode_number,
                    days_from_civil(y, m, d),
                ));
            }
        }
    }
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

#[derive(Debug)]
pub(super) enum SingleMap {
    Mapped(Vec<(u32, u32)>),
    NeedsConversion,
    Unknown,
}

pub(super) fn map_single_numbering(
    show: &LibraryShow,
    numbering: &Numbering,
    final_season: bool,
) -> SingleMap {
    match numbering {
        Numbering::Season {
            season, episodes, ..
        } => {
            if *season == 0 {
                return SingleMap::Mapped(episodes.iter().map(|ep| (0, *ep)).collect());
            }
            if let Some(count) = season_count(show, *season) {
                let too_high = episodes.iter().any(|ep| *ep > count);
                if !too_high {
                    SingleMap::Mapped(episodes.iter().map(|ep| (*season, *ep)).collect())
                } else {
                    let regular = regular_seasons(show);
                    let has_later =
                        !final_season && regular.iter().any(|(number, _)| *number > *season);
                    if has_later {
                        SingleMap::NeedsConversion
                    } else {
                        SingleMap::Mapped(episodes.iter().map(|ep| (*season, *ep)).collect())
                    }
                }
            } else {
                SingleMap::Unknown
            }
        }
        Numbering::Running { episodes } => {
            let regular = regular_seasons(show);
            if regular.is_empty() || episodes.is_empty() {
                return SingleMap::Unknown;
            }
            if final_season {
                let last = regular[regular.len() - 1].0;
                return SingleMap::Mapped(episodes.iter().map(|ep| (last, *ep)).collect());
            }
            let first_season = regular[0].0;
            let first_count = regular[0].1;
            if episodes.iter().all(|ep| *ep <= first_count) {
                SingleMap::Mapped(episodes.iter().map(|ep| (first_season, *ep)).collect())
            } else if regular.len() == 1 {
                let excess = episodes
                    .iter()
                    .map(|ep| ep.saturating_sub(first_count))
                    .max()
                    .unwrap_or(0);
                if excess <= 3 {
                    SingleMap::Mapped(episodes.iter().map(|ep| (first_season, *ep)).collect())
                } else {
                    SingleMap::Unknown
                }
            } else {
                let mapped = map_running_numbers(&regular, episodes);
                if mapped.iter().all(Option::is_some) {
                    SingleMap::NeedsConversion
                } else {
                    SingleMap::Unknown
                }
            }
        }
        _ => SingleMap::Unknown,
    }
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
