//! Client for The Movie Database (TMDB) v3 API.
//!
//! The client never logs or embeds credentials in errors. It exposes both
//! raw typed responses and conversions into the library scrape structs.

use crate::matching::{
    ExternalSource, MatchDataSource, MatchDecision, MatchKind, MatchQuery, SourceCandidate,
    SourceDetails,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Semaphore;
use velox_model::library::{
    CreditInput, EpisodeScrape, ImageInput, ImageKind, MovieScrape, SeasonScrape, ShowScrape,
};

pub const TMDB_API_BASE: &str = "https://api.themoviedb.org/3";
pub const TMDB_IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
/// Required attribution text to display in the application settings/about UI.
pub const TMDB_ATTRIBUTION: &str =
    "This product uses the TMDB API but is not endorsed or certified by TMDB.";

const MAX_CONCURRENT_REQUESTS: usize = 6;
const MAX_RETRIES: usize = 3;

/// Error categories for TMDB requests.
///
/// Variants intentionally carry no URL or credential data.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TmdbError {
    #[error("TMDB credential is not configured")]
    MissingCredential,
    #[error("TMDB is unreachable; try again when online")]
    Offline,
    #[error("TMDB rate limit exceeded")]
    RateLimited,
    #[error("TMDB authorization failed")]
    Unauthorized,
    #[error("TMDB resource not found")]
    NotFound,
    #[error("TMDB server error")]
    Server,
    #[error("failed to decode TMDB response")]
    Decode,
    #[error("unexpected TMDB HTTP status {0}")]
    UnexpectedStatus(u16),
}

/// Client configuration.
#[derive(Clone)]
pub struct TmdbConfig {
    pub api_base: String,
    pub image_base: String,
    /// v3 API key or v4 Bearer token. An explicit `Bearer ` prefix is accepted.
    pub credential: String,
    pub language: String,
    pub fallback_languages: Vec<String>,
    pub region: Option<String>,
}

impl Default for TmdbConfig {
    fn default() -> Self {
        Self {
            api_base: TMDB_API_BASE.to_string(),
            image_base: TMDB_IMAGE_BASE.to_string(),
            credential: String::new(),
            language: "zh-CN".to_string(),
            fallback_languages: vec!["en-US".to_string()],
            region: None,
        }
    }
}

impl fmt::Debug for TmdbConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TmdbConfig")
            .field("api_base", &self.api_base)
            .field("image_base", &self.image_base)
            .field("credential", &"<redacted>")
            .field("language", &self.language)
            .field("fallback_languages", &self.fallback_languages)
            .field("region", &self.region)
            .finish()
    }
}

impl TmdbConfig {
    /// Builds a full image URL with the size chosen for the image kind.
    pub fn image_url(&self, kind: ImageKind, file_path: &str) -> String {
        build_image_url(&self.image_base, kind, file_path)
    }
}

fn build_image_url(image_base: &str, kind: ImageKind, file_path: &str) -> String {
    let trimmed = file_path.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    let size = match kind {
        ImageKind::Poster => "w500",
        ImageKind::Backdrop => "w1280",
        ImageKind::Still => "w300",
        ImageKind::Logo => "w500",
        ImageKind::Avatar => "w185",
        ImageKind::PauseFrame => "original",
    };
    format!(
        "{}/{}/{}",
        image_base.trim_end_matches('/'),
        size,
        trimmed.trim_start_matches('/')
    )
}

/// Sizes the image service offers per kind, as (URL segment, width). `original`
/// exists for every kind.
fn image_sizes(kind: ImageKind) -> &'static [(&'static str, u32)] {
    match kind {
        ImageKind::Poster => &[
            ("w92", 92),
            ("w154", 154),
            ("w185", 185),
            ("w342", 342),
            ("w500", 500),
            ("w780", 780),
        ],
        ImageKind::Backdrop => &[("w300", 300), ("w780", 780), ("w1280", 1280)],
        ImageKind::Still => &[("w92", 92), ("w185", 185), ("w300", 300)],
        ImageKind::Logo => &[
            ("w45", 45),
            ("w92", 92),
            ("w154", 154),
            ("w185", 185),
            ("w300", 300),
            ("w500", 500),
        ],
        // h632 is a height; profile pictures are 2:3.
        ImageKind::Avatar => &[("w45", 45), ("w185", 185), ("h632", 421)],
        ImageKind::PauseFrame => &[],
    }
}

/// Picks the URL to fetch for an image shown `min_width` pixels wide.
///
/// For an address under `image_base` this is the smallest size at least that
/// wide, else the original. Returns the URL and the widest request it is good
/// for, `u32::MAX` when there is nothing bigger. Other addresses come back
/// unchanged.
pub fn image_url_for_width(
    image_base: &str,
    kind: ImageKind,
    url: &str,
    min_width: u32,
) -> (String, u32) {
    let unchanged = || (url.to_string(), u32::MAX);
    let base = image_base.trim_end_matches('/');
    let Some((current, file)) = url
        .strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split_once('/'))
    else {
        return unchanged();
    };
    let sizes = image_sizes(kind);
    if current != "original" && !sizes.iter().any(|(name, _)| *name == current) {
        return unchanged();
    }
    let (size, covers) = sizes
        .iter()
        .copied()
        .find(|(_, width)| *width >= min_width)
        .unwrap_or(("original", u32::MAX));
    (format!("{base}/{size}/{file}"), covers)
}

#[derive(Clone)]
enum Credential {
    ApiKey(String),
    Bearer(String),
}

fn parse_credential(raw: &str) -> Result<Credential, TmdbError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TmdbError::MissingCredential);
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "bearer" | "bearer:" | "v4:" | "v3:" | "apikey:"
    ) {
        return Err(TmdbError::MissingCredential);
    }
    if let Some(rest) = lower
        .strip_prefix("bearer ")
        .or_else(|| lower.strip_prefix("bearer:"))
        .map(|_| &trimmed[7..])
    {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(TmdbError::MissingCredential);
        }
        return Ok(Credential::Bearer(rest.to_string()));
    }
    if let Some(rest) = lower
        .strip_prefix("apikey:")
        .map(|_| &trimmed["apikey:".len()..])
        .or_else(|| lower.strip_prefix("v3:").map(|_| &trimmed["v3:".len()..]))
    {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(TmdbError::MissingCredential);
        }
        return Ok(Credential::ApiKey(rest.to_string()));
    }
    if let Some(rest) = lower.strip_prefix("v4:").map(|_| &trimmed[3..]) {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(TmdbError::MissingCredential);
        }
        return Ok(Credential::Bearer(rest.to_string()));
    }
    if trimmed.starts_with("eyJ") || trimmed.contains('.') || trimmed.len() > 40 {
        Ok(Credential::Bearer(trimmed.to_string()))
    } else {
        Ok(Credential::ApiKey(trimmed.to_string()))
    }
}

/// Typed TMDB client.
#[derive(Clone)]
pub struct TmdbClient {
    config: TmdbConfig,
    credential: Credential,
    http: reqwest::Client,
    semaphore: Arc<Semaphore>,
    retry_base: Duration,
    request_count: Arc<AtomicU64>,
    response_cache: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl fmt::Debug for TmdbClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TmdbClient")
            .field("config", &self.config)
            .field("credential", &"<redacted>")
            .finish()
    }
}

/// Normalized search result usable by matching and UI search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TmdbSearchResult {
    pub id: u64,
    pub kind: MatchKind,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster_path: Option<String>,
    pub backdrop_path: Option<String>,
    pub vote_average: Option<f64>,
    pub popularity: Option<f64>,
}

impl TmdbSearchResult {
    fn into_source_candidate(self) -> SourceCandidate {
        SourceCandidate {
            kind: self.kind,
            tmdb_id: self.id,
            title: self.title,
            original_title: self.original_title,
            year: self.year,
            poster_path: self.poster_path,
            overview: self.overview,
            popularity: self.popularity.unwrap_or(0.0),
            vote_average: self.vote_average,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RawSearchResponse {
    #[serde(default)]
    results: Vec<RawSearchItem>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawSearchItem {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    vote_average: Option<f64>,
    #[serde(default)]
    vote_count: Option<u64>,
    #[serde(default)]
    popularity: Option<f64>,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.and_then(|text| {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn year_from_date(value: Option<&str>) -> Option<u16> {
    let text = value?.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 4 {
        return None;
    }
    let year: u16 = std::str::from_utf8(&bytes[..4]).ok()?.parse().ok()?;
    (1000..=9999).contains(&year).then_some(year)
}

fn rating_value(average: Option<f64>, vote_count: Option<u64>) -> Option<f64> {
    let average = average?;
    if !average.is_finite() || average <= 0.0 || vote_count == Some(0) {
        return None;
    }
    Some(average)
}

fn normalize_search_item(
    item: RawSearchItem,
    forced_kind: Option<MatchKind>,
) -> Option<TmdbSearchResult> {
    let kind = forced_kind.or(match item.media_type.as_deref() {
        Some("movie") => Some(MatchKind::Movie),
        Some("tv") => Some(MatchKind::Show),
        _ => None,
    })?;
    let title = non_empty(item.title).or_else(|| non_empty(item.name));
    let title = title.unwrap_or_default();
    if item.id == 0 && title.is_empty() {
        return None;
    }
    let original_title = non_empty(item.original_title).or_else(|| non_empty(item.original_name));
    let year = match kind {
        MatchKind::Movie => year_from_date(item.release_date.as_deref()),
        MatchKind::Show => year_from_date(item.first_air_date.as_deref()),
        MatchKind::Unknown => year_from_date(item.release_date.as_deref())
            .or_else(|| year_from_date(item.first_air_date.as_deref())),
    };
    Some(TmdbSearchResult {
        id: item.id,
        kind,
        title,
        original_title,
        year,
        overview: non_empty(item.overview),
        poster_path: non_empty(item.poster_path),
        backdrop_path: non_empty(item.backdrop_path),
        vote_average: rating_value(item.vote_average, item.vote_count),
        popularity: item.popularity,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawFindResponse {
    #[serde(default)]
    movie_results: Vec<RawSearchItem>,
    #[serde(default)]
    tv_results: Vec<RawSearchItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbTranslationData {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbTranslation {
    #[serde(default)]
    pub iso_639_1: Option<String>,
    #[serde(default)]
    pub iso_3166_1: Option<String>,
    #[serde(default)]
    pub data: Option<TmdbTranslationData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbTranslations {
    #[serde(default)]
    pub translations: Vec<TmdbTranslation>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbAltTitle {
    #[serde(default)]
    pub iso_3166_1: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbAlternativeTitles {
    #[serde(default)]
    pub titles: Vec<TmdbAltTitle>,
    #[serde(default)]
    pub results: Vec<TmdbAltTitle>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbImage {
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub iso_639_1: Option<String>,
    #[serde(default)]
    pub iso_3166_1: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbImages {
    #[serde(default)]
    pub posters: Vec<TmdbImage>,
    #[serde(default)]
    pub backdrops: Vec<TmdbImage>,
    #[serde(default)]
    pub logos: Vec<TmdbImage>,
    #[serde(default)]
    pub stills: Vec<TmdbImage>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbExternalIds {
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tvdb_id: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbGenre {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbCast {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub character: Option<String>,
    #[serde(default)]
    pub order: Option<i64>,
    #[serde(default)]
    pub profile_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbCrew {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub job: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbCredits {
    #[serde(default)]
    pub cast: Vec<TmdbCast>,
    #[serde(default)]
    pub crew: Vec<TmdbCrew>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbAggregateRole {
    #[serde(default)]
    pub character: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbAggregateCast {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub roles: Vec<TmdbAggregateRole>,
    #[serde(default)]
    pub order: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbAggregateJob {
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub episode_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbAggregateCrew {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub jobs: Vec<TmdbAggregateJob>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbAggregateCredits {
    #[serde(default)]
    pub cast: Vec<TmdbAggregateCast>,
    #[serde(default)]
    pub crew: Vec<TmdbAggregateCrew>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbCreator {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TmdbSeasonSummary {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub episode_count: Option<u32>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub season_number: u32,
}

/// Raw movie details with appended credits, images, external ids and titles.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbMovieDetails {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub runtime: Option<u32>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u64>,
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub popularity: Option<f64>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub genres: Vec<TmdbGenre>,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub credits: Option<TmdbCredits>,
    #[serde(default)]
    pub images: Option<TmdbImages>,
    #[serde(default)]
    pub external_ids: Option<TmdbExternalIds>,
    #[serde(default)]
    pub translations: Option<TmdbTranslations>,
    #[serde(default)]
    pub alternative_titles: Option<TmdbAlternativeTitles>,
}

/// Raw TV show details with aggregate credits and appended data.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbTvDetails {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub last_air_date: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u64>,
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub popularity: Option<f64>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub genres: Vec<TmdbGenre>,
    #[serde(default)]
    pub seasons: Vec<TmdbSeasonSummary>,
    #[serde(default)]
    pub created_by: Vec<TmdbCreator>,
    #[serde(default)]
    pub aggregate_credits: Option<TmdbAggregateCredits>,
    #[serde(default)]
    pub images: Option<TmdbImages>,
    #[serde(default)]
    pub external_ids: Option<TmdbExternalIds>,
    #[serde(default)]
    pub translations: Option<TmdbTranslations>,
    #[serde(default)]
    pub alternative_titles: Option<TmdbAlternativeTitles>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbEpisode {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub episode_number: u32,
    #[serde(default)]
    pub season_number: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub runtime: Option<u32>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u64>,
    #[serde(default)]
    pub still_path: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub crew: Vec<TmdbCrew>,
    #[serde(default)]
    pub guest_stars: Vec<TmdbCast>,
}

/// Raw season details including episodes.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TmdbSeasonDetails {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub season_number: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub episodes: Vec<TmdbEpisode>,
    #[serde(default)]
    pub images: Option<TmdbImages>,
}

/// Season scrape plus its episodes.
#[derive(Debug, Clone, PartialEq)]
pub struct SeasonScrapeBundle {
    pub season: SeasonScrape,
    pub episodes: Vec<EpisodeScrape>,
}

/// One season summary used by the library pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySeasonSummary {
    pub season_number: u32,
    pub episode_count: u32,
    pub air_date: Option<String>,
}

/// Show metadata and season summaries fetched in one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryShow {
    pub scrape: ShowScrape,
    pub seasons: Vec<LibrarySeasonSummary>,
}

/// One episode with its air date and scrape metadata.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryEpisodeData {
    pub episode_number: u32,
    pub air_date: Option<String>,
    pub scrape: EpisodeScrape,
}

/// Season metadata and episodes fetched in one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibrarySeason {
    pub season: SeasonScrape,
    pub episodes: Vec<LibraryEpisodeData>,
}

#[derive(Debug, Clone)]
enum AttemptOutcome<T> {
    Ok(T),
    RateLimited(Option<Duration>),
    Retry(TmdbError),
    Fatal(TmdbError),
}

impl TmdbClient {
    /// Creates a client, validating that a credential is present.
    pub fn new(config: TmdbConfig) -> Result<Self, TmdbError> {
        let credential = parse_credential(&config.credential)?;
        let http = reqwest::Client::builder()
            .user_agent(format!("Velox/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| TmdbError::Offline)?;
        Ok(Self {
            config,
            credential,
            http,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_REQUESTS)),
            retry_base: Duration::from_millis(100),
            request_count: Arc::new(AtomicU64::new(0)),
            response_cache: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Returns the active configuration with credential redacted by `Debug`.
    pub fn config(&self) -> &TmdbConfig {
        &self.config
    }

    /// Adjusts the base retry delay (mainly useful for tests).
    pub fn with_retry_base(mut self, delay: Duration) -> Self {
        self.retry_base = delay;
        self
    }

    /// Number of HTTP requests attempted by this client (including retries
    /// and clones sharing the same counter).
    pub fn request_count(&self) -> u64 {
        self.request_count.load(Ordering::Relaxed)
    }

    fn build_url(&self, path: &str) -> Result<reqwest::Url, TmdbError> {
        let base = self.config.api_base.trim_end_matches('/');
        let full = format!("{base}{path}");
        reqwest::Url::parse(&full).map_err(|_| TmdbError::Decode)
    }

    fn language_list(&self) -> Vec<String> {
        let mut languages = Vec::new();
        let push = |list: &mut Vec<String>, value: &str| {
            let trimmed = value.trim();
            if !trimmed.is_empty() && !list.iter().any(|item: &String| item == trimmed) {
                list.push(trimmed.to_string());
            }
        };
        push(&mut languages, &self.config.language);
        for language in &self.config.fallback_languages {
            push(&mut languages, language);
        }
        if languages.is_empty() {
            languages.push("en-US".to_string());
        }
        languages
    }

    fn image_languages(&self) -> String {
        let mut codes: Vec<String> = Vec::new();
        for language in self.language_list() {
            let primary = language
                .split(['-', '_'])
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if !primary.is_empty() && !codes.contains(&primary) {
                codes.push(primary);
            }
        }
        if !codes.iter().any(|code| code == "null") {
            codes.push("null".to_string());
        }
        codes.join(",")
    }

    async fn request_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, TmdbError> {
        if Self::cacheable_path(path) {
            let cache_key = Self::cache_key(path, query);
            if let Ok(guard) = self.response_cache.lock() {
                if let Some(bytes) = guard.get(&cache_key) {
                    if let Ok(value) = serde_json::from_slice::<T>(bytes) {
                        return Ok(value);
                    }
                }
            }
        }
        let mut retries = 0usize;
        let mut rate_retries = 0usize;
        loop {
            let permit = self
                .semaphore
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| TmdbError::Offline)?;
            let outcome = self.attempt_json::<T>(path, query).await;
            drop(permit);
            match outcome {
                AttemptOutcome::Ok(value) => return Ok(value),
                AttemptOutcome::Fatal(error) => return Err(error),
                AttemptOutcome::Retry(error) => {
                    if retries >= MAX_RETRIES {
                        return Err(error);
                    }
                    let delay = self.retry_base.saturating_mul(1u32 << retries.min(8));
                    retries += 1;
                    tokio::time::sleep(delay).await;
                }
                AttemptOutcome::RateLimited(delay) => {
                    if rate_retries >= MAX_RETRIES {
                        return Err(TmdbError::RateLimited);
                    }
                    rate_retries += 1;
                    let wait = delay.unwrap_or(Duration::from_secs(1));
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    async fn attempt_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> AttemptOutcome<T> {
        let mut url = match self.build_url(path) {
            Ok(url) => url,
            Err(error) => return AttemptOutcome::Fatal(error),
        };
        {
            let mut pairs = url.query_pairs_mut();
            for (key, value) in query {
                pairs.append_pair(key, value);
            }
            if let Credential::ApiKey(key) = &self.credential {
                pairs.append_pair("api_key", key);
            }
        }
        let mut request = self.http.get(url).header("Accept", "application/json");
        if let Credential::Bearer(token) = &self.credential {
            request = request.header("Authorization", format!("Bearer {token}"));
        }
        self.request_count.fetch_add(1, Ordering::Relaxed);
        let response = match request.send().await {
            Ok(response) => response,
            Err(_) => return AttemptOutcome::Retry(TmdbError::Offline),
        };
        let status = response.status().as_u16();
        match status {
            200..=299 => {}
            401 | 403 => return AttemptOutcome::Fatal(TmdbError::Unauthorized),
            404 => return AttemptOutcome::Fatal(TmdbError::NotFound),
            429 => {
                let retry_after = response
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(parse_retry_after);
                return match retry_after {
                    Some(RetryAfter::TooLong) => AttemptOutcome::Fatal(TmdbError::RateLimited),
                    Some(RetryAfter::Wait(delay)) => AttemptOutcome::RateLimited(Some(delay)),
                    None => AttemptOutcome::RateLimited(None),
                };
            }
            500..=599 => return AttemptOutcome::Retry(TmdbError::Server),
            other => return AttemptOutcome::Fatal(TmdbError::UnexpectedStatus(other)),
        }
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(_) => return AttemptOutcome::Retry(TmdbError::Offline),
        };
        match serde_json::from_slice::<T>(&bytes) {
            Ok(value) => {
                if Self::cacheable_path(path) {
                    if let Ok(mut guard) = self.response_cache.lock() {
                        guard.insert(Self::cache_key(path, query), bytes.to_vec());
                    }
                }
                AttemptOutcome::Ok(value)
            }
            Err(_) => AttemptOutcome::Fatal(TmdbError::Decode),
        }
    }

    fn search_query(&self, query: &str) -> Vec<(&'static str, String)> {
        vec![
            ("query", query.to_string()),
            ("language", self.config.language.clone()),
            ("include_adult", "false".to_string()),
        ]
    }

    /// Searches movies by title, optionally constrained to a release year.
    pub async fn search_movie(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        let mut params = self.search_query(query);
        if let Some(year) = year {
            params.push(("year", year.to_string()));
        }
        if let Some(region) = self
            .config
            .region
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            params.push(("region", region.to_string()));
        }
        let raw: RawSearchResponse = self.request_json("/search/movie", &params).await?;
        Ok(raw
            .results
            .into_iter()
            .filter_map(|item| normalize_search_item(item, Some(MatchKind::Movie)))
            .collect())
    }

    /// Searches TV shows by title, optionally constrained to a first air year.
    pub async fn search_tv(
        &self,
        query: &str,
        first_air_year: Option<u16>,
    ) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        let mut params = self.search_query(query);
        if let Some(year) = first_air_year {
            params.push(("first_air_date_year", year.to_string()));
        }
        let raw: RawSearchResponse = self.request_json("/search/tv", &params).await?;
        Ok(raw
            .results
            .into_iter()
            .filter_map(|item| normalize_search_item(item, Some(MatchKind::Show)))
            .collect())
    }

    /// Searches movies and TV shows together, ignoring people results.
    pub async fn search_multi(&self, query: &str) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        let params = self.search_query(query);
        let raw: RawSearchResponse = self.request_json("/search/multi", &params).await?;
        Ok(raw
            .results
            .into_iter()
            .filter_map(|item| normalize_search_item(item, None))
            .collect())
    }

    /// Looks up an external id using TMDB's `/find` endpoint.
    async fn fetch_find(
        &self,
        external_id: &str,
        external_source: &str,
    ) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        let encoded = encode_path_segment(external_id.trim());
        let path = format!("/find/{encoded}");
        let params = vec![
            ("external_source", external_source.to_string()),
            ("language", self.config.language.clone()),
        ];
        let raw: RawFindResponse = self.request_json(&path, &params).await?;
        let mut out = Vec::new();
        for item in raw.movie_results {
            if let Some(result) = normalize_search_item(item, Some(MatchKind::Movie)) {
                out.push(result);
            }
        }
        for item in raw.tv_results {
            if let Some(result) = normalize_search_item(item, Some(MatchKind::Show)) {
                out.push(result);
            }
        }
        Ok(out)
    }

    pub async fn find_by_imdb(&self, imdb_id: &str) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        self.fetch_find(imdb_id, "imdb_id").await
    }

    pub async fn find_by_tvdb(&self, tvdb_id: u64) -> Result<Vec<TmdbSearchResult>, TmdbError> {
        self.fetch_find(&tvdb_id.to_string(), "tvdb_id").await
    }

    fn details_query(&self, append: &str) -> Vec<(&'static str, String)> {
        vec![
            ("language", self.config.language.clone()),
            ("append_to_response", append.to_string()),
            ("include_image_language", self.image_languages()),
        ]
    }

    /// Fetches full movie details with credits, images, external ids and titles.
    pub async fn movie_details(&self, id: u64) -> Result<TmdbMovieDetails, TmdbError> {
        let path = format!("/movie/{id}");
        let params =
            self.details_query("credits,images,external_ids,translations,alternative_titles");
        self.request_json(&path, &params).await
    }

    /// Fetches full show details. Seasons are summaries only; fetch individual
    /// seasons on demand with [`Self::season_details`].
    pub async fn tv_details(&self, id: u64) -> Result<TmdbTvDetails, TmdbError> {
        let path = format!("/tv/{id}");
        let params = self
            .details_query("aggregate_credits,images,external_ids,translations,alternative_titles");
        self.request_json(&path, &params).await
    }

    /// Fetches one season and its episodes on demand.
    pub async fn season_details(
        &self,
        tv_id: u64,
        season_number: u32,
    ) -> Result<TmdbSeasonDetails, TmdbError> {
        let path = format!("/tv/{tv_id}/season/{season_number}");
        let params = vec![
            ("language", self.config.language.clone()),
            ("append_to_response", "images".to_string()),
            ("include_image_language", self.image_languages()),
        ];
        self.request_json(&path, &params).await
    }

    /// Lightweight details request used by matching for aliases and runtime.
    async fn match_details(&self, kind: MatchKind, id: u64) -> Result<SourceDetails, TmdbError> {
        let append = match kind {
            MatchKind::Movie | MatchKind::Unknown => "translations,alternative_titles",
            MatchKind::Show => "translations,alternative_titles",
        };
        let path = match kind {
            MatchKind::Show => format!("/tv/{id}"),
            _ => format!("/movie/{id}"),
        };
        let params = vec![
            ("language", self.config.language.clone()),
            ("append_to_response", append.to_string()),
        ];
        match kind {
            MatchKind::Show => {
                let details: TmdbTvDetails = self.request_json(&path, &params).await?;
                let mut aliases = collect_translation_titles(
                    details.translations.as_ref(),
                    details.alternative_titles.as_ref(),
                );
                aliases.extend(non_empty(details.original_name.clone()));
                aliases.extend(non_empty(details.name.clone()));
                Ok(SourceDetails {
                    aliases: dedup_nonempty(aliases),
                    runtime_ms: None,
                    last_air_year: year_from_date(details.last_air_date.as_deref()),
                    seasons: details
                        .seasons
                        .iter()
                        .filter_map(|season| {
                            season
                                .episode_count
                                .map(|count| (season.season_number, count))
                        })
                        .collect(),
                })
            }
            _ => {
                let details: TmdbMovieDetails = self.request_json(&path, &params).await?;
                let mut aliases = collect_translation_titles(
                    details.translations.as_ref(),
                    details.alternative_titles.as_ref(),
                );
                aliases.extend(non_empty(details.original_title.clone()));
                aliases.extend(non_empty(details.title.clone()));
                Ok(SourceDetails {
                    aliases: dedup_nonempty(aliases),
                    runtime_ms: details
                        .runtime
                        .filter(|minutes| *minutes > 0)
                        .map(|minutes| minutes as u64 * 60_000),
                    last_air_year: None,
                    seasons: Vec::new(),
                })
            }
        }
    }

    /// Fetches full matching details with the same requests used by
    /// [`Self::scrape_movie`] / [`Self::scrape_show`], so the pipeline can
    /// reuse the cached response without a second HTTP call.
    pub async fn library_details(
        &self,
        kind: MatchKind,
        id: u64,
    ) -> Result<crate::matching::SourceDetails, TmdbError> {
        match kind {
            MatchKind::Show => {
                let details = self.tv_details(id).await?;
                let mut aliases = collect_translation_titles(
                    details.translations.as_ref(),
                    details.alternative_titles.as_ref(),
                );
                aliases.extend(non_empty(details.original_name.clone()));
                aliases.extend(non_empty(details.name.clone()));
                Ok(crate::matching::SourceDetails {
                    aliases: dedup_nonempty(aliases),
                    runtime_ms: None,
                    last_air_year: year_from_date(details.last_air_date.as_deref()),
                    seasons: details
                        .seasons
                        .iter()
                        .filter_map(|season| {
                            season
                                .episode_count
                                .map(|count| (season.season_number, count))
                        })
                        .collect(),
                })
            }
            _ => {
                let details = self.movie_details(id).await?;
                let mut aliases = collect_translation_titles(
                    details.translations.as_ref(),
                    details.alternative_titles.as_ref(),
                );
                aliases.extend(non_empty(details.original_title.clone()));
                aliases.extend(non_empty(details.title.clone()));
                Ok(crate::matching::SourceDetails {
                    aliases: dedup_nonempty(aliases),
                    runtime_ms: details
                        .runtime
                        .filter(|minutes| *minutes > 0)
                        .map(|minutes| minutes as u64 * 60_000),
                    last_air_year: None,
                    seasons: Vec::new(),
                })
            }
        }
    }

    fn cacheable_path(path: &str) -> bool {
        let path = path.strip_prefix("/3").unwrap_or(path);
        let Some(rest) = path
            .strip_prefix("/movie/")
            .or_else(|| path.strip_prefix("/tv/"))
        else {
            return false;
        };
        !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_digit())
    }

    fn cache_key(path: &str, query: &[(&str, String)]) -> String {
        let mut key = String::from(path);
        key.push('?');
        for (name, value) in query {
            key.push_str(name);
            key.push('=');
            key.push_str(value);
            key.push('&');
        }
        key
    }

    /// Fetches show metadata together with season summaries in one request.
    pub async fn library_show(&self, id: u64) -> Result<LibraryShow, TmdbError> {
        let details = self.tv_details(id).await?;
        let scrape = self.convert_show(&details);
        let seasons = details
            .seasons
            .iter()
            .map(|season| LibrarySeasonSummary {
                season_number: season.season_number,
                episode_count: season.episode_count.unwrap_or(0),
                air_date: non_empty(season.air_date.clone()),
            })
            .collect();
        Ok(LibraryShow { scrape, seasons })
    }

    /// Fetches one season with episode air dates and scrape metadata in one
    /// request.
    pub async fn library_season(
        &self,
        tv_id: u64,
        season_number: u32,
    ) -> Result<LibrarySeason, TmdbError> {
        let details = self.season_details(tv_id, season_number).await?;
        let dates: HashMap<u32, String> = details
            .episodes
            .iter()
            .filter_map(|episode| {
                non_empty(episode.air_date.clone())
                    .map(|air_date| (episode.episode_number, air_date))
            })
            .collect();
        let bundle = self.convert_season(&details);
        let episodes = bundle
            .episodes
            .into_iter()
            .map(|scrape| LibraryEpisodeData {
                episode_number: scrape.episode_number,
                air_date: dates.get(&scrape.episode_number).cloned(),
                scrape,
            })
            .collect();
        Ok(LibrarySeason {
            season: bundle.season,
            episodes,
        })
    }

    /// Scrapes a movie into the library `MovieScrape` structure.
    pub async fn scrape_movie(&self, id: u64) -> Result<MovieScrape, TmdbError> {
        let details = self.movie_details(id).await?;
        Ok(self.convert_movie(&details))
    }

    /// Scrapes a show into the library `ShowScrape` structure.
    pub async fn scrape_show(&self, id: u64) -> Result<ShowScrape, TmdbError> {
        let details = self.tv_details(id).await?;
        Ok(self.convert_show(&details))
    }

    /// Scrapes one season and its episodes.
    pub async fn scrape_season(
        &self,
        tv_id: u64,
        season_number: u32,
    ) -> Result<SeasonScrapeBundle, TmdbError> {
        let details = self.season_details(tv_id, season_number).await?;
        Ok(self.convert_season(&details))
    }

    /// Scrapes a single episode by looking up its season on demand.
    pub async fn scrape_episode(
        &self,
        tv_id: u64,
        season_number: u32,
        episode_number: u32,
    ) -> Result<EpisodeScrape, TmdbError> {
        let details = self.season_details(tv_id, season_number).await?;
        let bundle = self.convert_season(&details);
        bundle
            .episodes
            .into_iter()
            .find(|episode| episode.episode_number == episode_number)
            .ok_or(TmdbError::NotFound)
    }

    /// Matches a query using this client as the data source.
    pub async fn match_media(&self, query: &MatchQuery) -> Result<MatchDecision, TmdbError> {
        crate::matching::match_media(self, query).await
    }

    fn resolve_localized(
        &self,
        primary_title: Option<String>,
        original_title: Option<String>,
        primary_overview: Option<String>,
        translations: Option<&TmdbTranslations>,
        alternative: Option<&TmdbAlternativeTitles>,
        original_language: Option<&str>,
    ) -> (String, Option<String>, Option<String>) {
        let mut title = non_empty(primary_title).unwrap_or_default();
        let original = non_empty(original_title);
        let mut overview = non_empty(primary_overview);
        let entries = translations
            .map(|value| value.translations.as_slice())
            .unwrap_or(&[]);

        if overview.is_none() {
            let (primary_lang, primary_region) = split_language_tag(&self.config.language);
            if !primary_lang.is_empty() {
                for entry in entries {
                    if entry
                        .iso_639_1
                        .as_deref()
                        .is_some_and(|lang| lang.eq_ignore_ascii_case(&primary_lang))
                    {
                        let entry_region = entry
                            .iso_3166_1
                            .as_deref()
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(|value| value.to_ascii_uppercase());
                        let same_region = match (&primary_region, &entry_region) {
                            (Some(left), Some(right)) => left == right,
                            (None, None) => true,
                            _ => false,
                        };
                        if same_region {
                            continue;
                        }
                        if let Some(text) = entry
                            .data
                            .as_ref()
                            .and_then(|data| non_empty(data.overview.clone()))
                        {
                            overview = Some(text);
                            break;
                        }
                    }
                }
            }
            if overview.is_none() {
                for language in &self.config.fallback_languages {
                    if let Some(data) = find_translation_data(entries, language) {
                        if let Some(text) = non_empty(data.overview.clone()) {
                            overview = Some(text);
                            break;
                        }
                    }
                }
            }
            if overview.is_none() {
                if let Some(original_language) = original_language {
                    let (original_code, _) = split_language_tag(original_language);
                    if !original_code.is_empty() {
                        for entry in entries {
                            if entry
                                .iso_639_1
                                .as_deref()
                                .is_some_and(|lang| lang.eq_ignore_ascii_case(&original_code))
                            {
                                if let Some(text) = entry
                                    .data
                                    .as_ref()
                                    .and_then(|data| non_empty(data.overview.clone()))
                                {
                                    overview = Some(text);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        let asks_chinese = self.config.language.to_ascii_lowercase().starts_with("zh");
        let has_cjk = |text: &str| {
            text.chars()
                .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        };
        let original_is_chinese = original_language.is_some_and(|language| {
            let (code, _) = split_language_tag(language);
            code == "zh" || code == "cn"
        });
        let foreign_copy = title.is_empty()
            || original
                .as_deref()
                .is_some_and(|original| title.trim() == original.trim())
            || !has_cjk(&title);

        if asks_chinese && foreign_copy && !original_is_chinese {
            let mut preferred = Vec::new();
            preferred.push(self.config.language.clone());
            preferred.extend(self.config.fallback_languages.iter().cloned());
            preferred.extend([
                "zh-CN".to_string(),
                "zh-TW".to_string(),
                "zh-HK".to_string(),
                "zh".to_string(),
            ]);
            let mut found = None;
            for language in &preferred {
                if !language.to_ascii_lowercase().starts_with("zh") {
                    continue;
                }
                if let Some(data) = find_translation_data(entries, language) {
                    let candidate =
                        non_empty(data.title.clone()).or_else(|| non_empty(data.name.clone()));
                    if let Some(candidate) = candidate {
                        if has_cjk(&candidate) {
                            found = Some(candidate);
                            break;
                        }
                    }
                }
            }
            if found.is_none() {
                if let Some(alt) = alternative {
                    for entry in alt.titles.iter().chain(alt.results.iter()) {
                        let Some(candidate) = non_empty(entry.title.clone()) else {
                            continue;
                        };
                        let region = entry
                            .iso_3166_1
                            .as_deref()
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        if has_cjk(&candidate)
                            && (region == "CN"
                                || region == "TW"
                                || region == "HK"
                                || region.is_empty())
                        {
                            found = Some(candidate);
                            break;
                        }
                    }
                }
            }
            if let Some(candidate) = found {
                title = candidate;
            }
        } else if title.is_empty() {
            for language in self.language_list() {
                if let Some(data) = find_translation_data(entries, &language) {
                    if let Some(candidate) =
                        non_empty(data.title.clone()).or_else(|| non_empty(data.name.clone()))
                    {
                        title = candidate;
                        break;
                    }
                }
            }
            if title.is_empty() && original_is_chinese {
                if let Some(original) = original.clone() {
                    title = original;
                }
            }
        }

        (title, original, overview)
    }

    fn convert_movie(&self, details: &TmdbMovieDetails) -> MovieScrape {
        let (title, original_title, overview) = self.resolve_localized(
            details.title.clone(),
            details.original_title.clone(),
            details.overview.clone(),
            details.translations.as_ref(),
            details.alternative_titles.as_ref(),
            details.original_language.as_deref(),
        );
        let imdb_id = non_empty(
            details
                .external_ids
                .as_ref()
                .and_then(|ids| ids.imdb_id.clone())
                .or_else(|| details.imdb_id.clone()),
        );
        let people = convert_movie_people(details.credits.as_ref());
        let images = convert_images(
            details.images.as_ref(),
            &self.config,
            details.poster_path.as_deref(),
            details.backdrop_path.as_deref(),
        );
        MovieScrape {
            title,
            original_title,
            sort_title: None,
            year: year_from_date(details.release_date.as_deref()),
            overview,
            runtime_ms: details
                .runtime
                .filter(|minutes| *minutes > 0)
                .map(|minutes| minutes as u64 * 60_000),
            rating: rating_value(details.vote_average, details.vote_count),
            genres: extract_genres(&details.genres),
            tmdb_id: Some(details.id),
            imdb_id,
            people,
            images,
        }
    }

    fn convert_show(&self, details: &TmdbTvDetails) -> ShowScrape {
        let (title, original_title, overview) = self.resolve_localized(
            details.name.clone(),
            details.original_name.clone(),
            details.overview.clone(),
            details.translations.as_ref(),
            details.alternative_titles.as_ref(),
            details.original_language.as_deref(),
        );
        let imdb_id = non_empty(
            details
                .external_ids
                .as_ref()
                .and_then(|ids| ids.imdb_id.clone()),
        );
        let people = convert_show_people(details.aggregate_credits.as_ref(), &details.created_by);
        let images = convert_images(
            details.images.as_ref(),
            &self.config,
            details.poster_path.as_deref(),
            details.backdrop_path.as_deref(),
        );
        ShowScrape {
            title,
            original_title,
            sort_title: None,
            year: year_from_date(details.first_air_date.as_deref()),
            overview,
            rating: rating_value(details.vote_average, details.vote_count),
            genres: extract_genres(&details.genres),
            tmdb_id: Some(details.id),
            imdb_id,
            people,
            images,
        }
    }

    fn convert_season(&self, details: &TmdbSeasonDetails) -> SeasonScrapeBundle {
        let mut images = images_from_tmdb_images(details.images.as_ref(), &self.config);
        if images.is_empty() {
            if let Some(path) = non_empty(details.poster_path.clone()) {
                images.push(ImageInput {
                    kind: ImageKind::Poster,
                    remote_url: Some(self.config.image_url(ImageKind::Poster, &path)),
                    local_path: None,
                    width: None,
                    height: None,
                    size_bytes: 0,
                    last_used_at_epoch_sec: None,
                });
            }
        }
        let season = SeasonScrape {
            season_number: details.season_number,
            title: non_empty(details.name.clone()),
            overview: non_empty(details.overview.clone()),
            images,
        };
        let episodes = details
            .episodes
            .iter()
            .map(|episode| {
                let mut images = Vec::new();
                if let Some(still) = non_empty(episode.still_path.clone()) {
                    images.push(ImageInput {
                        kind: ImageKind::Still,
                        remote_url: Some(self.config.image_url(ImageKind::Still, &still)),
                        local_path: None,
                        width: None,
                        height: None,
                        size_bytes: 0,
                        last_used_at_epoch_sec: None,
                    });
                }
                let raw_title = non_empty(episode.name.clone()).unwrap_or_default();
                let title = if is_placeholder_episode_title(&raw_title, episode.episode_number) {
                    String::new()
                } else {
                    raw_title
                };
                EpisodeScrape {
                    episode_number: episode.episode_number,
                    title,
                    original_title: None,
                    overview: non_empty(episode.overview.clone()),
                    runtime_ms: episode
                        .runtime
                        .filter(|minutes| *minutes > 0)
                        .map(|minutes| minutes as u64 * 60_000),
                    rating: rating_value(episode.vote_average, episode.vote_count),
                    tmdb_id: Some(episode.id),
                    people: convert_episode_people(&episode.guest_stars, &episode.crew),
                    images,
                }
            })
            .collect();
        SeasonScrapeBundle { season, episodes }
    }
}

enum RetryAfter {
    Wait(Duration),
    TooLong,
}

fn parse_retry_after(value: &str) -> Option<RetryAfter> {
    let trimmed = value.trim();
    if let Ok(seconds) = trimmed.parse::<f64>() {
        if seconds.is_nan() || seconds < 0.0 {
            return None;
        }
        if !seconds.is_finite() || seconds > 30.0 {
            return Some(RetryAfter::TooLong);
        }
        return Some(RetryAfter::Wait(Duration::from_secs_f64(seconds)));
    }
    if trimmed.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        && trimmed.chars().all(|ch| ch.is_ascii_digit())
    {
        return Some(RetryAfter::TooLong);
    }
    parse_http_date_duration(trimmed).map(|duration| {
        if duration > Duration::from_secs(30) {
            RetryAfter::TooLong
        } else {
            RetryAfter::Wait(duration)
        }
    })
}
fn parse_http_date_duration(value: &str) -> Option<Duration> {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    let time_index = tokens.iter().position(|token| token.contains(':'))?;
    if time_index < 3 {
        return None;
    }
    let day: u32 = tokens[time_index - 3].parse().ok()?;
    let month = match tokens[time_index - 2].to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let year: i64 = tokens[time_index - 1].parse().ok()?;
    let mut time_parts = tokens[time_index].split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let epoch_seconds = days_from_civil(year, month, day)
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let wait = (epoch_seconds - now).max(0) as u64;
    Some(Duration::from_secs(wait))
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn encode_path_segment(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn language_matches(entry: &TmdbTranslation, requested: &str) -> bool {
    let Some(iso) = entry.iso_639_1.as_deref() else {
        return false;
    };
    let mut parts = requested.trim().split(['-', '_']);
    let lang = parts.next().unwrap_or("").to_ascii_lowercase();
    let country = parts.next().map(|value| value.to_ascii_uppercase());
    if iso.to_ascii_lowercase() != lang {
        return false;
    }
    match (country, entry.iso_3166_1.as_deref()) {
        (Some(wanted), Some(actual)) => actual.to_ascii_uppercase() == wanted,
        (Some(_), None) => false,
        (None, _) => true,
    }
}

fn find_translation_data<'a>(
    entries: &'a [TmdbTranslation],
    language: &str,
) -> Option<&'a TmdbTranslationData> {
    entries
        .iter()
        .find(|entry| language_matches(entry, language))
        .and_then(|entry| entry.data.as_ref())
        .or_else(|| {
            let lang = language
                .split(['-', '_'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            entries
                .iter()
                .find(|entry| {
                    entry
                        .iso_639_1
                        .as_deref()
                        .is_some_and(|iso| iso.to_ascii_lowercase() == lang)
                })
                .and_then(|entry| entry.data.as_ref())
        })
}

fn collect_translation_titles(
    translations: Option<&TmdbTranslations>,
    alternative: Option<&TmdbAlternativeTitles>,
) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(translations) = translations {
        for entry in &translations.translations {
            if let Some(data) = &entry.data {
                if let Some(title) = non_empty(data.title.clone()) {
                    out.push(title);
                }
                if let Some(title) = non_empty(data.name.clone()) {
                    out.push(title);
                }
            }
        }
    }
    if let Some(alt) = alternative {
        for entry in alt.titles.iter().chain(alt.results.iter()) {
            if let Some(title) = non_empty(entry.title.clone()) {
                out.push(title);
            }
        }
    }
    out
}

fn dedup_nonempty(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn extract_genres(genres: &[TmdbGenre]) -> Vec<String> {
    let values: Vec<String> = genres
        .iter()
        .filter_map(|genre| non_empty(genre.name.clone()))
        .collect();
    dedup_nonempty(values)
}

fn split_language_tag(tag: &str) -> (String, Option<String>) {
    let mut parts = tag.trim().split(['-', '_']);
    let language = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let region = parts
        .next()
        .map(|value| value.trim().to_ascii_uppercase())
        .filter(|value| !value.is_empty());
    (language, region)
}

fn is_placeholder_episode_title(title: &str, episode_number: u32) -> bool {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let compact: String = lower.chars().filter(|ch| !ch.is_whitespace()).collect();
    let chinese = compact
        .strip_prefix("第")
        .and_then(|rest| rest.strip_suffix("集"))
        .and_then(|digits| digits.parse::<u32>().ok())
        == Some(episode_number);
    let english = lower
        .strip_prefix("episode")
        .map(str::trim)
        .map(|rest| rest.strip_prefix('#').unwrap_or(rest).trim())
        .and_then(|number| number.parse::<u32>().ok())
        == Some(episode_number);
    chinese || english
}

fn image_language_tier(image: &TmdbImage, kind: ImageKind, config: &TmdbConfig) -> u16 {
    let language = image
        .iso_639_1
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let no_text =
        language.is_empty() || language == "null" || language == "und" || language == "zxx";
    let image_region = image
        .iso_3166_1
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_uppercase());
    let (preferred_lang, preferred_region) = split_language_tag(&config.language);
    let preferred_match = !no_text && language == preferred_lang;
    let preferred_region_match = preferred_match
        && match (&preferred_region, &image_region) {
            (Some(wanted), Some(actual)) => wanted == actual,
            (None, _) => true,
            _ => false,
        };
    let fallback_index = config.fallback_languages.iter().position(|fallback| {
        let (fallback_lang, fallback_region) = split_language_tag(fallback);
        !no_text
            && language == fallback_lang
            && match (&fallback_region, &image_region) {
                (Some(wanted), Some(actual)) => wanted == actual,
                (None, _) => true,
                _ => false,
            }
    });
    let fallback_other_index = config.fallback_languages.iter().position(|fallback| {
        let (fallback_lang, _) = split_language_tag(fallback);
        !no_text && language == fallback_lang
    });
    match kind {
        ImageKind::Poster => {
            if preferred_region_match {
                0
            } else if preferred_match {
                1
            } else if no_text {
                2
            } else if let Some(index) = fallback_index.or(fallback_other_index) {
                3 + index as u16 * 2
            } else {
                200
            }
        }
        ImageKind::Logo => {
            if preferred_region_match {
                0
            } else if preferred_match {
                1
            } else if let Some(index) = fallback_index.or(fallback_other_index) {
                2 + index as u16 * 2
            } else if no_text {
                100
            } else {
                200
            }
        }
        ImageKind::Backdrop => {
            if no_text {
                0
            } else if preferred_region_match {
                1
            } else if preferred_match {
                2
            } else if let Some(index) = fallback_index.or(fallback_other_index) {
                3 + index as u16 * 2
            } else {
                200
            }
        }
        _ => {
            if preferred_region_match {
                0
            } else if preferred_match {
                1
            } else if no_text {
                2
            } else if let Some(index) = fallback_index.or(fallback_other_index) {
                3 + index as u16 * 2
            } else {
                200
            }
        }
    }
}

fn normalize_logo_path(path: &str, kind: ImageKind) -> String {
    let trimmed = path.trim();
    if kind == ImageKind::Logo && trimmed.to_ascii_lowercase().ends_with(".svg") {
        format!("{}.png", &trimmed[..trimmed.len() - 4])
    } else {
        trimmed.to_string()
    }
}

fn select_image_paths(entries: &[TmdbImage], kind: ImageKind, config: &TmdbConfig) -> Vec<String> {
    let mut filtered: Vec<(TmdbImage, String)> = entries
        .iter()
        .filter_map(|image| {
            let path = image.file_path.as_deref()?.trim();
            if path.is_empty() {
                return None;
            }
            Some((image.clone(), normalize_logo_path(path, kind)))
        })
        .collect();
    filtered.sort_by(|(a, path_a), (b, path_b)| {
        image_language_tier(a, kind, config)
            .cmp(&image_language_tier(b, kind, config))
            .then_with(|| {
                let vote_a = a.vote_average.unwrap_or(0.0);
                let vote_b = b.vote_average.unwrap_or(0.0);
                vote_b
                    .partial_cmp(&vote_a)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| b.vote_count.unwrap_or(0).cmp(&a.vote_count.unwrap_or(0)))
            .then_with(|| path_a.cmp(path_b))
    });
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, path) in filtered {
        if seen.insert(path.clone()) {
            out.push(path);
            if out.len() == 3 {
                break;
            }
        }
    }
    out
}

fn image_input(kind: ImageKind, config: &TmdbConfig, path: &str) -> ImageInput {
    ImageInput {
        kind,
        remote_url: Some(config.image_url(kind, path)),
        local_path: None,
        width: None,
        height: None,
        size_bytes: 0,
        last_used_at_epoch_sec: None,
    }
}

fn images_from_tmdb_images(images: Option<&TmdbImages>, config: &TmdbConfig) -> Vec<ImageInput> {
    let Some(images) = images else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for path in select_image_paths(&images.posters, ImageKind::Poster, config) {
        out.push(image_input(ImageKind::Poster, config, &path));
    }
    for path in select_image_paths(&images.backdrops, ImageKind::Backdrop, config) {
        out.push(image_input(ImageKind::Backdrop, config, &path));
    }
    for path in select_image_paths(&images.logos, ImageKind::Logo, config) {
        out.push(image_input(ImageKind::Logo, config, &path));
    }
    out
}

fn convert_images(
    images: Option<&TmdbImages>,
    config: &TmdbConfig,
    fallback_poster: Option<&str>,
    fallback_backdrop: Option<&str>,
) -> Vec<ImageInput> {
    let mut out = images_from_tmdb_images(images, config);
    let has_kind = |out: &[ImageInput], kind: ImageKind| out.iter().any(|image| image.kind == kind);
    if !has_kind(&out, ImageKind::Poster) {
        if let Some(path) = fallback_poster
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            out.insert(0, image_input(ImageKind::Poster, config, path));
        }
    }
    if !has_kind(&out, ImageKind::Backdrop) {
        if let Some(path) = fallback_backdrop
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            let position = out
                .iter()
                .take_while(|image| image.kind == ImageKind::Poster)
                .count();
            out.insert(position, image_input(ImageKind::Backdrop, config, path));
        }
    }
    out
}

fn is_writer_job(job: &str) -> bool {
    matches!(
        job.trim().to_ascii_lowercase().as_str(),
        "writer" | "screenplay" | "story" | "teleplay" | "screenwriter"
    )
}

fn is_director_job(job: &str) -> bool {
    job.trim().eq_ignore_ascii_case("director")
}

fn credit_key(credit: &CreditInput) -> String {
    match credit.tmdb_id {
        Some(id) => format!("id:{id}"),
        None => format!("name:{}", credit.name.trim().to_lowercase()),
    }
}

fn push_unique_credit(
    credits: &mut Vec<CreditInput>,
    seen: &mut HashSet<String>,
    credit: CreditInput,
) {
    let name = credit.name.trim();
    if name.is_empty() {
        return;
    }
    let key = credit_key(&credit);
    if !seen.insert(key) {
        return;
    }
    credits.push(credit);
}

fn directory_credit(id: u64, name: &str, department: &str, order: i64) -> CreditInput {
    CreditInput {
        name: name.trim().to_string(),
        tmdb_id: (id != 0).then_some(id),
        role: "crew".to_string(),
        department: Some(department.to_string()),
        character: None,
        order,
    }
}

fn convert_movie_people(credits: Option<&TmdbCredits>) -> Vec<CreditInput> {
    let Some(credits) = credits else {
        return Vec::new();
    };
    let mut cast: Vec<&TmdbCast> = credits.cast.iter().collect();
    cast.sort_by_key(|person| person.order.unwrap_or(i64::MAX));
    let mut out = Vec::new();
    let mut cast_seen = HashSet::new();
    let mut crew_seen = HashSet::new();
    for person in cast.into_iter().take(20) {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let order = out.len() as i64;
        let credit = CreditInput {
            name,
            tmdb_id: (person.id != 0).then_some(person.id),
            role: "cast".to_string(),
            department: None,
            character: non_empty(person.character.clone()),
            order,
        };
        push_unique_credit(&mut out, &mut cast_seen, credit);
    }
    let mut order = out.len() as i64;
    for person in &credits.crew {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let Some(job) = person.job.as_deref() else {
            continue;
        };
        let department = if is_director_job(job) {
            "Directing"
        } else if is_writer_job(job) {
            "Writing"
        } else {
            continue;
        };
        let credit = directory_credit(person.id, &name, department, order);
        let before = out.len();
        push_unique_credit(&mut out, &mut crew_seen, credit);
        if out.len() > before {
            order += 1;
        }
    }
    out
}

struct ShowCrewContribution {
    id: u64,
    name: String,
    count: u32,
    index: usize,
}

fn convert_show_people(
    aggregate: Option<&TmdbAggregateCredits>,
    created_by: &[TmdbCreator],
) -> Vec<CreditInput> {
    let mut out = Vec::new();
    let mut crew_seen = HashSet::new();
    for creator in created_by {
        let Some(name) = non_empty(creator.name.clone()) else {
            continue;
        };
        let credit = directory_credit(creator.id, &name, "Creator", out.len() as i64);
        push_unique_credit(&mut out, &mut crew_seen, credit);
    }
    let Some(aggregate) = aggregate else {
        return out;
    };
    let mut cast: Vec<&TmdbAggregateCast> = aggregate.cast.iter().collect();
    cast.sort_by_key(|person| person.order.unwrap_or(i64::MAX));
    let mut cast_seen = HashSet::new();
    for person in cast.into_iter().take(20) {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let character = person
            .roles
            .iter()
            .find_map(|role| non_empty(role.character.clone()));
        let order = out.len() as i64;
        let credit = CreditInput {
            name,
            tmdb_id: (person.id != 0).then_some(person.id),
            role: "cast".to_string(),
            department: None,
            character,
            order,
        };
        push_unique_credit(&mut out, &mut cast_seen, credit);
    }

    let mut directors = Vec::new();
    let mut writers = Vec::new();
    for (index, person) in aggregate.crew.iter().enumerate() {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let mut director_count = 0u32;
        let mut writer_count = 0u32;
        let mut has_director = false;
        let mut has_writer = false;
        for job in &person.jobs {
            let Some(job_name) = job.job.as_deref() else {
                continue;
            };
            let count = job.episode_count.unwrap_or(0);
            if is_director_job(job_name) {
                has_director = true;
                director_count = director_count.saturating_add(count);
            } else if is_writer_job(job_name) {
                has_writer = true;
                writer_count = writer_count.saturating_add(count);
            }
        }
        if has_director {
            directors.push(ShowCrewContribution {
                id: person.id,
                name,
                count: director_count,
                index,
            });
        } else if has_writer {
            writers.push(ShowCrewContribution {
                id: person.id,
                name,
                count: writer_count,
                index,
            });
        }
    }
    let sort_contributions = |list: &mut Vec<ShowCrewContribution>| {
        list.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.index.cmp(&b.index)));
    };
    sort_contributions(&mut directors);
    sort_contributions(&mut writers);
    directors.truncate(10);
    writers.truncate(10);
    for (department, list) in [("Directing", directors), ("Writing", writers)] {
        for person in list {
            let credit = directory_credit(person.id, &person.name, department, out.len() as i64);
            push_unique_credit(&mut out, &mut crew_seen, credit);
        }
    }
    out
}

fn convert_episode_people(guest_stars: &[TmdbCast], crew: &[TmdbCrew]) -> Vec<CreditInput> {
    let mut out = Vec::new();
    let mut cast_seen = HashSet::new();
    let mut crew_seen = HashSet::new();
    for person in guest_stars.iter().take(20) {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let credit = CreditInput {
            name,
            tmdb_id: (person.id != 0).then_some(person.id),
            role: "cast".to_string(),
            department: None,
            character: non_empty(person.character.clone()),
            order: out.len() as i64,
        };
        push_unique_credit(&mut out, &mut cast_seen, credit);
    }
    let mut directors = 0usize;
    let mut writers = 0usize;
    for person in crew {
        let Some(name) = non_empty(person.name.clone()) else {
            continue;
        };
        let Some(job) = person.job.as_deref() else {
            continue;
        };
        let department = if is_director_job(job) && directors < 10 {
            directors += 1;
            "Directing"
        } else if is_writer_job(job) && writers < 10 {
            writers += 1;
            "Writing"
        } else {
            continue;
        };
        let credit = directory_credit(person.id, &name, department, out.len() as i64);
        push_unique_credit(&mut out, &mut crew_seen, credit);
    }
    out
}

async fn fetch_movie_brief(
    client: &TmdbClient,
    tmdb_id: u64,
) -> Result<TmdbMovieDetails, TmdbError> {
    let path = format!("/movie/{tmdb_id}");
    let params = vec![("language", client.config.language.clone())];
    client.request_json(&path, &params).await
}

async fn fetch_tv_brief(client: &TmdbClient, tmdb_id: u64) -> Result<TmdbTvDetails, TmdbError> {
    let path = format!("/tv/{tmdb_id}");
    let params = vec![("language", client.config.language.clone())];
    client.request_json(&path, &params).await
}

impl MatchDataSource for TmdbClient {
    async fn search_movie(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        Ok(TmdbClient::search_movie(self, query, year)
            .await?
            .into_iter()
            .map(TmdbSearchResult::into_source_candidate)
            .collect())
    }

    async fn search_show(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        Ok(self
            .search_tv(query, year)
            .await?
            .into_iter()
            .map(TmdbSearchResult::into_source_candidate)
            .collect())
    }

    async fn find_by_external(
        &self,
        source: ExternalSource,
        id: &str,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        Ok(self
            .fetch_find(id, source.as_str())
            .await?
            .into_iter()
            .map(TmdbSearchResult::into_source_candidate)
            .collect())
    }

    async fn get_movie(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        match fetch_movie_brief(self, tmdb_id).await {
            Ok(details) => Ok(Some(movie_details_to_candidate(&details))),
            Err(TmdbError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn get_show(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        match fetch_tv_brief(self, tmdb_id).await {
            Ok(details) => Ok(Some(tv_details_to_candidate(&details))),
            Err(TmdbError::NotFound) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn details(&self, kind: MatchKind, tmdb_id: u64) -> Result<SourceDetails, TmdbError> {
        self.match_details(kind, tmdb_id).await
    }
}

fn movie_details_to_candidate(details: &TmdbMovieDetails) -> SourceCandidate {
    SourceCandidate {
        kind: MatchKind::Movie,
        tmdb_id: details.id,
        title: non_empty(details.title.clone()).unwrap_or_default(),
        original_title: non_empty(details.original_title.clone()),
        year: year_from_date(details.release_date.as_deref()),
        poster_path: non_empty(details.poster_path.clone()),
        overview: non_empty(details.overview.clone()),
        popularity: details.popularity.unwrap_or(0.0),
        vote_average: rating_value(details.vote_average, details.vote_count),
    }
}

fn tv_details_to_candidate(details: &TmdbTvDetails) -> SourceCandidate {
    SourceCandidate {
        kind: MatchKind::Show,
        tmdb_id: details.id,
        title: non_empty(details.name.clone()).unwrap_or_default(),
        original_title: non_empty(details.original_name.clone()),
        year: year_from_date(details.first_air_date.as_deref()),
        poster_path: non_empty(details.poster_path.clone()),
        overview: non_empty(details.overview.clone()),
        popularity: details.popularity.unwrap_or(0.0),
        vote_average: rating_value(details.vote_average, details.vote_count),
    }
}
