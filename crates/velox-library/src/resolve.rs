use crate::plan::{
    direct_movie_outcome, direct_show_episodes, file_name_of, merge_episode_scrape,
    merge_movie_scrape, merge_show_scrape, nfo_for_episode, nfo_has_title, nfo_show_scrape,
    numbering_query_key, resolve_numbering, GroupFile, MatchGroup,
};
use crate::tmdb::TmdbSession;
use crate::types::{LibraryOptions, TmdbStatus};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_metadata::naming::ExternalIds;
use velox_metadata::tmdb::{LibrarySeason, LibraryShow};
use velox_metadata::{
    Candidate, Confidence, MatchDecision, MatchKind, MatchQuery, NfoMetadata, NfoRootKind,
    Numbering, TmdbClient, TmdbError,
};
use velox_model::library::{
    EpisodeScrape, FileMatchState, MovieScrape, NewReviewGroup, ReviewCandidate, ReviewGroup,
    ReviewReason, ReviewTarget, SeasonScrape, ShowFile,
};
use velox_protocol::FileSystem;
use velox_storage::{GroupLinkWrite as GroupWrite, VeloxDatabase};

const SEVEN_DAYS_SECS: i64 = 7 * 24 * 3600;

#[derive(Debug, Clone, Default)]
pub(crate) struct ResolvedGroup {
    pub write: Option<GroupWrite>,
    pub review: Option<NewReviewGroup>,
    pub disconnect_auto_files: Vec<u64>,
}

fn match_kind(target: ReviewTarget) -> MatchKind {
    match target {
        ReviewTarget::Movie => MatchKind::Movie,
        ReviewTarget::Show => MatchKind::Show,
        ReviewTarget::Unknown => MatchKind::Unknown,
    }
}

fn review_target(kind: MatchKind) -> ReviewTarget {
    match kind {
        MatchKind::Movie => ReviewTarget::Movie,
        MatchKind::Show => ReviewTarget::Show,
        MatchKind::Unknown => ReviewTarget::Unknown,
    }
}

fn review_reason_for_error(error: &TmdbError) -> ReviewReason {
    match error {
        TmdbError::MissingCredential => ReviewReason::NotConfigured,
        TmdbError::Unauthorized => ReviewReason::KeyRejected,
        _ => ReviewReason::Offline,
    }
}

fn make_review(
    group: &MatchGroup,
    reason: ReviewReason,
    candidates: Vec<ReviewCandidate>,
    known_show_tmdb_id: Option<u64>,
    title: Option<String>,
    now: i64,
    query_key: Option<String>,
) -> NewReviewGroup {
    NewReviewGroup {
        source_id: group.source_id,
        folder: group.folder.clone(),
        target: group.target,
        title: title.unwrap_or_else(|| group.display_title.clone()),
        year: group.year,
        reason,
        known_show_tmdb_id,
        query_key: query_key.unwrap_or_else(|| {
            if matches!(
                reason,
                ReviewReason::EpisodeUnknown | ReviewReason::NeedsConversion
            ) {
                numbering_query_key(group)
            } else {
                group.query_key.clone()
            }
        }),
        last_attempt_at_epoch_sec: now,
        file_ids: group.pending_ids(),
        candidates,
    }
}

fn review_candidate_from_match(candidate: Candidate, seasons: Vec<(u32, u32)>) -> ReviewCandidate {
    ReviewCandidate {
        target: review_target(candidate.kind),
        tmdb_id: candidate.tmdb_id,
        title: candidate.title,
        original_title: candidate.original_title,
        year: candidate.year,
        overview: candidate.overview,
        poster_path: candidate.poster_path,
        seasons,
        reasons_json: serde_json::to_string(&candidate.reasons).unwrap_or_else(|_| "[]".into()),
    }
}

fn placeholder_candidate(
    group: &MatchGroup,
    tmdb_id: u64,
    title: &str,
    seasons: Vec<(u32, u32)>,
) -> ReviewCandidate {
    ReviewCandidate {
        target: group.target,
        tmdb_id,
        title: title.to_string(),
        original_title: None,
        year: group.year,
        overview: None,
        poster_path: None,
        seasons,
        reasons_json: "[\"id_conflict\"]".into(),
    }
}

fn old_review_skippable(
    group: &MatchGroup,
    old: Option<&ReviewGroup>,
    now: i64,
) -> Option<ReviewGroup> {
    let old = old?;
    let expected_key = if matches!(
        old.reason,
        ReviewReason::EpisodeUnknown | ReviewReason::NeedsConversion
    ) {
        numbering_query_key(group)
    } else {
        group.query_key.clone()
    };
    if old.query_key != expected_key {
        return None;
    }
    if now.saturating_sub(old.last_attempt_at_epoch_sec) >= SEVEN_DAYS_SECS {
        return None;
    }
    matches!(
        old.reason,
        ReviewReason::NotFound
            | ReviewReason::Ambiguous
            | ReviewReason::EpisodeUnknown
            | ReviewReason::NeedsConversion
    )
    .then(|| old.clone())
}

fn review_from_old(group: &MatchGroup, old: &ReviewGroup) -> ResolvedGroup {
    ResolvedGroup {
        write: None,
        review: Some(NewReviewGroup {
            source_id: group.source_id,
            folder: group.folder.clone(),
            target: group.target,
            title: old.title.clone(),
            year: old.year,
            reason: old.reason,
            known_show_tmdb_id: old.known_show_tmdb_id,
            query_key: old.query_key.clone(),
            last_attempt_at_epoch_sec: old.last_attempt_at_epoch_sec,
            file_ids: group.pending_ids(),
            candidates: old.candidates.clone(),
        }),
        disconnect_auto_files: Vec::new(),
    }
}

fn direct_fallback(group: &MatchGroup, now: i64) -> Option<ResolvedGroup> {
    if !nfo_has_title(group.nfo.as_ref()) {
        return None;
    }
    let show_target = match group.target {
        ReviewTarget::Movie => false,
        ReviewTarget::Show => true,
        ReviewTarget::Unknown => matches!(
            group.nfo.as_ref().and_then(|nfo| nfo.kind),
            Some(NfoRootKind::Show) | Some(NfoRootKind::Episode)
        ),
    };
    if !show_target {
        let (files, scrape) = direct_movie_outcome(group)?;
        return Some(ResolvedGroup {
            write: Some(GroupWrite::LinkMovie {
                files,
                scrape,
                needs_completion: true,
            }),
            review: None,
            disconnect_auto_files: Vec::new(),
        });
    }
    let nfo = group.nfo.as_ref()?;
    let scrape = nfo_show_scrape(nfo, &group.ids);
    let (files, episode_scrapes, rejected) = direct_show_episodes(group);
    if files.is_empty() {
        return None;
    }
    let disconnect_auto_files = rejected.clone();
    let review = if rejected.is_empty() {
        None
    } else {
        let mut review = make_review(
            group,
            ReviewReason::EpisodeUnknown,
            Vec::new(),
            group.ids.tmdb,
            Some(scrape.title.clone()),
            now,
            None,
        );
        review.file_ids = rejected;
        Some(review)
    };
    Some(ResolvedGroup {
        write: Some(GroupWrite::LinkShow {
            files,
            scrape,
            needs_completion: true,
            season_writes: Vec::new(),
            episode_scrapes,
            by_name: None,
        }),
        review,
        disconnect_auto_files,
    })
}

fn error_resolved(group: &MatchGroup, error: &TmdbError, now: i64) -> ResolvedGroup {
    let reason = review_reason_for_error(error);
    if let Some(resolved) = direct_fallback(group, now) {
        return resolved;
    }
    let known_show = if group.target == ReviewTarget::Show {
        group.ids.tmdb
    } else {
        None
    };
    ResolvedGroup {
        write: None,
        review: Some(make_review(
            group,
            reason,
            Vec::new(),
            known_show,
            None,
            now,
            None,
        )),
        disconnect_auto_files: Vec::new(),
    }
}

/// Global positions in the regular seasons for a filename that carries
/// regular episode numbering. Specials, dates and unnumbered files return
/// `None`.
mod convert;
mod date;
mod follow;
mod handlers;
mod names;
mod title_season;

pub(crate) use convert::Layout;
use convert::*;
use date::*;
use follow::*;
use handlers::*;
use title_season::match_title_season;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn resolve_group(
    group: MatchGroup,
    session: &TmdbSession,
    fs: &Arc<dyn FileSystem>,
    db: &Arc<VeloxDatabase>,
    options: &LibraryOptions,
    old_review: Option<&ReviewGroup>,
    cancel: &CancellationToken,
    now: i64,
) -> ResolvedGroup {
    let by_name = options.library_from_names && !session.has_client();
    if let Some(result) = try_follow_existing(&group, session, by_name, now, cancel).await {
        match result {
            Ok(resolved) => return resolved,
            Err(error) => return error_resolved(&group, &error, now),
        }
    }
    if by_name {
        return names::resolve_by_name(&group, now);
    }
    if let Some(old) = old_review_skippable(&group, old_review, now) {
        return review_from_old(&group, &old);
    }
    if group.id_conflict.is_some() {
        return resolve_conflict(&group, session, now).await;
    }
    let query_titles = group.query_titles.clone();
    let ids = group.ids.clone();
    if query_titles.is_empty() && !group.has_external_ids() {
        return ResolvedGroup {
            write: None,
            review: Some(make_review(
                &group,
                ReviewReason::NotFound,
                Vec::new(),
                None,
                None,
                now,
                None,
            )),
            disconnect_auto_files: group.pending_ids(),
        };
    }
    let nfo_evidence = crate::plan::nfo_has_title(group.nfo.as_ref())
        || group
            .ids
            .imdb
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        || group.ids.tvdb.is_some()
        || group.nfo_ids.tmdb.is_some()
        || group
            .nfo_ids
            .imdb
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        || group.nfo_ids.tvdb.is_some()
        || group.episode_nfos.values().flatten().any(|nfo| {
            nfo.show_tmdb_id.is_some()
                || nfo
                    .show_title
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())
        });
    let low_confidence_movie = group.target == ReviewTarget::Movie
        && group.confidence == Confidence::Low
        && !group.has_external_ids()
        && !nfo_evidence;
    let runtime_ms = if session.status() == TmdbStatus::Ok
        && group.target == ReviewTarget::Movie
        && !group.has_external_ids()
        && (group.year.is_none() || low_confidence_movie)
    {
        probe_group_runtime(&group, fs, db, options, cancel).await
    } else {
        None
    };
    if cancel.is_cancelled() {
        return ResolvedGroup::default();
    }
    let query = MatchQuery {
        kind: match_kind(group.target),
        titles: query_titles,
        year: group.year,
        ids: ids.clone(),
        seasons: group.parsed_seasons.clone(),
        season_max_episodes: group.season_max_episodes.clone(),
        max_running_number: group.max_running_number,
        runtime_ms,
    };
    let decision = match session.match_query(&query).await {
        Ok(decision) => decision,
        Err(error) => return error_resolved(&group, &error, now),
    };
    if cancel.is_cancelled() {
        return ResolvedGroup::default();
    }
    match match_title_season(&group, &decision, session).await {
        Ok(Some((tmdb_id, season))) => {
            return handle_show_accept(&group, tmdb_id, session, Some(season), now).await;
        }
        Ok(None) => {}
        Err(error) => return error_resolved(&group, &error, now),
    }
    match decision {
        MatchDecision::Accept(candidate) => {
            if group.confidence == Confidence::Low && !group.has_external_ids() && !nfo_evidence {
                let movie_title_auto = group.target == ReviewTarget::Movie
                    && matches!(candidate.kind, MatchKind::Movie | MatchKind::Unknown)
                    && candidate
                        .reasons
                        .contains(&velox_metadata::MatchReason::MatchedTitle)
                    && candidate
                        .reasons
                        .contains(&velox_metadata::MatchReason::MatchedFirstTitle)
                    && candidate
                        .reasons
                        .contains(&velox_metadata::MatchReason::RuntimeClose)
                    && !candidate
                        .reasons
                        .contains(&velox_metadata::MatchReason::ClearPopularityLead)
                    && runtime_ms.is_some_and(|ms| ms >= 40 * 60_000);
                if !movie_title_auto {
                    let seasons = match candidate_seasons(&candidate, session).await {
                        Ok(seasons) => seasons,
                        Err(error) => return error_resolved(&group, &error, now),
                    };
                    let review_candidate = review_candidate_from_match(candidate, seasons);
                    return ResolvedGroup {
                        write: None,
                        review: Some(make_review(
                            &group,
                            ReviewReason::Ambiguous,
                            vec![review_candidate],
                            None,
                            None,
                            now,
                            None,
                        )),
                        disconnect_auto_files: group.pending_ids(),
                    };
                }
            }
            let target = if group.target == ReviewTarget::Unknown {
                review_target(candidate.kind)
            } else {
                group.target
            };
            let tmdb_id = candidate.tmdb_id;
            match target {
                ReviewTarget::Show => handle_show_accept(&group, tmdb_id, session, None, now).await,
                _ => handle_movie_accept(&group, tmdb_id, session, cancel, now).await,
            }
        }
        MatchDecision::Ask(candidates) => {
            let mut with_seasons: Vec<(Candidate, Vec<(u32, u32)>)> = Vec::new();
            for candidate in candidates.into_iter().take(8) {
                let mut seasons = match candidate_seasons(&candidate, session).await {
                    Ok(seasons) => seasons,
                    Err(error) => return error_resolved(&group, &error, now),
                };
                if group.target != ReviewTarget::Movie
                    && candidate_identity_matches(&group, &candidate)
                    && !candidate_fits_group(&group, &candidate, &seasons)
                    && session.refresh_show(candidate.tmdb_id).await.is_some()
                {
                    seasons = match candidate_seasons(&candidate, session).await {
                        Ok(seasons) => seasons,
                        Err(error) => return error_resolved(&group, &error, now),
                    };
                }
                with_seasons.push((candidate, seasons));
            }
            if group.target != ReviewTarget::Movie {
                let fitting: Vec<usize> = with_seasons
                    .iter()
                    .enumerate()
                    .filter(|(_, (candidate, seasons))| {
                        matches!(candidate.kind, MatchKind::Show | MatchKind::Unknown)
                            && candidate_fits_group(&group, candidate, seasons)
                    })
                    .map(|(index, _)| index)
                    .collect();
                let single_show_candidate = with_seasons.len() == 1
                    && group.target != ReviewTarget::Movie
                    && matches!(with_seasons[0].0.kind, MatchKind::Show | MatchKind::Unknown)
                    && candidate_identity_matches(&group, &with_seasons[0].0);
                if fitting.len() == 1 || single_show_candidate {
                    let chosen = if fitting.len() == 1 { fitting[0] } else { 0 };
                    let (candidate, _) = &with_seasons[chosen];
                    let target = if group.target == ReviewTarget::Unknown {
                        review_target(candidate.kind)
                    } else {
                        group.target
                    };
                    match target {
                        ReviewTarget::Show => {
                            return handle_show_accept(
                                &group,
                                candidate.tmdb_id,
                                session,
                                None,
                                now,
                            )
                            .await
                        }
                        _ => {
                            return handle_movie_accept(
                                &group,
                                candidate.tmdb_id,
                                session,
                                cancel,
                                now,
                            )
                            .await
                        }
                    }
                }
            }
            let mut review_candidates = Vec::new();
            for (candidate, seasons) in with_seasons {
                review_candidates.push(review_candidate_from_match(candidate, seasons));
            }
            ResolvedGroup {
                write: None,
                review: Some(make_review(
                    &group,
                    ReviewReason::Ambiguous,
                    review_candidates,
                    None,
                    None,
                    now,
                    None,
                )),
                disconnect_auto_files: group.pending_ids(),
            }
        }
        MatchDecision::NoMatch => ResolvedGroup {
            write: None,
            review: Some(make_review(
                &group,
                ReviewReason::NotFound,
                Vec::new(),
                None,
                None,
                now,
                None,
            )),
            disconnect_auto_files: group.pending_ids(),
        },
    }
}
