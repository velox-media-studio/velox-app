use super::*;

pub(super) async fn try_follow_existing(
    group: &MatchGroup,
    session: &TmdbSession,
    now: i64,
    _cancel: &CancellationToken,
) -> Option<Result<ResolvedGroup, TmdbError>> {
    let existing: Vec<&GroupFile> = group
        .files
        .iter()
        .filter(|item| {
            !item.is_pending
                && matches!(
                    item.file.match_state,
                    velox_model::library::FileMatchState::Auto
                        | velox_model::library::FileMatchState::Manual
                )
                && item
                    .links
                    .as_ref()
                    .is_some_and(|links| links.movie_id.is_some() || !links.episodes.is_empty())
        })
        .collect();
    if existing.is_empty() {
        return None;
    }
    // All existing linked files point to the same movie: new files follow it,
    // unless a new file names its own season/episode.
    let all_movies = existing.iter().all(|item| {
        item.links
            .as_ref()
            .is_some_and(|link| link.movie_id.is_some() && link.episodes.is_empty())
    });
    if all_movies {
        let mut movie_id: Option<u64> = None;
        for item in &existing {
            let id = item.links.as_ref().and_then(|link| link.movie_id)?;
            match movie_id {
                None => movie_id = Some(id),
                Some(current) if current == id => {}
                Some(_) => return None,
            }
        }
        let movie_id = movie_id?;
        let pending: Vec<&GroupFile> = group.files.iter().filter(|item| item.is_pending).collect();
        if pending
            .iter()
            .any(|item| !matches!(item.parsed.numbering, Numbering::None))
        {
            return None;
        }
        let file_ids = group.pending_ids();
        let parts: Vec<(u64, Option<u32>)> = pending
            .iter()
            .map(|item| (item.file.id, item.parsed.part))
            .collect();
        return Some(Ok(ResolvedGroup {
            write: Some(GroupWrite::FollowMovie {
                file_ids,
                movie_id,
                parts,
            }),
            review: None,
            disconnect_auto_files: Vec::new(),
        }));
    }
    // Otherwise all existing files must point to one show (possibly with
    // multiple episodes per file).
    let mut show_id: Option<u64> = None;
    let mut show_tmdb: Option<u64> = None;
    for item in &existing {
        let link = item.links.as_ref()?;
        if link.movie_id.is_some() || link.episodes.is_empty() {
            return None;
        }
        let mut file_show: Option<u64> = None;
        for episode in &link.episodes {
            match file_show {
                None => file_show = Some(episode.show_id),
                Some(current) if current == episode.show_id => {}
                Some(_) => return None,
            }
            if let Some(tmdb) = episode.show_tmdb_id {
                show_tmdb = Some(tmdb);
            }
        }
        let file_show = file_show?;
        match show_id {
            None => show_id = Some(file_show),
            Some(current) if current == file_show => {}
            Some(_) => return None,
        }
    }
    let show_id = show_id?;
    let any_manual = existing.iter().any(|item| {
        item.file.match_state == FileMatchState::Manual
            || item
                .links
                .as_ref()
                .is_some_and(|link| link.match_state == FileMatchState::Manual)
    });
    if let Some(new_tmdb) = group.ids.tmdb {
        if Some(new_tmdb) != show_tmdb && !any_manual {
            return None;
        }
    }

    let show_opt: Option<LibraryShow> = if let Some(tmdb) = show_tmdb {
        match session.library_show(tmdb).await {
            Ok(show) => Some(show),
            Err(TmdbError::NotFound) => session
                .library_show_cached_any(tmdb)
                .await
                .unwrap_or_default(),
            Err(error) => return Some(Err(error)),
        }
    } else {
        None
    };

    let Some(show) = show_opt else {
        // No usable TMDB show metadata: fall back to filename numbering only
        // when every existing regular file agrees with its filename.
        let mut consistent = true;
        let mut fallback_season: Option<u32> = None;
        for item in &existing {
            if matches!(
                item.parsed.numbering,
                Numbering::Special { .. }
                    | Numbering::Date { .. }
                    | Numbering::MonthDay { .. }
                    | Numbering::None
            ) {
                continue;
            }
            let Some(link) = item.links.as_ref() else {
                continue;
            };
            let expected: Vec<(Option<u32>, u32)> = match &item.parsed.numbering {
                Numbering::Season {
                    season, episodes, ..
                } => episodes.iter().map(|ep| (Some(*season), *ep)).collect(),
                Numbering::Running { episodes } => episodes.iter().map(|ep| (None, *ep)).collect(),
                _ => continue,
            };
            if expected.len() != link.episodes.len() {
                consistent = false;
                break;
            }
            for (want, got) in expected.iter().zip(link.episodes.iter()) {
                if got.episode_number != want.1 {
                    consistent = false;
                    break;
                }
                if let Some(season) = want.0 {
                    if got.season_number != season {
                        consistent = false;
                        break;
                    }
                }
                if fallback_season.is_none() {
                    fallback_season = Some(got.season_number);
                }
            }
            if !consistent {
                break;
            }
        }
        let pending: Vec<&GroupFile> = group.files.iter().filter(|item| item.is_pending).collect();
        if !consistent {
            return Some(Ok(reject_review(
                group,
                ReviewReason::EpisodeUnknown,
                group.pending_ids(),
                show_tmdb,
                None,
                now,
            )));
        }
        let mut entries = Vec::new();
        let mut episode_scrapes = Vec::new();
        let mut rejected = Vec::new();
        for item in pending {
            let nfos: &[NfoMetadata] = group
                .episode_nfos
                .get(&item.file.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let numbering = resolve_numbering(item, nfos);
            let resolved: Option<(u32, Vec<u32>)> = match numbering {
                Some(Numbering::Season {
                    season, episodes, ..
                }) => Some((season, episodes)),
                Some(Numbering::Special {
                    number: Some(number),
                    ..
                }) => Some((0, vec![number])),
                Some(Numbering::Running { episodes }) => {
                    let season = fallback_season.unwrap_or(1);
                    Some((season, episodes))
                }
                _ => None,
            };
            let Some((season, episodes)) = resolved else {
                rejected.push(item.file.id);
                continue;
            };
            let mut sorted = episodes.clone();
            sorted.sort_unstable();
            sorted.dedup();
            for episode in &sorted {
                if let Some(nfo) = nfo_for_episode(nfos, *episode) {
                    episode_scrapes.push((season, nfo.to_episode_scrape(*episode)));
                }
            }
            entries.push((item.file.id, season, sorted));
        }
        let review = if rejected.is_empty() {
            None
        } else {
            let mut review = make_review(
                group,
                ReviewReason::EpisodeUnknown,
                Vec::new(),
                show_tmdb,
                None,
                now,
                None,
            );
            review.file_ids = rejected.clone();
            Some(review)
        };
        let write = if entries.is_empty() {
            None
        } else {
            Some(GroupWrite::FollowShow {
                show_id,
                entries,
                season_writes: Vec::new(),
                episode_scrapes,
                needs_completion: true,
            })
        };
        let disconnect = if review.is_some() {
            rejected
        } else {
            Vec::new()
        };
        return Some(Ok(ResolvedGroup {
            write,
            review,
            disconnect_auto_files: disconnect,
        }));
    };

    let show_title = show.scrape.title.clone();
    let show_tmdb = show.scrape.tmdb_id.or(show_tmdb);
    let Some(show_tmdb) = show_tmdb else {
        return Some(Ok(reject_review(
            group,
            ReviewReason::EpisodeUnknown,
            group.pending_ids(),
            None,
            Some(show_title),
            now,
        )));
    };
    let season_only = linked_title_season(group, &show, &existing);
    let (show, verdicts) =
        match map_show_episodes(group, show, show_tmdb, session, season_only).await {
            Ok(mapped) => mapped,
            Err(error) => return Some(Err(error)),
        };

    // Reference deltas from existing regular files only. The rules above
    // stand as long as they agree with the existing links; otherwise the
    // conversion behind those links wins.
    let mut deltas: Vec<i64> = Vec::new();
    let mut confirmed_cross = false;
    let mut rules_explain_links = true;
    for item in &existing {
        let Some(link) = item.links.as_ref() else {
            continue;
        };
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let numbering = resolve_numbering(item, nfos);
        let Some(numbering) = numbering else {
            continue;
        };
        let linked: Vec<(u32, u32)> = link
            .episodes
            .iter()
            .map(|episode| (episode.season_number, episode.episode_number))
            .collect();
        if let Some(written) = written_episodes(&show, &numbering) {
            // Without a verdict of its own, a link must match the file name.
            let by_rules = match verdicts.get(&item.file.id) {
                Some(Converted::Mapped(pairs)) => pairs,
                _ => &written,
            };
            if *by_rules != linked {
                rules_explain_links = false;
            }
        }
        let Some(numbers) = regular_positions_for_numbering(&show, &numbering) else {
            continue;
        };
        if numbers.len() != link.episodes.len() {
            continue;
        }
        let mut file_deltas = Vec::new();
        let mut valid = true;
        for (number, episode) in numbers.iter().zip(link.episodes.iter()) {
            if episode.season_number == 0 {
                valid = false;
                break;
            }
            match show_position(&show, episode.season_number, episode.episode_number) {
                Some(position) => file_deltas.push(position - number),
                None => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid {
            continue;
        }
        if let Some(expected) = filename_expected_season(&show, &numbering) {
            if file_deltas.len() == numbers.len()
                && link
                    .episodes
                    .iter()
                    .any(|episode| episode.season_number != expected)
            {
                confirmed_cross = true;
            }
        }
        for delta in file_deltas {
            deltas.push(delta);
        }
    }
    let inconsistent = deltas.iter().any(|delta| *delta != deltas[0]);
    let delta_opt = if inconsistent {
        None
    } else {
        deltas.first().copied()
    };
    let mut mapped_pairs: Vec<(u64, Vec<(u32, u32)>)> = Vec::new();
    let mut entries: Vec<(u64, u32, Vec<u32>)> = Vec::new();
    let mut unknown_ids = Vec::new();
    let mut conversion_ids = Vec::new();
    for item in group.files.iter().filter(|item| item.is_pending) {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let by_rules = verdicts
            .get(&item.file.id)
            .cloned()
            .unwrap_or(Converted::Unknown);
        let outcome = match resolve_numbering(item, nfos) {
            Some(numbering @ (Numbering::Season { .. } | Numbering::Running { .. }))
                if !rules_explain_links
                    && !matches!(numbering, Numbering::Season { season: 0, .. }) =>
            {
                if inconsistent {
                    Converted::Unknown
                } else if let Some(delta) = delta_opt {
                    shifted_episodes(
                        &show,
                        &numbering,
                        item.parsed.final_season,
                        delta,
                        confirmed_cross,
                    )
                } else {
                    by_rules
                }
            }
            _ => by_rules,
        };
        match outcome {
            Converted::Mapped(pairs) if !pairs.is_empty() => {
                let season = pairs[0].0;
                if pairs.iter().any(|(s, _)| *s != season) {
                    unknown_ids.push(item.file.id);
                    continue;
                }
                let mut episodes: Vec<u32> = pairs.iter().map(|(_, ep)| *ep).collect();
                episodes.sort_unstable();
                episodes.dedup();
                entries.push((item.file.id, season, episodes));
                mapped_pairs.push((item.file.id, pairs));
            }
            Converted::NeedsConversion => conversion_ids.push(item.file.id),
            _ => unknown_ids.push(item.file.id),
        }
    }
    let mut fetched_seasons = Vec::new();
    let mut season_fetch_failed = false;
    for (season_number, required) in mapped_pairs
        .iter()
        .flat_map(|(_, pairs)| pairs.iter())
        .fold(HashMap::<u32, Vec<u32>>::new(), |mut map, (season, ep)| {
            map.entry(*season).or_default().push(*ep);
            map
        })
    {
        let mut required = required;
        required.sort_unstable();
        required.dedup();
        match session
            .library_season_for(show_tmdb, season_number, &required)
            .await
        {
            Ok(data) => fetched_seasons.push((season_number, data)),
            Err(TmdbError::NotFound) => {}
            Err(_) => season_fetch_failed = true,
        }
    }
    fetched_seasons.sort_by_key(|(season, _)| *season);
    let needs_completion = season_fetch_failed
        || mapped_episodes_missing_metadata(group, &mapped_pairs, &fetched_seasons);
    let (season_writes, episode_scrapes) =
        season_writes_for(group, &mapped_pairs, &fetched_seasons);
    let rejected_reason = if !conversion_ids.is_empty() {
        let mut all = conversion_ids;
        for id in unknown_ids {
            if !all.contains(&id) {
                all.push(id);
            }
        }
        Some((ReviewReason::NeedsConversion, all))
    } else if !unknown_ids.is_empty() {
        Some((ReviewReason::EpisodeUnknown, unknown_ids))
    } else {
        None
    };
    let mut review = None;
    let mut disconnect = Vec::new();
    if let Some((reason, file_ids)) = rejected_reason {
        let mut group_review = make_review(
            group,
            reason,
            Vec::new(),
            Some(show_tmdb),
            Some(show_title),
            now,
            None,
        );
        group_review.file_ids = file_ids.clone();
        review = Some(group_review);
        if matches!(
            reason,
            ReviewReason::EpisodeUnknown | ReviewReason::NeedsConversion
        ) {
            disconnect = file_ids;
        }
    }
    let write = if entries.is_empty() {
        None
    } else {
        Some(GroupWrite::FollowShow {
            show_id,
            entries,
            season_writes,
            episode_scrapes,
            needs_completion,
        })
    };
    Some(Ok(ResolvedGroup {
        write,
        review,
        disconnect_auto_files: disconnect,
    }))
}

pub(super) fn mapped_episodes_missing_metadata(
    group: &MatchGroup,
    mapped: &[(u64, Vec<(u32, u32)>)],
    seasons: &[(u32, LibrarySeason)],
) -> bool {
    for (file_id, pairs) in mapped {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(file_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        for (season, episode) in pairs {
            let Some((_, data)) = seasons
                .iter()
                .find(|(season_number, _)| season_number == season)
            else {
                continue;
            };
            let Some(item) = data
                .episodes
                .iter()
                .find(|item| item.episode_number == *episode)
            else {
                return true;
            };
            let scrape = merge_episode_scrape(nfo_for_episode(nfos, *episode), item.scrape.clone());
            let missing_overview = scrape
                .overview
                .as_deref()
                .map(|value| value.trim().is_empty())
                .unwrap_or(true);
            if scrape.title.trim().is_empty() || missing_overview {
                return true;
            }
        }
    }
    false
}

pub(super) fn special_conflict_ids(group: &MatchGroup) -> HashSet<u64> {
    let mut by_number: HashMap<u32, Vec<(String, u64)>> = HashMap::new();
    for item in group.files.iter().filter(|item| item.is_pending) {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if let Some(Numbering::Special {
            number: Some(number),
            label,
        }) = resolve_numbering(item, nfos)
        {
            let normalized = label.trim().to_ascii_lowercase();
            let entry = by_number.entry(number).or_default();
            if !entry
                .iter()
                .any(|(existing, id)| *id == item.file.id || existing == &normalized)
            {
                entry.push((normalized, item.file.id));
            } else if let Some(existing) = entry.iter_mut().find(|(_, id)| *id == item.file.id) {
                existing.0 = normalized;
            }
        }
    }
    let mut conflicts = HashSet::new();
    for list in by_number.values() {
        let mut labels = HashSet::new();
        for (label, _) in list {
            labels.insert(label.clone());
        }
        if labels.len() > 1 {
            for (_, file_id) in list {
                conflicts.insert(*file_id);
            }
        }
    }
    conflicts
}

/// What a file name says before any conversion.
fn written_episodes(show: &LibraryShow, numbering: &Numbering) -> Option<Vec<(u32, u32)>> {
    match numbering {
        Numbering::Season {
            season, episodes, ..
        } if *season > 0 => Some(episodes.iter().map(|ep| (*season, *ep)).collect()),
        Numbering::Running { episodes } => {
            let (first, _) = *regular_seasons(show).first()?;
            Some(episodes.iter().map(|ep| (first, *ep)).collect())
        }
        _ => None,
    }
}

/// An existing conversion carried over to another file.
fn shifted_episodes(
    show: &LibraryShow,
    numbering: &Numbering,
    final_season: bool,
    delta: i64,
    confirmed_cross: bool,
) -> Converted {
    let Some(numbers) = regular_positions_for_numbering(show, numbering) else {
        return Converted::Unknown;
    };
    let pairs: Option<Vec<(u32, u32)>> = match numbering {
        Numbering::Season {
            season, episodes, ..
        } if final_season
            && delta == 0
            && regular_seasons(show)
                .last()
                .is_some_and(|(last, _)| last == season) =>
        {
            Some(episodes.iter().map(|ep| (*season, *ep)).collect())
        }
        _ => numbers
            .iter()
            .map(|number| position_to_episode(show, number + delta))
            .collect(),
    };
    match pairs {
        Some(pairs) if !pairs.is_empty() => {
            let crosses = filename_expected_season(show, numbering)
                .is_some_and(|season| pairs.iter().any(|(mapped, _)| *mapped != season));
            if crosses && !confirmed_cross {
                Converted::NeedsConversion
            } else {
                Converted::Mapped(pairs)
            }
        }
        _ => Converted::Unknown,
    }
}

/// The season that running numbers were linked to one for one, as when the
/// season is part of the title.
fn linked_title_season(
    group: &MatchGroup,
    show: &LibraryShow,
    existing: &[&GroupFile],
) -> Option<u32> {
    let first = regular_seasons(show).first()?.0;
    let mut found = None;
    for item in existing {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(Numbering::Running { episodes }) = resolve_numbering(item, nfos) else {
            continue;
        };
        let link = item.links.as_ref()?;
        let season = link.episodes.first()?.season_number;
        let one_for_one = link.episodes.len() == episodes.len()
            && link.episodes.iter().zip(&episodes).all(|(linked, number)| {
                linked.season_number == season && linked.episode_number == *number
            });
        if !one_for_one || season <= first || found.is_some_and(|other| other != season) {
            return None;
        }
        found = Some(season);
    }
    found
}

fn linked_to_show(item: &GroupFile, show_tmdb: u64) -> bool {
    !item.is_pending
        && item.links.as_ref().is_some_and(|link| {
            link.episodes
                .iter()
                .any(|episode| episode.show_tmdb_id == Some(show_tmdb))
        })
}

/// A verdict for every pending file of the group, plus one for each numbered
/// file already linked to this show. `season_only` is the season named by the
/// title, which running numbers then belong to.
async fn read_group_episodes(
    group: &MatchGroup,
    show: &LibraryShow,
    show_tmdb: u64,
    session: &TmdbSession,
    season_only: Option<u32>,
) -> Result<HashMap<u64, Converted>, TmdbError> {
    let mut date_seasons: HashMap<u32, LibrarySeason> = HashMap::new();
    let mut numbered = Vec::new();
    let mut verdicts = HashMap::new();
    for item in group
        .files
        .iter()
        .filter(|item| item.is_pending || linked_to_show(item, show_tmdb))
    {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let dated = match resolve_numbering(item, nfos) {
            Some(Numbering::Special {
                number: Some(number),
                ..
            }) => Some(vec![(0, number)]),
            Some(numbering @ Numbering::Date { .. }) => {
                map_date_numbering(
                    show,
                    show_tmdb,
                    session,
                    &numbering,
                    item.parsed.part,
                    &mut date_seasons,
                )
                .await?
            }
            Some(numbering @ Numbering::MonthDay { .. }) => {
                map_month_day(
                    show,
                    show_tmdb,
                    session,
                    &numbering,
                    item.parsed.part,
                    &folder_years(group, &item.file.folder),
                    &mut date_seasons,
                )
                .await?
            }
            Some(mut numbering @ (Numbering::Season { .. } | Numbering::Running { .. })) => {
                if let (Some(season), Numbering::Running { episodes }) = (season_only, &numbering) {
                    numbering = Numbering::Season {
                        season,
                        episodes: episodes.clone(),
                        explicit_season: true,
                    };
                }
                numbered.push(NumberedFile {
                    id: item.file.id,
                    numbering,
                    final_season: item.parsed.final_season,
                });
                continue;
            }
            _ => None,
        };
        let verdict = match dated {
            Some(pairs) if !pairs.is_empty() => Converted::Mapped(pairs),
            _ => Converted::Unknown,
        };
        verdicts.insert(item.file.id, verdict);
    }
    verdicts.extend(convert_numbers(&regular_seasons(show), &numbered));
    Ok(verdicts)
}

/// Whether a pending file names a season, episode or day that the show data
/// does not have.
fn names_something_missing(
    group: &MatchGroup,
    show: &LibraryShow,
    verdicts: &HashMap<u64, Converted>,
) -> bool {
    let total: u32 = regular_seasons(show).iter().map(|(_, count)| *count).sum();
    group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .any(|item| {
            let nfos: &[NfoMetadata] = group
                .episode_nfos
                .get(&item.file.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            match resolve_numbering(item, nfos) {
                Some(Numbering::Season {
                    season, episodes, ..
                }) => season_count(show, season)
                    .is_none_or(|count| episodes.iter().any(|ep| *ep > count)),
                Some(Numbering::Running { episodes }) => episodes.iter().any(|ep| *ep > total),
                Some(Numbering::Date { .. } | Numbering::MonthDay { .. }) => {
                    verdicts.get(&item.file.id) == Some(&Converted::Unknown)
                }
                _ => false,
            }
        })
}

/// Maps the group's files onto the show. Cached show data that lacks what a
/// file names is fetched again before giving up.
pub(super) async fn map_show_episodes(
    group: &MatchGroup,
    show: LibraryShow,
    show_tmdb: u64,
    session: &TmdbSession,
    season_only: Option<u32>,
) -> Result<(LibraryShow, HashMap<u64, Converted>), TmdbError> {
    let verdicts = read_group_episodes(group, &show, show_tmdb, session, season_only).await?;
    if !names_something_missing(group, &show, &verdicts) {
        return Ok((show, verdicts));
    }
    let show = session.refresh_show(show_tmdb).await.unwrap_or(show);
    let verdicts = read_group_episodes(group, &show, show_tmdb, session, season_only).await?;
    Ok((show, verdicts))
}

#[allow(clippy::type_complexity)]
pub(super) fn season_writes_for(
    group: &MatchGroup,
    mapped: &[(u64, Vec<(u32, u32)>)],
    seasons: &[(u32, LibrarySeason)],
) -> (
    Vec<(SeasonScrape, Vec<EpisodeScrape>)>,
    Vec<(u32, EpisodeScrape)>,
) {
    let mut nfo_by_episode: HashMap<(u32, u32), &NfoMetadata> = HashMap::new();
    for item in group.files.iter().filter(|item| item.is_pending) {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        if nfos.is_empty() {
            continue;
        }
        if let Some(pairs) = mapped
            .iter()
            .find(|(file_id, _)| *file_id == item.file.id)
            .map(|(_, pairs)| pairs)
        {
            for (season, episode) in pairs {
                if let Some(nfo) = nfo_for_episode(nfos, *episode) {
                    nfo_by_episode.entry((*season, *episode)).or_insert(nfo);
                }
            }
        }
    }
    let mut writes = Vec::new();
    let mut extra = Vec::new();
    for (season_number, data) in seasons {
        let mut season_scrape = data.season.clone();
        let season_nfo = group
            .season_nfos
            .iter()
            .filter(|(_, nfo)| nfo.season == Some(*season_number))
            .min_by_key(|(folder, _)| *folder)
            .map(|(_, nfo)| nfo)
            .or_else(|| {
                let folder = mapped
                    .iter()
                    .find(|(_, pairs)| pairs.iter().any(|(season, _)| season == season_number))
                    .and_then(|(file_id, _)| {
                        group.files.iter().find(|item| item.file.id == *file_id)
                    })
                    .map(|item| item.file.folder.as_str());
                folder.and_then(|folder| group.season_nfos.get(folder))
            });
        if let Some(nfo) = season_nfo {
            if let Some(title) = nfo.season_name.clone().or_else(|| nfo.title.clone()) {
                if !title.trim().is_empty() {
                    season_scrape.title = Some(title);
                }
            }
            if let Some(plot) = nfo.plot.clone() {
                if !plot.trim().is_empty() {
                    season_scrape.overview = Some(plot);
                }
            }
        }
        let mut episodes = Vec::new();
        let mut present: HashSet<u32> = HashSet::new();
        for episode in &data.episodes {
            present.insert(episode.episode_number);
            let nfo = nfo_by_episode
                .get(&(*season_number, episode.episode_number))
                .copied();
            episodes.push(merge_episode_scrape(nfo, episode.scrape.clone()));
        }
        for ((season, episode_number), nfo) in &nfo_by_episode {
            if season == season_number && !present.contains(episode_number) {
                extra.push((*season, nfo.to_episode_scrape(*episode_number)));
            }
        }
        writes.push((season_scrape, episodes));
    }
    for ((season, episode_number), nfo) in &nfo_by_episode {
        let handled = seasons.iter().any(|(number, data)| {
            number == season
                && data
                    .episodes
                    .iter()
                    .any(|ep| ep.episode_number == *episode_number)
        });
        if !handled && !seasons.iter().any(|(number, _)| number == season) {
            extra.push((*season, nfo.to_episode_scrape(*episode_number)));
        }
    }
    (writes, extra)
}
