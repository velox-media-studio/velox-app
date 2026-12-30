//! Metadata matching against a replaceable external data source.

use crate::naming::ExternalIds;
use crate::tmdb::TmdbError;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use unicode_normalization::UnicodeNormalization;

/// Kind of an item being matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MatchKind {
    Movie,
    Show,
    #[default]
    Unknown,
}

/// Accepted external identifier systems for lookup by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExternalSource {
    Imdb,
    Tvdb,
}

impl ExternalSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ExternalSource::Imdb => "imdb_id",
            ExternalSource::Tvdb => "tvdb_id",
        }
    }
}

/// Query passed to the matcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatchQuery {
    pub kind: MatchKind,
    /// Candidate titles, most trusted first.
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub ids: ExternalIds,
    pub seasons: Vec<u32>,
    /// Highest episode number seen for each season in filenames/NFO.
    pub season_max_episodes: Vec<(u32, u32)>,
    pub max_running_number: Option<u32>,
    pub runtime_ms: Option<u64>,
}

/// One search result returned by a [`MatchDataSource`].
#[derive(Debug, Clone, PartialEq)]
pub struct SourceCandidate {
    pub kind: MatchKind,
    pub tmdb_id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub poster_path: Option<String>,
    pub overview: Option<String>,
    pub popularity: f64,
    pub vote_average: Option<f64>,
}

/// Extra details fetched only for the most promising candidates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SourceDetails {
    /// Translated and alternative titles.
    pub aliases: Vec<String>,
    /// Movie runtime in milliseconds, when known.
    pub runtime_ms: Option<u64>,
    /// Last air year for shows, when known.
    pub last_air_year: Option<u16>,
    /// Season number and episode count pairs for shows.
    pub seasons: Vec<(u32, u32)>,
}

/// Replaceable source of search and detail data.
pub trait MatchDataSource {
    fn search_movie(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> impl Future<Output = Result<Vec<SourceCandidate>, TmdbError>> + Send;

    fn search_show(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> impl Future<Output = Result<Vec<SourceCandidate>, TmdbError>> + Send;

    fn find_by_external(
        &self,
        source: ExternalSource,
        id: &str,
    ) -> impl Future<Output = Result<Vec<SourceCandidate>, TmdbError>> + Send;

    fn get_movie(
        &self,
        tmdb_id: u64,
    ) -> impl Future<Output = Result<Option<SourceCandidate>, TmdbError>> + Send;

    fn get_show(
        &self,
        tmdb_id: u64,
    ) -> impl Future<Output = Result<Option<SourceCandidate>, TmdbError>> + Send;

    fn details(
        &self,
        kind: MatchKind,
        tmdb_id: u64,
    ) -> impl Future<Output = Result<SourceDetails, TmdbError>> + Send;
}

/// Why a candidate looks like the requested item, or why it was not
/// accepted automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchReason {
    MatchedExternalId(ExternalSource),
    MatchedTmdbId,
    MatchedTitle,
    MatchedOriginalTitle,
    MatchedAlias,
    MatchedFirstTitle,
    TitleMismatch,
    YearExact,
    YearWithinOne,
    YearAfterPremiere,
    YearAfterEnd,
    YearTooFar,
    YearMissing,
    YearNotProvided,
    SingleTitleMatch,
    ClearPopularityLead,
    PopularityNotDominant,
    NotDominant,
    MultipleCandidates,
    RuntimeClose,
    RuntimeMismatch,
    RuntimeMissing,
    MissingSeason,
    RunningNumberOutOfRange,
    NotFirstTitle,
    DirectIdFallback,
}

impl fmt::Display for MatchReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            MatchReason::MatchedExternalId(ExternalSource::Imdb) => "matched IMDb id",
            MatchReason::MatchedExternalId(ExternalSource::Tvdb) => "matched TVDB id",
            MatchReason::MatchedTmdbId => "matched TMDB id",
            MatchReason::MatchedTitle => "title matches exactly",
            MatchReason::MatchedOriginalTitle => "original title matches exactly",
            MatchReason::MatchedAlias => "an alias matches exactly",
            MatchReason::MatchedFirstTitle => "matched the most trusted title",
            MatchReason::TitleMismatch => "title does not match any known name",
            MatchReason::YearExact => "year matches",
            MatchReason::YearWithinOne => "year differs by one",
            MatchReason::YearAfterPremiere => "year is after the premiere year",
            MatchReason::YearAfterEnd => "year is too far after the final air year",
            MatchReason::YearTooFar => "year differs too much",
            MatchReason::YearMissing => "candidate has no year",
            MatchReason::YearNotProvided => "query has no year",
            MatchReason::SingleTitleMatch => "only one title match",
            MatchReason::ClearPopularityLead => "popularity is at least five times the runner-up",
            MatchReason::PopularityNotDominant => "popularity does not lead clearly enough",
            MatchReason::NotDominant => "another candidate compares better",
            MatchReason::MultipleCandidates => "multiple candidates are plausible",
            MatchReason::RuntimeClose => "runtime is within twenty percent",
            MatchReason::RuntimeMismatch => "runtime differs by more than twenty percent",
            MatchReason::RuntimeMissing => "candidate runtime is unknown",
            MatchReason::MissingSeason => "a required season is missing",
            MatchReason::RunningNumberOutOfRange => "running number exceeds total episodes",
            MatchReason::NotFirstTitle => "only a later query title matched without a year",
            MatchReason::DirectIdFallback => "id lookup found nothing, fell back to title search",
        };
        f.write_str(text)
    }
}

/// One candidate shown to the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub kind: MatchKind,
    pub tmdb_id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub poster_path: Option<String>,
    pub overview: Option<String>,
    pub score: f32,
    pub reasons: Vec<MatchReason>,
}

/// Result of matching one query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MatchDecision {
    Accept(Candidate),
    Ask(Vec<Candidate>),
    NoMatch,
}

#[derive(Debug, Clone)]
struct WorkingCandidate {
    source: SourceCandidate,
    best_title_index: Option<usize>,
    title_count: usize,
    year_rank: u8,
    season_fit: Option<bool>,
    runtime_ok: bool,
    score: f32,
    reasons: Vec<MatchReason>,
    blocked: bool,
}

fn external_ids_empty(ids: &ExternalIds) -> bool {
    ids.tmdb.is_none()
        && ids
            .imdb
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
        && ids.tvdb.is_none()
}

fn roman_to_digit(token: &str) -> Option<&'static str> {
    match token {
        "ii" => Some("2"),
        "iii" => Some("3"),
        "iv" => Some("4"),
        "vi" => Some("6"),
        "vii" => Some("7"),
        "viii" => Some("8"),
        "ix" => Some("9"),
        _ => None,
    }
}

/// Normalizes a title for exact comparison: full-width forms, accents and
/// case are folded, punctuation and whitespace are removed, `&` equals
/// `and`, and standalone Roman numerals II–IX equal Arabic digits.
pub fn normalize_title(input: &str) -> String {
    let folded: String = input
        .chars()
        .map(|ch| match ch {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFEE0).unwrap_or(ch),
            '\u{3000}' => ' ',
            _ => ch,
        })
        .collect();
    let decomposed: String = folded
        .nfkd()
        .filter(|ch| !('\u{0300}'..='\u{036F}').contains(ch))
        .flat_map(|ch| ch.to_lowercase())
        .collect();

    let mut out = String::with_capacity(decomposed.len());
    let mut token = String::new();
    let flush = |out: &mut String, token: &mut String| {
        if token.is_empty() {
            return;
        }
        if let Some(digit) = roman_to_digit(token) {
            out.push_str(digit);
        } else {
            out.push_str(token);
        }
        token.clear();
    };
    for ch in decomposed.chars() {
        if ch.is_alphanumeric() {
            token.push(ch);
        } else {
            flush(&mut out, &mut token);
            if ch == '&' {
                out.push_str("and");
            }
        }
    }
    flush(&mut out, &mut token);
    out
}

fn normalized_titles(titles: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for title in titles {
        let normalized = normalize_title(title);
        if !normalized.is_empty() && seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

fn candidate_matches(
    candidate: &SourceCandidate,
    aliases: &[String],
    query_titles: &[String],
) -> (Vec<usize>, Vec<MatchReason>) {
    let mut indices = Vec::new();
    let mut reasons = Vec::new();
    let title = normalize_title(&candidate.title);
    let original = candidate
        .original_title
        .as_deref()
        .map(normalize_title)
        .unwrap_or_default();
    let aliases: Vec<String> = aliases.iter().map(|alias| normalize_title(alias)).collect();
    for (index, query_title) in query_titles.iter().enumerate() {
        let mut matched = false;
        if !title.is_empty() && &title == query_title {
            matched = true;
            if !reasons.contains(&MatchReason::MatchedTitle) {
                reasons.push(MatchReason::MatchedTitle);
            }
        }
        if !original.is_empty() && &original == query_title {
            matched = true;
            if !reasons.contains(&MatchReason::MatchedOriginalTitle) {
                reasons.push(MatchReason::MatchedOriginalTitle);
            }
        }
        if aliases
            .iter()
            .any(|alias| !alias.is_empty() && alias == query_title)
        {
            matched = true;
            if !reasons.contains(&MatchReason::MatchedAlias) {
                reasons.push(MatchReason::MatchedAlias);
            }
        }
        if matched {
            indices.push(index);
        }
    }
    (indices, reasons)
}

fn raw_title_matches(candidate: &SourceCandidate, query_titles: &[String]) -> bool {
    let title = normalize_title(&candidate.title);
    let original = candidate
        .original_title
        .as_deref()
        .map(normalize_title)
        .unwrap_or_default();
    query_titles.iter().any(|query_title| {
        (!title.is_empty() && &title == query_title)
            || (!original.is_empty() && &original == query_title)
    })
}

fn year_rank_for(
    candidate: &SourceCandidate,
    details: &SourceDetails,
    query_year: u16,
) -> (u8, MatchReason, bool) {
    let Some(candidate_year) = candidate.year else {
        return (0, MatchReason::YearMissing, false);
    };
    match candidate.kind {
        MatchKind::Show => {
            if query_year == candidate_year {
                return (3, MatchReason::YearExact, true);
            }
            if query_year < candidate_year {
                if candidate_year - query_year == 1 {
                    return (2, MatchReason::YearWithinOne, true);
                }
                return (0, MatchReason::YearTooFar, false);
            }
            if let Some(last_air_year) = details.last_air_year {
                if query_year > last_air_year.saturating_add(1) {
                    return (0, MatchReason::YearAfterEnd, false);
                }
            }
            if query_year - candidate_year == 1 {
                (2, MatchReason::YearWithinOne, true)
            } else {
                (1, MatchReason::YearAfterPremiere, true)
            }
        }
        MatchKind::Movie | MatchKind::Unknown => {
            let diff = query_year.abs_diff(candidate_year);
            match diff {
                0 => (3, MatchReason::YearExact, true),
                1 => (2, MatchReason::YearWithinOne, true),
                _ => (0, MatchReason::YearTooFar, false),
            }
        }
    }
}

fn runtime_matches(query_ms: u64, candidate_ms: u64) -> bool {
    let diff = query_ms.abs_diff(candidate_ms) as f64;
    diff / (query_ms.max(1) as f64) <= 0.20
}

fn base_score(
    candidate: &SourceCandidate,
    best_title_index: Option<usize>,
    title_count: usize,
    query_year: Option<u16>,
    query_runtime_ms: Option<u64>,
    runtime_ms: Option<u64>,
) -> f32 {
    let mut score = 0.0f32;
    if let Some(index) = best_title_index {
        score += 100.0 - (index as f32).min(50.0) * 2.0;
        score += title_count as f32 * 8.0;
    }
    if let (Some(query), Some(candidate_year)) = (query_year, candidate.year) {
        match candidate.kind {
            MatchKind::Show => {
                if query == candidate_year {
                    score += 40.0;
                } else if query.abs_diff(candidate_year) == 1 {
                    score += 20.0;
                } else if query > candidate_year {
                    score += 10.0;
                }
            }
            _ => {
                let diff = query.abs_diff(candidate_year);
                if diff == 0 {
                    score += 40.0;
                } else if diff == 1 {
                    score += 20.0;
                }
            }
        }
    }
    if let (Some(query_ms), Some(candidate_ms)) = (query_runtime_ms, runtime_ms) {
        if candidate.kind == MatchKind::Movie {
            score += if runtime_matches(query_ms, candidate_ms) {
                10.0
            } else {
                -20.0
            };
        }
    }
    score += ((1.0 + candidate.popularity.max(0.0)).ln() as f32).min(20.0);
    if let Some(vote) = candidate.vote_average {
        score += (vote.clamp(0.0, 10.0) as f32) * 0.5;
    }
    score
}

fn dedup_sort_candidates(candidates: &mut [WorkingCandidate]) {
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.source
                    .popularity
                    .partial_cmp(&a.source.popularity)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| (a.source.kind as u8).cmp(&(b.source.kind as u8)))
            .then_with(|| a.source.tmdb_id.cmp(&b.source.tmdb_id))
    });
}

fn kind_compatible(query_kind: MatchKind, candidate_kind: MatchKind) -> bool {
    query_kind == MatchKind::Unknown
        || candidate_kind == MatchKind::Unknown
        || query_kind == candidate_kind
}

fn candidate_to_public(working: &WorkingCandidate) -> Candidate {
    let source = &working.source;
    Candidate {
        kind: source.kind,
        tmdb_id: source.tmdb_id,
        title: source.title.clone(),
        original_title: source.original_title.clone(),
        year: source.year,
        poster_path: source.poster_path.clone(),
        overview: source.overview.clone(),
        score: working.score,
        reasons: working.reasons.clone(),
    }
}

async fn fetch_candidate_details<S: MatchDataSource + ?Sized>(
    source: &S,
    candidate: &SourceCandidate,
) -> Result<SourceDetails, TmdbError> {
    match source.details(candidate.kind, candidate.tmdb_id).await {
        Ok(details) => Ok(details),
        Err(TmdbError::NotFound) => Ok(SourceDetails::default()),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ComparisonMetrics {
    title_rank: usize,
    year_rank: u8,
    title_count: usize,
    season_fit: Option<bool>,
}

fn season_no_worse(left: Option<bool>, right: Option<bool>) -> bool {
    match (left, right) {
        (Some(a), Some(b)) => a >= b,
        _ => true,
    }
}

fn season_better(left: Option<bool>, right: Option<bool>) -> bool {
    matches!((left, right), (Some(true), Some(false)))
}

fn metrics_no_worse(left: ComparisonMetrics, right: ComparisonMetrics) -> bool {
    left.title_rank <= right.title_rank
        && left.year_rank >= right.year_rank
        && left.title_count >= right.title_count
        && season_no_worse(left.season_fit, right.season_fit)
}

fn metrics_better(left: ComparisonMetrics, right: ComparisonMetrics) -> bool {
    left.title_rank < right.title_rank
        || left.year_rank > right.year_rank
        || left.title_count > right.title_count
        || season_better(left.season_fit, right.season_fit)
}

fn metrics_equal(left: ComparisonMetrics, right: ComparisonMetrics) -> bool {
    left.title_rank == right.title_rank
        && left.year_rank == right.year_rank
        && left.title_count == right.title_count
        && left.season_fit == right.season_fit
}

fn evaluate_seasons(
    query: &MatchQuery,
    candidate: &SourceCandidate,
    details: &SourceDetails,
) -> Vec<MatchReason> {
    if candidate.kind != MatchKind::Show {
        return Vec::new();
    }
    let needs_seasons = !query.seasons.is_empty();
    let needs_running = query.max_running_number.is_some();
    if !needs_seasons && !needs_running {
        return Vec::new();
    }
    let mut reasons = Vec::new();
    let available: HashMap<u32, u32> = details.seasons.iter().copied().collect();
    let mut missing_season = false;
    for season in &query.seasons {
        let present = available.get(season).is_some_and(|count| *count > 0);
        if !present {
            reasons.push(MatchReason::MissingSeason);
            missing_season = true;
            break;
        }
    }
    for (season, max_episode) in &query.season_max_episodes {
        match available.get(season) {
            Some(count) => {
                if *max_episode > count.saturating_add(3)
                    && !reasons.contains(&MatchReason::RunningNumberOutOfRange)
                {
                    reasons.push(MatchReason::RunningNumberOutOfRange);
                }
            }
            None => {
                if !missing_season && !reasons.contains(&MatchReason::MissingSeason) {
                    reasons.push(MatchReason::MissingSeason);
                    missing_season = true;
                }
            }
        }
    }
    if let Some(max_running) = query.max_running_number {
        let total: u32 = details
            .seasons
            .iter()
            .filter(|(season_number, _)| *season_number > 0)
            .map(|(_, count)| *count)
            .sum();
        if max_running > total {
            reasons.push(MatchReason::RunningNumberOutOfRange);
        }
    }
    reasons
}

/// Matches a query against a data source.
///
/// Identifier lookups are tried first and only fall back to title search when
/// no identifier returns a result. Ambiguous candidates are returned for user
/// confirmation with explainable reasons.
pub async fn match_media<S: MatchDataSource + ?Sized>(
    source: &S,
    query: &MatchQuery,
) -> Result<MatchDecision, TmdbError> {
    let query_titles = normalized_titles(&query.titles);
    let mut id_fallback_reasons = Vec::new();

    if !external_ids_empty(&query.ids) {
        let mut id_candidates: Vec<SourceCandidate> = Vec::new();
        let mut id_reason: Option<MatchReason> = None;

        if let Some(tmdb_id) = query.ids.tmdb {
            id_reason = Some(MatchReason::MatchedTmdbId);
            if query.kind != MatchKind::Show {
                if let Some(candidate) = source.get_movie(tmdb_id).await? {
                    if kind_compatible(query.kind, MatchKind::Movie) {
                        id_candidates.push(candidate);
                    }
                }
            }
            if query.kind != MatchKind::Movie {
                if let Some(candidate) = source.get_show(tmdb_id).await? {
                    if kind_compatible(query.kind, MatchKind::Show) {
                        id_candidates.push(candidate);
                    }
                }
            }
        }

        if id_candidates.is_empty() {
            if let Some(imdb_id) = query
                .ids
                .imdb
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                let found = source
                    .find_by_external(ExternalSource::Imdb, imdb_id)
                    .await?;
                let compatible: Vec<_> = found
                    .into_iter()
                    .filter(|candidate| kind_compatible(query.kind, candidate.kind))
                    .collect();
                if !compatible.is_empty() {
                    id_reason = Some(MatchReason::MatchedExternalId(ExternalSource::Imdb));
                    id_candidates.extend(compatible);
                }
            }
        }

        if id_candidates.is_empty() {
            if let Some(tvdb_id) = query.ids.tvdb {
                let found = source
                    .find_by_external(ExternalSource::Tvdb, &tvdb_id.to_string())
                    .await?;
                let compatible: Vec<_> = found
                    .into_iter()
                    .filter(|candidate| kind_compatible(query.kind, candidate.kind))
                    .collect();
                if !compatible.is_empty() {
                    id_reason = Some(MatchReason::MatchedExternalId(ExternalSource::Tvdb));
                    id_candidates.extend(compatible);
                }
            }
        }

        let mut seen = HashSet::new();
        id_candidates.retain(|candidate| seen.insert((candidate.kind, candidate.tmdb_id)));
        if !id_candidates.is_empty() {
            let reason = id_reason.unwrap_or(MatchReason::MatchedTmdbId);
            let mut working: Vec<WorkingCandidate> = id_candidates
                .into_iter()
                .map(|candidate| WorkingCandidate {
                    score: 1000.0,
                    source: candidate,
                    best_title_index: None,
                    title_count: 0,
                    year_rank: 0,
                    season_fit: None,
                    runtime_ok: true,
                    reasons: vec![reason.clone()],
                    blocked: false,
                })
                .collect();
            dedup_sort_candidates(&mut working);
            if working.len() == 1 {
                return Ok(MatchDecision::Accept(candidate_to_public(&working[0])));
            }
            for item in &mut working {
                item.reasons.push(MatchReason::MultipleCandidates);
            }
            working.truncate(6);
            return Ok(MatchDecision::Ask(
                working.iter().map(candidate_to_public).collect(),
            ));
        }
        id_fallback_reasons.push(MatchReason::DirectIdFallback);
    }

    if query_titles.is_empty() {
        return Ok(MatchDecision::NoMatch);
    }

    let mut raw: HashMap<(MatchKind, u64), SourceCandidate> = HashMap::new();
    let mut search_order: Vec<(MatchKind, u64)> = Vec::new();

    for title in &query.titles {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            continue;
        }
        let kinds: &[MatchKind] = match query.kind {
            MatchKind::Movie => &[MatchKind::Movie],
            MatchKind::Show => &[MatchKind::Show],
            MatchKind::Unknown => &[MatchKind::Movie, MatchKind::Show],
        };

        for &kind in kinds {
            let mut results = match kind {
                MatchKind::Movie => source.search_movie(trimmed, query.year).await?,
                MatchKind::Show => source.search_show(trimmed, query.year).await?,
                MatchKind::Unknown => Vec::new(),
            };
            if query.year.is_some() && !results.iter().any(|c| raw_title_matches(c, &query_titles))
            {
                let without_year = match kind {
                    MatchKind::Movie => source.search_movie(trimmed, None).await?,
                    MatchKind::Show => source.search_show(trimmed, None).await?,
                    MatchKind::Unknown => Vec::new(),
                };
                results.extend(without_year);
            }
            for mut candidate in results {
                if candidate.kind == MatchKind::Unknown {
                    candidate.kind = kind;
                }
                if !kind_compatible(query.kind, candidate.kind) {
                    continue;
                }
                let key = (candidate.kind, candidate.tmdb_id);
                if raw.contains_key(&key) {
                    continue;
                }
                search_order.push(key);
                raw.insert(key, candidate);
            }
        }
    }

    if raw.is_empty() {
        return Ok(MatchDecision::NoMatch);
    }

    let mut pre_rank: Vec<(f32, (MatchKind, u64))> = raw
        .iter()
        .map(|(key, candidate)| {
            let (indices, _) = candidate_matches(candidate, &[], &query_titles);
            let best = indices.first().copied();
            let score = base_score(
                candidate,
                best,
                indices.len(),
                query.year,
                query.runtime_ms,
                None,
            );
            (score, *key)
        })
        .collect();
    pre_rank.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1 .1.cmp(&b.1 .1))
    });
    let top_keys: Vec<_> = pre_rank.iter().take(3).map(|(_, key)| *key).collect();

    let mut details_map: HashMap<(MatchKind, u64), SourceDetails> = HashMap::new();
    for key in top_keys {
        let candidate = &raw[&key];
        let details = fetch_candidate_details(source, candidate).await?;
        details_map.insert(key, details);
    }

    let mut working: Vec<WorkingCandidate> = Vec::new();
    for key in search_order {
        let candidate = raw.remove(&key).unwrap();
        let details = details_map.remove(&key).unwrap_or_default();
        let (mut indices, match_reasons) =
            candidate_matches(&candidate, &details.aliases, &query_titles);
        indices.sort_unstable();
        let best_title_index = indices.first().copied();
        let title_count = indices.len();
        let mut reasons = if best_title_index.is_some() {
            match_reasons
        } else {
            vec![MatchReason::TitleMismatch]
        };
        if best_title_index == Some(0) {
            reasons.push(MatchReason::MatchedFirstTitle);
        }
        let mut blocked = best_title_index.is_none();

        let mut year_rank = 0u8;
        if let Some(query_year) = query.year {
            let (rank, reason, compatible) = year_rank_for(&candidate, &details, query_year);
            year_rank = rank;
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
            if !compatible {
                blocked = true;
            }
        } else {
            reasons.push(MatchReason::YearNotProvided);
            if best_title_index.is_some() && best_title_index != Some(0) {
                blocked = true;
                reasons.push(MatchReason::NotFirstTitle);
            }
        }

        let season_failures = evaluate_seasons(query, &candidate, &details);
        let season_fit = if candidate.kind == MatchKind::Show
            && (!query.seasons.is_empty() || query.max_running_number.is_some())
        {
            Some(season_failures.is_empty())
        } else {
            None
        };
        if !season_failures.is_empty() {
            for reason in season_failures {
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
            if query.year.is_none() {
                blocked = true;
            }
        }

        let mut runtime_ok = true;
        if let (Some(query_ms), MatchKind::Movie) = (query.runtime_ms, candidate.kind) {
            match details.runtime_ms {
                Some(candidate_ms) => {
                    if runtime_matches(query_ms, candidate_ms) {
                        reasons.push(MatchReason::RuntimeClose);
                    } else {
                        runtime_ok = false;
                        blocked = true;
                        reasons.push(MatchReason::RuntimeMismatch);
                    }
                }
                None => reasons.push(MatchReason::RuntimeMissing),
            }
        }

        let score = base_score(
            &candidate,
            best_title_index,
            title_count,
            query.year,
            query.runtime_ms,
            details.runtime_ms,
        );
        working.push(WorkingCandidate {
            source: candidate,
            best_title_index,
            title_count,
            year_rank,
            season_fit,
            runtime_ok,
            score,
            reasons,
            blocked,
        });
    }

    let eligible: Vec<usize> = working
        .iter()
        .enumerate()
        .filter(|(_, item)| !item.blocked && item.best_title_index.is_some())
        .map(|(index, _)| index)
        .collect();

    let mut accept_index: Option<usize> = None;
    if eligible.len() == 1 {
        accept_index = Some(eligible[0]);
    } else if eligible.len() > 1 {
        let metrics = |index: usize| {
            let item = &working[index];
            ComparisonMetrics {
                title_rank: item.best_title_index.unwrap_or(usize::MAX),
                year_rank: item.year_rank,
                title_count: item.title_count,
                season_fit: item.season_fit,
            }
        };
        let mut dominant = None;
        for &index in &eligible {
            let own = metrics(index);
            let dominates_all = eligible.iter().all(|&other| {
                if other == index {
                    return true;
                }
                let other_metrics = metrics(other);
                metrics_no_worse(own, other_metrics) && metrics_better(own, other_metrics)
            });
            if dominates_all {
                dominant = Some(index);
                break;
            }
        }
        if let Some(index) = dominant {
            accept_index = Some(index);
        } else {
            let all_equal = eligible
                .windows(2)
                .all(|pair| metrics_equal(metrics(pair[0]), metrics(pair[1])));
            if all_equal {
                let mut by_popularity = eligible.clone();
                by_popularity.sort_by(|&a, &b| {
                    working[b]
                        .source
                        .popularity
                        .partial_cmp(&working[a].source.popularity)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                let top = by_popularity[0];
                let second = by_popularity[1];
                let top_pop = working[top].source.popularity.max(0.0);
                let second_pop = working[second].source.popularity.max(0.0);
                if working[top].runtime_ok && top_pop > 0.0 && top_pop >= second_pop * 5.0 {
                    working[top].reasons.push(MatchReason::ClearPopularityLead);
                    accept_index = Some(top);
                } else {
                    for &index in &eligible {
                        working[index]
                            .reasons
                            .push(MatchReason::PopularityNotDominant);
                        working[index].blocked = true;
                    }
                }
            } else {
                for &index in &eligible {
                    working[index].reasons.push(MatchReason::NotDominant);
                    working[index].blocked = true;
                }
            }
        }
    }

    if let Some(index) = accept_index {
        if let Some(reason) = id_fallback_reasons.first() {
            working[index].reasons.push(reason.clone());
        }
        return Ok(MatchDecision::Accept(candidate_to_public(&working[index])));
    }

    for item in &mut working {
        if item.best_title_index.is_some() && !item.blocked {
            item.reasons.push(MatchReason::NotDominant);
            item.blocked = true;
        }
        if item.reasons.is_empty() {
            item.reasons.push(MatchReason::TitleMismatch);
        }
    }
    dedup_sort_candidates(&mut working);
    working.truncate(6);
    Ok(MatchDecision::Ask(
        working.iter().map(candidate_to_public).collect(),
    ))
}

/// Result of converting a running episode number into season/episode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappedEpisode {
    pub season_number: u32,
    pub episode_number: u32,
    pub needs_confirmation: bool,
}

impl MappedEpisode {
    pub fn season(&self) -> u32 {
        self.season_number
    }

    pub fn episode(&self) -> u32 {
        self.episode_number
    }
}

/// Maps running episode numbers using `(season_number, episode_count)` pairs.
///
/// Season 0 specials are skipped and season numbers may be non-contiguous.
/// With only one regular season, numbers beyond its episode count are still
/// mapped directly because the metadata source may not have caught up yet.
pub fn map_running_numbers(seasons: &[(u32, u32)], numbers: &[u32]) -> Vec<Option<MappedEpisode>> {
    let regular: Vec<(u32, u32)> = seasons
        .iter()
        .copied()
        .filter(|(season_number, count)| *season_number > 0 && *count > 0)
        .collect();
    if regular.is_empty() {
        return vec![None; numbers.len()];
    }
    let single = regular.len() == 1;
    let first_count = regular[0].1 as u64;
    let total: u64 = regular.iter().map(|(_, count)| *count as u64).sum();
    numbers
        .iter()
        .map(|&number| {
            if number == 0 {
                return None;
            }
            let number = number as u64;
            if single {
                return Some(MappedEpisode {
                    season_number: regular[0].0,
                    episode_number: number as u32,
                    needs_confirmation: false,
                });
            }
            if number > total {
                return None;
            }
            let direct = number <= first_count;
            let mut remaining = number;
            for (season_number, count) in &regular {
                let count = *count as u64;
                if remaining <= count {
                    return Some(MappedEpisode {
                        season_number: *season_number,
                        episode_number: remaining as u32,
                        needs_confirmation: !direct,
                    });
                }
                remaining -= count;
            }
            None
        })
        .collect()
}
