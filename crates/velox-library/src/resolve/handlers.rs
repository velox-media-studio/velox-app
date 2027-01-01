use super::*;

pub(super) async fn probe_one_file(
    item: &GroupFile,
    fs: &Arc<dyn FileSystem>,
    db: &Arc<VeloxDatabase>,
    options: &LibraryOptions,
    cancel: &CancellationToken,
) -> Option<(u64, bool)> {
    let locator = item.file.locator.clone();
    let name = file_name_of(&locator).to_string();
    let fs_clone = Arc::clone(fs);
    let limits = options.probe_limits;
    let handle = tokio::spawn(async move {
        let source = match fs_clone.open(&locator).await {
            Ok(source) => source,
            Err(_) => return None,
        };
        velox_probe::probe_media(source.as_ref(), &name, &limits)
            .await
            .ok()
    });
    let probe = tokio::select! {
        _ = cancel.cancelled() => return None,
        result = handle => match result {
            Ok(Some(probe)) => probe,
            _ => return None,
        },
    };
    let file_id = item.file.id;
    let db_clone = Arc::clone(db);
    let probe_file = probe.file.clone();
    let _ =
        tokio::task::spawn_blocking(move || db_clone.write_file_probe(file_id, &probe_file)).await;
    Some((probe.file.duration_ms.unwrap_or(0), probe.partial))
}

pub(super) async fn probe_group_runtime(
    group: &MatchGroup,
    fs: &Arc<dyn FileSystem>,
    db: &Arc<VeloxDatabase>,
    options: &LibraryOptions,
    cancel: &CancellationToken,
) -> Option<u64> {
    let pending: Vec<&GroupFile> = group.files.iter().filter(|item| item.is_pending).collect();
    if pending.is_empty() {
        return None;
    }
    let part_files: Vec<&&GroupFile> = pending
        .iter()
        .filter(|item| item.parsed.part.is_some())
        .collect();
    if !part_files.is_empty() {
        let mut total = 0_u64;
        for item in part_files {
            let (duration, partial) = probe_one_file(item, fs, db, options, cancel).await?;
            if partial || duration == 0 {
                return None;
            }
            total = total.saturating_add(duration);
        }
        return (total > 0).then_some(total);
    }
    let (duration, _partial) = probe_one_file(pending[0], fs, db, options, cancel).await?;
    (duration > 0).then_some(duration)
}

pub(super) async fn fetch_seasons_for(
    show_tmdb: u64,
    mapped: &[(u64, Vec<(u32, u32)>)],
    session: &TmdbSession,
    propagate_error: bool,
) -> Result<Vec<(u32, LibrarySeason)>, TmdbError> {
    let mut seasons_needed: Vec<u32> = mapped
        .iter()
        .flat_map(|(_, pairs)| pairs.iter().map(|(season, _)| *season))
        .collect();
    seasons_needed.sort_unstable();
    seasons_needed.dedup();
    let mut fetched = Vec::new();
    for season in seasons_needed {
        let mut required: Vec<u32> = mapped
            .iter()
            .flat_map(|(_, pairs)| pairs.iter())
            .filter(|(s, _)| *s == season)
            .map(|(_, ep)| *ep)
            .collect();
        required.sort_unstable();
        required.dedup();
        match session
            .library_season_for(show_tmdb, season, &required)
            .await
        {
            Ok(data) => fetched.push((season, data)),
            Err(TmdbError::NotFound) => {}
            Err(error) => {
                if propagate_error {
                    return Err(error);
                }
            }
        }
    }
    Ok(fetched)
}

pub(super) fn reject_review(
    group: &MatchGroup,
    reason: ReviewReason,
    file_ids: Vec<u64>,
    known_show_tmdb_id: Option<u64>,
    show_title: Option<String>,
    now: i64,
) -> ResolvedGroup {
    let mut review = make_review(
        group,
        reason,
        Vec::new(),
        known_show_tmdb_id,
        show_title,
        now,
        None,
    );
    review.file_ids = file_ids.clone();
    ResolvedGroup {
        write: None,
        review: Some(review),
        disconnect_auto_files: if matches!(
            reason,
            ReviewReason::EpisodeUnknown | ReviewReason::NeedsConversion
        ) {
            file_ids
        } else {
            Vec::new()
        },
    }
}

pub(super) async fn resolve_conflict(
    group: &MatchGroup,
    session: &TmdbSession,
    now: i64,
) -> ResolvedGroup {
    let (first_id, second_id) = group.id_conflict.unwrap_or((0, 0));
    let mut candidates = Vec::new();
    let mut ids = vec![first_id, second_id];
    ids.sort_unstable();
    ids.dedup();
    for tmdb_id in ids {
        let query = MatchQuery {
            kind: match_kind(group.target),
            titles: Vec::new(),
            year: None,
            ids: ExternalIds {
                tmdb: Some(tmdb_id),
                imdb: None,
                tvdb: None,
            },
            seasons: Vec::new(),
            season_max_episodes: Vec::new(),
            max_running_number: None,
            runtime_ms: None,
        };
        let found = match session.match_query(&query).await {
            Ok(MatchDecision::Accept(candidate)) => {
                let seasons = match candidate_seasons(&candidate, session).await {
                    Ok(seasons) => seasons,
                    Err(error) => return error_resolved(group, &error, now),
                };
                Some(review_candidate_from_match(candidate, seasons))
            }
            Ok(MatchDecision::Ask(list)) => list.into_iter().next().map(|candidate| {
                let seasons = Vec::new();
                review_candidate_from_match(candidate, seasons)
            }),
            _ => None,
        };
        if let Some(candidate) = found {
            if !candidates
                .iter()
                .any(|item: &ReviewCandidate| item.tmdb_id == candidate.tmdb_id)
            {
                candidates.push(candidate);
            }
        } else {
            let title = if group.nfo_ids.tmdb == Some(tmdb_id) {
                group
                    .nfo
                    .as_ref()
                    .and_then(|nfo| nfo.title.clone())
                    .unwrap_or_else(|| group.display_title.clone())
            } else {
                group.display_title.clone()
            };
            if !candidates
                .iter()
                .any(|item: &ReviewCandidate| item.tmdb_id == tmdb_id)
            {
                candidates.push(placeholder_candidate(group, tmdb_id, &title, Vec::new()));
            }
        }
    }
    candidates.truncate(8);
    ResolvedGroup {
        write: None,
        review: Some(make_review(
            group,
            ReviewReason::Ambiguous,
            candidates,
            None,
            None,
            now,
            None,
        )),
        disconnect_auto_files: group.pending_ids(),
    }
}

pub(super) async fn candidate_seasons(
    candidate: &Candidate,
    session: &TmdbSession,
) -> Result<Vec<(u32, u32)>, TmdbError> {
    if candidate.kind != MatchKind::Show {
        return Ok(Vec::new());
    }
    let show = session.library_show(candidate.tmdb_id).await?;
    Ok(show
        .seasons
        .iter()
        .map(|season| (season.season_number, season.episode_count))
        .collect())
}

pub(super) async fn fetch_movie_scrape(
    client: &TmdbClient,
    tmdb_id: u64,
    cancel: &CancellationToken,
) -> Result<MovieScrape, TmdbError> {
    tokio::select! {
        _ = cancel.cancelled() => Err(TmdbError::Offline),
        result = client.scrape_movie(tmdb_id) => result,
    }
}

pub(super) async fn handle_show_accept(
    group: &MatchGroup,
    tmdb_id: u64,
    session: &TmdbSession,
    season_only: Option<u32>,
    now: i64,
) -> ResolvedGroup {
    let show = match session.library_show(tmdb_id).await {
        Ok(show) => show,
        Err(error) => return error_resolved(group, &error, now),
    };
    let (show, verdicts) = match map_show_episodes(group, show, tmdb_id, session, season_only).await
    {
        Ok(mapped) => mapped,
        Err(error) => return error_resolved(group, &error, now),
    };
    let conflicts = special_conflict_ids(group);
    let mut valid_files = Vec::new();
    let mut valid_mapped = Vec::new();
    let mut rejected = Vec::new();
    let mut reason = ReviewReason::EpisodeUnknown;
    for file_id in group.pending_ids() {
        let pairs = match verdicts.get(&file_id) {
            Some(Converted::Mapped(pairs)) if !conflicts.contains(&file_id) => pairs,
            Some(Converted::NeedsConversion) => {
                reason = ReviewReason::NeedsConversion;
                rejected.push(file_id);
                continue;
            }
            _ => {
                rejected.push(file_id);
                continue;
            }
        };
        let Some(season) = pairs
            .first()
            .map(|(season, _)| *season)
            .filter(|season| pairs.iter().all(|(other, _)| other == season))
        else {
            rejected.push(file_id);
            continue;
        };
        let mut episodes: Vec<u32> = pairs.iter().map(|(_, ep)| *ep).collect();
        episodes.sort_unstable();
        episodes.dedup();
        valid_files.push(ShowFile {
            file_id,
            season_number: season,
            episode_numbers: episodes,
        });
        valid_mapped.push((file_id, pairs.clone()));
    }
    if valid_files.is_empty() {
        let mut review = make_review(
            group,
            reason,
            Vec::new(),
            Some(tmdb_id),
            Some(show.scrape.title.clone()),
            now,
            None,
        );
        review.file_ids = rejected.clone();
        return ResolvedGroup {
            write: None,
            review: Some(review),
            disconnect_auto_files: rejected,
        };
    }
    let fetched_seasons = match fetch_seasons_for(tmdb_id, &valid_mapped, session, true).await {
        Ok(seasons) => seasons,
        Err(error) => return error_resolved(group, &error, now),
    };
    let needs_completion = mapped_episodes_missing_metadata(group, &valid_mapped, &fetched_seasons);
    let (season_writes, episode_scrapes) =
        season_writes_for(group, &valid_mapped, &fetched_seasons);
    let scrape = merge_show_scrape(group.nfo.as_ref(), &group.ids, show.scrape.clone());
    let disconnect_auto_files = rejected.clone();
    let review = if rejected.is_empty() {
        None
    } else {
        let mut review = make_review(
            group,
            reason,
            Vec::new(),
            Some(tmdb_id),
            Some(scrape.title.clone()),
            now,
            None,
        );
        review.file_ids = rejected;
        Some(review)
    };
    ResolvedGroup {
        write: Some(GroupWrite::LinkShow {
            files: valid_files,
            scrape,
            needs_completion,
            season_writes,
            episode_scrapes,
            by_name: None,
        }),
        review,
        disconnect_auto_files,
    }
}

pub(super) async fn handle_movie_accept(
    group: &MatchGroup,
    tmdb_id: u64,
    session: &TmdbSession,
    cancel: &CancellationToken,
    now: i64,
) -> ResolvedGroup {
    let client = match session.client() {
        Ok(client) => client,
        Err(error) => return error_resolved(group, &error, now),
    };
    let tmdb = match fetch_movie_scrape(&client, tmdb_id, cancel).await {
        Ok(scrape) => scrape,
        Err(error) => {
            session.handle_error(&error);
            return error_resolved(group, &error, now);
        }
    };
    let scrape = merge_movie_scrape(group.nfo.as_ref(), &group.ids, tmdb);
    let files = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .map(|item| (item.file.id, item.parsed.part))
        .collect();
    ResolvedGroup {
        write: Some(GroupWrite::LinkMovie {
            files,
            scrape,
            needs_completion: false,
        }),
        review: None,
        disconnect_auto_files: Vec::new(),
    }
}

pub(super) fn candidate_identity_matches(group: &MatchGroup, candidate: &Candidate) -> bool {
    if let (Some(group_year), Some(candidate_year)) = (group.year, candidate.year) {
        if group_year != candidate_year {
            return false;
        }
    }
    let group_title = normalize_candidate_title(&group.title);
    let candidate_title = normalize_candidate_title(&candidate.title);
    let candidate_original = candidate
        .original_title
        .as_deref()
        .map(normalize_candidate_title)
        .unwrap_or_default();
    let allowed_titles: Vec<String> = group
        .query_titles
        .iter()
        .map(|title| normalize_candidate_title(title))
        .collect();
    (!candidate_title.is_empty() && candidate_title == group_title)
        || allowed_titles.contains(&candidate_title)
        || (!candidate_original.is_empty() && allowed_titles.contains(&candidate_original))
}

pub(super) fn candidate_fits_group(
    group: &MatchGroup,
    candidate: &Candidate,
    seasons: &[(u32, u32)],
) -> bool {
    if !candidate_identity_matches(group, candidate) {
        return false;
    }
    let season_map: HashMap<u32, u32> = seasons.iter().copied().collect();
    let total_regular: u32 = seasons
        .iter()
        .filter(|(season, _)| *season > 0)
        .map(|(_, count)| *count)
        .sum();
    // Numbers that convert cleanly fit even when they are not the season's
    // own.
    let mut regular: Vec<(u32, u32)> = seasons
        .iter()
        .filter(|(season, count)| *season > 0 && *count > 0)
        .copied()
        .collect();
    regular.sort_unstable();
    let numbered: Vec<NumberedFile> = group
        .files
        .iter()
        .filter(|item| item.is_pending)
        .map(|item| NumberedFile {
            id: item.file.id,
            numbering: item.parsed.numbering.clone(),
            final_season: item.parsed.final_season,
            linked: Vec::new(),
        })
        .collect();
    let converted = convert_numbers(&regular, &numbered);
    let mut checked_any = false;
    for item in group.files.iter().filter(|item| item.is_pending) {
        if matches!(converted.get(&item.file.id), Some(Converted::Mapped(_))) {
            checked_any = true;
            continue;
        }
        match &item.parsed.numbering {
            Numbering::Season {
                season, episodes, ..
            } => {
                let Some(count) = season_map.get(season) else {
                    return false;
                };
                if episodes.iter().any(|ep| *ep > count.saturating_add(3)) {
                    return false;
                }
                checked_any = true;
            }
            Numbering::Running { episodes } => {
                if episodes
                    .iter()
                    .any(|ep| *ep > total_regular.saturating_add(3))
                {
                    return false;
                }
                checked_any = true;
            }
            Numbering::Special {
                number: Some(number),
                ..
            } => {
                let Some(count) = season_map.get(&0) else {
                    return false;
                };
                if *number > count.saturating_add(3) {
                    return false;
                }
                checked_any = true;
            }
            _ => {}
        }
    }
    checked_any
}

pub(super) fn normalize_candidate_title(title: &str) -> String {
    velox_metadata::normalize_title(title)
}
