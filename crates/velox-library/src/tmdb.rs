use crate::types::TmdbStatus;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use velox_metadata::matching::{ExternalSource, MatchDataSource, SourceCandidate, SourceDetails};
use velox_metadata::tmdb::{LibrarySeason, LibraryShow};
use velox_metadata::{MatchDecision, MatchKind, MatchQuery, TmdbClient, TmdbError};
use velox_storage::VeloxDatabase;

const SEASON_RECHECK_SECS: i64 = 24 * 3600;
const SHOW_CACHE_MAX_AGE_SECS: i64 = 24 * 3600;

fn now_epoch_sec() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

struct LibraryDataSource {
    client: TmdbClient,
}

impl MatchDataSource for LibraryDataSource {
    async fn search_movie(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        <TmdbClient as MatchDataSource>::search_movie(&self.client, query, year).await
    }

    async fn search_show(
        &self,
        query: &str,
        year: Option<u16>,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        <TmdbClient as MatchDataSource>::search_show(&self.client, query, year).await
    }

    async fn find_by_external(
        &self,
        source: ExternalSource,
        id: &str,
    ) -> Result<Vec<SourceCandidate>, TmdbError> {
        <TmdbClient as MatchDataSource>::find_by_external(&self.client, source, id).await
    }

    async fn get_movie(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        <TmdbClient as MatchDataSource>::get_movie(&self.client, tmdb_id).await
    }

    async fn get_show(&self, tmdb_id: u64) -> Result<Option<SourceCandidate>, TmdbError> {
        <TmdbClient as MatchDataSource>::get_show(&self.client, tmdb_id).await
    }

    async fn details(&self, kind: MatchKind, tmdb_id: u64) -> Result<SourceDetails, TmdbError> {
        self.client.library_details(kind, tmdb_id).await
    }
}

type MatchCell = Arc<OnceCell<Result<MatchDecision, TmdbError>>>;
type ShowCell = Arc<OnceCell<Result<LibraryShow, TmdbError>>>;
type RecheckCell = Arc<OnceCell<Option<LibraryShow>>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Inner {
    client: Option<TmdbClient>,
    language: String,
    status: Mutex<TmdbStatus>,
    db: Arc<VeloxDatabase>,
    matches: tokio::sync::Mutex<HashMap<String, MatchCell>>,
    shows: tokio::sync::Mutex<HashMap<u64, ShowCell>>,
    consecutive_failures: AtomicU64,
    stop: CancellationToken,
    /// Shows and seasons whose data came from TMDB during this run.
    live_shows: Mutex<HashSet<u64>>,
    live_seasons: Mutex<HashSet<(u64, u32)>>,
    /// Shows that lacked something a file named, with their refetched data.
    rechecked: tokio::sync::Mutex<HashMap<u64, RecheckCell>>,
}

#[derive(Clone)]
pub(crate) struct TmdbSession {
    inner: Arc<Inner>,
}

impl TmdbSession {
    pub(crate) fn new(db: Arc<VeloxDatabase>, client: Option<TmdbClient>) -> Self {
        let status = if client.is_some() {
            TmdbStatus::Ok
        } else {
            TmdbStatus::NotConfigured
        };
        let language = client
            .as_ref()
            .map(|item| item.config().language.clone())
            .unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                client,
                language,
                status: Mutex::new(status),
                db,
                matches: tokio::sync::Mutex::new(HashMap::new()),
                shows: tokio::sync::Mutex::new(HashMap::new()),
                consecutive_failures: AtomicU64::new(0),
                stop: CancellationToken::new(),
                live_shows: Mutex::new(HashSet::new()),
                live_seasons: Mutex::new(HashSet::new()),
                rechecked: tokio::sync::Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Whether this run was given a metadata client at all.
    pub(crate) fn has_client(&self) -> bool {
        self.inner.client.is_some()
    }

    pub(crate) fn status(&self) -> TmdbStatus {
        *self
            .inner
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_status(&self, status: TmdbStatus) {
        {
            let mut guard = self
                .inner
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if *guard == TmdbStatus::Ok {
                *guard = status;
            }
        }
        if status != TmdbStatus::Ok {
            self.inner.stop.cancel();
        }
    }

    fn status_error(&self) -> Option<TmdbError> {
        match self.status() {
            TmdbStatus::Ok => None,
            TmdbStatus::Offline => Some(TmdbError::Offline),
            TmdbStatus::NotConfigured => Some(TmdbError::MissingCredential),
            TmdbStatus::KeyRejected => Some(TmdbError::Unauthorized),
        }
    }

    pub(crate) fn client(&self) -> Result<TmdbClient, TmdbError> {
        if let Some(error) = self.status_error() {
            return Err(error);
        }
        self.inner
            .client
            .clone()
            .ok_or(TmdbError::MissingCredential)
    }

    pub(crate) fn record_success(&self) {
        self.inner.consecutive_failures.store(0, Ordering::Relaxed);
    }

    /// Records a TMDB error. Returns true when the caller should stop issuing
    /// requests for the whole run.
    pub(crate) fn handle_error(&self, error: &TmdbError) -> bool {
        match error {
            TmdbError::MissingCredential => {
                self.set_status(TmdbStatus::NotConfigured);
                true
            }
            TmdbError::Unauthorized => {
                self.set_status(TmdbStatus::KeyRejected);
                true
            }
            TmdbError::Offline | TmdbError::RateLimited => {
                self.set_status(TmdbStatus::Offline);
                true
            }
            TmdbError::Server | TmdbError::Decode | TmdbError::UnexpectedStatus(_) => {
                let failures = self
                    .inner
                    .consecutive_failures
                    .fetch_add(1, Ordering::Relaxed)
                    + 1;
                if failures >= 5 {
                    self.set_status(TmdbStatus::Offline);
                    true
                } else {
                    false
                }
            }
            TmdbError::NotFound => false,
        }
    }

    async fn db_call<T, F>(&self, f: F) -> Result<T, TmdbError>
    where
        T: Send + 'static,
        F: FnOnce(Arc<VeloxDatabase>) -> Result<T, velox_storage::StorageError> + Send + 'static,
    {
        let db = Arc::clone(&self.inner.db);
        tokio::task::spawn_blocking(move || f(db))
            .await
            .map_err(|_| TmdbError::Offline)?
            .map_err(|_| TmdbError::Offline)
    }

    /// Matches one query, sharing identical queries inside one run.
    pub(crate) async fn match_query(&self, query: &MatchQuery) -> Result<MatchDecision, TmdbError> {
        if let Some(error) = self.status_error() {
            return Err(error);
        }
        let key = serde_json::to_string(query).unwrap_or_default();
        let cell = {
            let mut map = self.inner.matches.lock().await;
            map.entry(key)
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone()
        };
        let result = cell
            .get_or_init(|| async {
                let client = match self.client() {
                    Ok(client) => client,
                    Err(error) => return Err(error),
                };
                let data_source = LibraryDataSource { client };
                let result = tokio::select! {
                    _ = self.inner.stop.cancelled() => Err(self.status_error().unwrap_or(TmdbError::Offline)),
                    result = velox_metadata::match_media(&data_source, query) => result,
                };
                match result {
                    Ok(decision) => {
                        self.record_success();
                        Ok(decision)
                    }
                    Err(error) => {
                        if self.status() == TmdbStatus::Ok {
                            self.handle_error(&error);
                        }
                        Err(error)
                    }
                }
            })
            .await;
        result.clone()
    }

    /// Fetches or reads one show's metadata at most once per run.
    pub(crate) async fn library_show(&self, tmdb_id: u64) -> Result<LibraryShow, TmdbError> {
        let refreshed = {
            let map = self.inner.rechecked.lock().await;
            map.get(&tmdb_id)
                .and_then(|cell| cell.get().cloned().flatten())
        };
        if let Some(show) = refreshed {
            return Ok(show);
        }
        let cell = {
            let mut map = self.inner.shows.lock().await;
            map.entry(tmdb_id)
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone()
        };
        let result = cell
            .get_or_init(|| async {
                let language = self.inner.language.clone();
                let language_for_read = language.clone();
                let cached = self
                    .db_call(move |db| db.get_tmdb_show_cache(tmdb_id, &language_for_read))
                    .await?;
                if let Some((fetched_at, payload)) = cached {
                    if now_epoch_sec() - fetched_at <= SHOW_CACHE_MAX_AGE_SECS {
                        if let Ok(parsed) = serde_json::from_str::<LibraryShow>(&payload) {
                            return Ok(parsed);
                        }
                    }
                }
                let client = self.client()?;
                let result = tokio::select! {
                    _ = self.inner.stop.cancelled() => Err(self.status_error().unwrap_or(TmdbError::Offline)),
                    result = client.library_show(tmdb_id) => result,
                };
                match result {
                    Ok(show) => {
                        self.record_success();
                        self.store_show(tmdb_id, &show).await;
                        Ok(show)
                    }
                    Err(error) => {
                        self.handle_error(&error);
                        Err(error)
                    }
                }
            })
            .await;
        result.clone()
    }

    async fn store_show(&self, tmdb_id: u64, show: &LibraryShow) {
        lock(&self.inner.live_shows).insert(tmdb_id);
        if let Ok(payload) = serde_json::to_string(show) {
            let now = now_epoch_sec();
            let language = self.inner.language.clone();
            let _ = self
                .db_call(move |db| db.set_tmdb_show_cache(tmdb_id, &language, now, &payload))
                .await;
        }
    }

    /// Called when a file names a season, episode or day that the show data
    /// lacks. Refetches a show read from the cache, once per run, and lets its
    /// cached seasons be fetched again. Failures here never take TMDB offline.
    pub(crate) async fn refresh_show(&self, tmdb_id: u64) -> Option<LibraryShow> {
        let cell = {
            let mut map = self.inner.rechecked.lock().await;
            map.entry(tmdb_id)
                .or_insert_with(|| Arc::new(OnceCell::new()))
                .clone()
        };
        cell.get_or_init(|| async {
            if lock(&self.inner.live_shows).contains(&tmdb_id) {
                return None;
            }
            let client = self.client().ok()?;
            let show = tokio::select! {
                _ = self.inner.stop.cancelled() => return None,
                result = client.library_show(tmdb_id) => result.ok()?,
            };
            self.store_show(tmdb_id, &show).await;
            Some(show)
        })
        .await
        .clone()
    }

    /// Reads a cached show regardless of age. Used as a fallback when TMDB
    /// is unreachable or has no credential.
    pub(crate) async fn library_show_cached_any(
        &self,
        tmdb_id: u64,
    ) -> Result<Option<LibraryShow>, TmdbError> {
        let cached = self
            .db_call(move |db| db.get_tmdb_show_cache_any(tmdb_id))
            .await?;
        if let Some((_fetched_at, payload)) = cached {
            if let Ok(parsed) = serde_json::from_str::<LibraryShow>(&payload) {
                return Ok(Some(parsed));
            }
        }
        Ok(None)
    }

    /// Fetches a season when needed. A stale cached season is reused only
    /// when all required episodes exist and have both an overview and images.
    pub(crate) async fn library_season_for(
        &self,
        tmdb_id: u64,
        season_number: u32,
        required_episodes: &[u32],
    ) -> Result<LibrarySeason, TmdbError> {
        let language_for_read = self.inner.language.clone();
        let cached = self
            .db_call(move |db| db.get_tmdb_season_cache(tmdb_id, season_number, &language_for_read))
            .await?;
        let cached = cached.and_then(|(fetched_at, payload)| {
            serde_json::from_str::<LibrarySeason>(&payload)
                .ok()
                .map(|season| (fetched_at, season))
        });
        let key = (tmdb_id, season_number);
        let recheck = self.inner.rechecked.lock().await.contains_key(&tmdb_id)
            && !lock(&self.inner.live_seasons).contains(&key);
        if let Some((fetched_at, parsed)) = cached.as_ref().filter(|_| !recheck) {
            if now_epoch_sec() - fetched_at < SEASON_RECHECK_SECS {
                return Ok(parsed.clone());
            }
            let complete = required_episodes.iter().all(|required| {
                parsed.episodes.iter().any(|item| {
                    item.episode_number == *required
                        && item
                            .scrape
                            .overview
                            .as_deref()
                            .is_some_and(|text| !text.trim().is_empty())
                        && !item.scrape.images.is_empty()
                })
            });
            if !required_episodes.is_empty() && complete {
                return Ok(parsed.clone());
            }
        }
        let client = self.client();
        let result = match client {
            Ok(client) => tokio::select! {
                _ = self.inner.stop.cancelled() => Err(self.status_error().unwrap_or(TmdbError::Offline)),
                result = client.library_season(tmdb_id, season_number) => result,
            },
            Err(error) => Err(error),
        };
        lock(&self.inner.live_seasons).insert(key);
        match result {
            Ok(season) => {
                self.record_success();
                if let Ok(payload) = serde_json::to_string(&season) {
                    let now = now_epoch_sec();
                    let language_for_write = self.inner.language.clone();
                    let _ = self
                        .db_call(move |db| {
                            db.set_tmdb_season_cache(
                                tmdb_id,
                                season_number,
                                &language_for_write,
                                now,
                                &payload,
                            )
                        })
                        .await;
                }
                Ok(season)
            }
            Err(error) => match cached.filter(|_| recheck) {
                Some((_, parsed)) => Ok(parsed),
                None => {
                    if !recheck {
                        self.handle_error(&error);
                    }
                    Err(error)
                }
            },
        }
    }

    pub(crate) fn request_count(&self) -> u64 {
        self.inner
            .client
            .as_ref()
            .map(TmdbClient::request_count)
            .unwrap_or(0)
    }
}
