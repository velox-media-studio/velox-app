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
                Numbering::Special { .. } | Numbering::Date { .. } | Numbering::None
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

    // Reference deltas from existing regular files only.
    let mut deltas: Vec<i64> = Vec::new();
    let mut confirmed_cross = false;
    let mut inconsistent = false;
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
    if !deltas.is_empty() && deltas.iter().any(|d| *d != deltas[0]) {
        inconsistent = true;
    }
    let delta_opt = if deltas.is_empty() || inconsistent {
        None
    } else {
        Some(deltas[0])
    };
    let mut date_cache: HashMap<u32, LibrarySeason> = HashMap::new();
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
        let numbering = resolve_numbering(item, nfos);
        let outcome = match numbering {
            Some(Numbering::Special {
                number: Some(number),
                ..
            }) => FileMapOutcome::Mapped(vec![(0, number)]),
            Some(Numbering::Special { number: None, .. }) | None | Some(Numbering::None) => {
                FileMapOutcome::Unknown
            }
            Some(Numbering::Date { .. }) => {
                let numbering = numbering.clone().unwrap();
                match map_date_numbering(
                    &show,
                    show_tmdb,
                    session,
                    &numbering,
                    item.parsed.part,
                    &mut date_cache,
                )
                .await
                {
                    Ok(Some(pairs)) => FileMapOutcome::Mapped(pairs),
                    Ok(None) => FileMapOutcome::Unknown,
                    Err(error) => return Some(Err(error)),
                }
            }
            Some(numbering @ (Numbering::Season { .. } | Numbering::Running { .. }))
                if inconsistent =>
            {
                let _ = numbering;
                FileMapOutcome::Unknown
            }
            Some(numbering @ Numbering::Season { season: 0, .. }) => {
                match map_single_numbering(&show, &numbering, item.parsed.final_season) {
                    SingleMap::Mapped(pairs) => FileMapOutcome::Mapped(pairs),
                    _ => FileMapOutcome::Unknown,
                }
            }
            Some(numbering @ (Numbering::Season { .. } | Numbering::Running { .. })) => {
                let expected = filename_expected_season(&show, &numbering);
                if let Some(delta) = delta_opt {
                    if let Some(numbers) = regular_positions_for_numbering(&show, &numbering) {
                        let explicit_final_season = match &numbering {
                            Numbering::Season { season, .. } => {
                                item.parsed.final_season
                                    && delta == 0
                                    && regular_seasons(&show)
                                        .last()
                                        .is_some_and(|(last, _)| last == season)
                            }
                            _ => false,
                        };
                        let mut pairs = Vec::new();
                        let mut ok = true;
                        if explicit_final_season {
                            if let Numbering::Season {
                                season, episodes, ..
                            } = &numbering
                            {
                                pairs = episodes.iter().map(|ep| (*season, *ep)).collect();
                            }
                        } else {
                            for number in numbers {
                                match position_to_episode(&show, number + delta) {
                                    Some(pair) => pairs.push(pair),
                                    None => {
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                        }
                        if !ok || pairs.is_empty() {
                            FileMapOutcome::Unknown
                        } else if expected
                            .is_some_and(|season| pairs.iter().any(|(mapped, _)| *mapped != season))
                            && !confirmed_cross
                        {
                            FileMapOutcome::NeedsConversion
                        } else {
                            FileMapOutcome::Mapped(pairs)
                        }
                    } else {
                        FileMapOutcome::Unknown
                    }
                } else {
                    match map_single_numbering(&show, &numbering, item.parsed.final_season) {
                        SingleMap::Mapped(pairs) => {
                            if let Some(expected) = expected {
                                if pairs.iter().any(|(season, _)| *season != expected)
                                    && !confirmed_cross
                                {
                                    FileMapOutcome::NeedsConversion
                                } else {
                                    FileMapOutcome::Mapped(pairs)
                                }
                            } else {
                                FileMapOutcome::Mapped(pairs)
                            }
                        }
                        SingleMap::NeedsConversion => {
                            if confirmed_cross {
                                // With confirmation fall back to mapping the
                                // running numbers across seasons.
                                let numbers = regular_positions_for_numbering(&show, &numbering)
                                    .unwrap_or_default();
                                let mut pairs = Vec::new();
                                let mut ok = true;
                                for number in numbers {
                                    match position_to_episode(&show, number) {
                                        Some(pair) => pairs.push(pair),
                                        None => {
                                            ok = false;
                                            break;
                                        }
                                    }
                                }
                                if ok && !pairs.is_empty() {
                                    FileMapOutcome::Mapped(pairs)
                                } else {
                                    FileMapOutcome::NeedsConversion
                                }
                            } else {
                                FileMapOutcome::NeedsConversion
                            }
                        }
                        SingleMap::Unknown => FileMapOutcome::Unknown,
                    }
                }
            }
        };
        match outcome {
            FileMapOutcome::Mapped(pairs) if !pairs.is_empty() => {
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
            FileMapOutcome::NeedsConversion => conversion_ids.push(item.file.id),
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

pub(super) enum MappedShow {
    Mapped(Vec<(u64, Vec<(u32, u32)>)>),
    NeedsConversion,
}

pub(super) async fn map_show_episodes(
    group: &MatchGroup,
    show: &LibraryShow,
    session: &TmdbSession,
) -> Result<MappedShow, TmdbError> {
    let show_tmdb = show.scrape.tmdb_id.unwrap_or(0);
    let mut mapped_files: Vec<(u64, Vec<(u32, u32)>)> = Vec::new();
    let mut needs_conversion = false;
    let mut date_seasons_cache: HashMap<u32, LibrarySeason> = HashMap::new();
    for item in group.files.iter().filter(|item| item.is_pending) {
        let nfos: &[NfoMetadata] = group
            .episode_nfos
            .get(&item.file.id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let numbering = resolve_numbering(item, nfos);
        let result: Option<Vec<(u32, u32)>> = match numbering {
            Some(Numbering::Special {
                number: Some(number),
                ..
            }) => Some(vec![(0, number)]),
            Some(Numbering::Date { .. }) => {
                let numbering = numbering.clone().unwrap();
                map_date_numbering(
                    show,
                    show_tmdb,
                    session,
                    &numbering,
                    item.parsed.part,
                    &mut date_seasons_cache,
                )
                .await?
            }
            Some(Numbering::Special { number: None, .. }) | Some(Numbering::None) => None,
            Some(numbering) => {
                match map_single_numbering(show, &numbering, item.parsed.final_season) {
                    SingleMap::Mapped(pairs) => Some(pairs),
                    SingleMap::NeedsConversion => {
                        needs_conversion = true;
                        None
                    }
                    SingleMap::Unknown => None,
                }
            }
            None => None,
        };
        match result {
            Some(pairs) if !pairs.is_empty() => mapped_files.push((item.file.id, pairs)),
            _ => mapped_files.push((item.file.id, Vec::new())),
        }
    }
    if needs_conversion {
        return Ok(MappedShow::NeedsConversion);
    }
    Ok(MappedShow::Mapped(mapped_files))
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
