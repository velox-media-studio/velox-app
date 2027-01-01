//! The "unrecognized files" and "change match" screens.
//!
//! Every change is one transaction that marks the files as chosen by the
//! user, and returns a token that takes it back.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio_util::sync::CancellationToken;
use velox_library::{
    self as library, Candidate, EditError, EpisodeEdit, EpisodeRow, EpisodeTable, ImageLoader,
    KeyCheck, RematchError, RowProblem, SearchOutcome,
};
use velox_metadata::{TmdbClient, TmdbConfig};
use velox_model::library::{ImageKind, ReviewCandidate, ReviewReason, ReviewTarget};
use velox_storage::{CustomCover, CustomFilm, Rematch, RematchUndo, VeloxDatabase};

use velox_core::VeloxCore;

use super::images::{FfiImageError, FfiLoadedImage};
use super::FfiCore;

/// Why a lookup or a change did not happen. Nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiMatchError {
    #[error("the metadata service cannot be reached")]
    Unreachable,
    #[error("no metadata key is set")]
    NoKey,
    #[error("the metadata key was not accepted")]
    BadKey,
    /// The file, title, group or metadata entry is gone.
    #[error("not found")]
    NotFound,
    /// The items belong to a media server.
    #[error("changed on the media server")]
    NotEditable,
    #[error("invalid input")]
    InvalidInput,
    #[error("there is no episode before the first")]
    BeforeFirstEpisode,
    #[error("the library could not be read or written")]
    Storage,
    #[error("closed")]
    Closed,
}

impl From<RematchError> for FfiMatchError {
    fn from(error: RematchError) -> Self {
        match error {
            RematchError::Unreachable => Self::Unreachable,
            RematchError::NoKey => Self::NoKey,
            RematchError::BadKey => Self::BadKey,
            RematchError::NotFound => Self::NotFound,
            RematchError::NotEditable => Self::NotEditable,
            RematchError::Invalid(_) => Self::InvalidInput,
            RematchError::Storage(_) => Self::Storage,
        }
    }
}

impl From<velox_storage::StorageError> for FfiMatchError {
    fn from(error: velox_storage::StorageError) -> Self {
        RematchError::from(error).into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMatchKind {
    Movie,
    Show,
    /// It could be either.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiReviewReason {
    Ambiguous,
    NotFound,
    Offline,
    NotConfigured,
    KeyRejected,
    EpisodeUnknown,
    NeedsConversion,
}

impl From<ReviewReason> for FfiReviewReason {
    fn from(reason: ReviewReason) -> Self {
        match reason {
            ReviewReason::Ambiguous => Self::Ambiguous,
            ReviewReason::NotFound => Self::NotFound,
            ReviewReason::Offline => Self::Offline,
            ReviewReason::NotConfigured => Self::NotConfigured,
            ReviewReason::KeyRejected => Self::KeyRejected,
            ReviewReason::EpisodeUnknown => Self::EpisodeUnknown,
            ReviewReason::NeedsConversion => Self::NeedsConversion,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSeasonCount {
    pub season: u32,
    pub episodes: u32,
}

fn counts(seasons: &[(u32, u32)]) -> Vec<FfiSeasonCount> {
    seasons
        .iter()
        .map(|&(season, episodes)| FfiSeasonCount { season, episodes })
        .collect()
}

/// A movie or show that files might be.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiCandidate {
    pub tmdb_id: u64,
    pub kind: FfiMatchKind,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    /// For `poster_request`.
    pub poster_path: Option<String>,
    /// Regular seasons of a show, when known.
    pub seasons: Vec<FfiSeasonCount>,
}

impl From<Candidate> for FfiCandidate {
    fn from(candidate: Candidate) -> Self {
        Self {
            tmdb_id: candidate.tmdb_id,
            kind: if candidate.movie {
                FfiMatchKind::Movie
            } else {
                FfiMatchKind::Show
            },
            title: candidate.title,
            original_title: candidate.original_title,
            year: candidate.year,
            overview: candidate.overview,
            poster_path: candidate.poster_path,
            seasons: counts(&candidate.seasons),
        }
    }
}

impl From<ReviewCandidate> for FfiCandidate {
    fn from(candidate: ReviewCandidate) -> Self {
        Self {
            tmdb_id: candidate.tmdb_id,
            kind: match candidate.target {
                ReviewTarget::Movie => FfiMatchKind::Movie,
                ReviewTarget::Show => FfiMatchKind::Show,
                ReviewTarget::Unknown => FfiMatchKind::Unknown,
            },
            title: candidate.title,
            original_title: candidate.original_title,
            year: candidate.year,
            overview: candidate.overview,
            poster_path: candidate.poster_path,
            seasons: counts(&candidate.seasons),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReviewFile {
    pub file_id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiReviewItem {
    pub group_id: u64,
    pub source_id: u64,
    pub source_name: String,
    pub folder: String,
    pub kind: FfiMatchKind,
    /// The title and year read from the names.
    pub title: String,
    pub year: Option<u16>,
    pub reason: FfiReviewReason,
    /// The user asked not to be reminded.
    pub muted: bool,
    /// The show already chosen, when only episode numbers are in doubt.
    pub known_show_tmdb_id: Option<u64>,
    pub files: Vec<FfiReviewFile>,
    pub candidates: Vec<FfiCandidate>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiReviewList {
    pub items: Vec<FfiReviewItem>,
    /// Files in the items that are not muted.
    pub file_count: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiSearchOutcome {
    /// Nothing was typed.
    Idle,
    Results {
        candidates: Vec<FfiCandidate>,
    },
    NoResults,
    NoSuchId {
        id: u64,
    },
    Unreachable,
    NoKey,
    BadKey,
    /// A later search replaced this one; ignore it.
    Superseded,
}

impl From<SearchOutcome> for FfiSearchOutcome {
    fn from(outcome: SearchOutcome) -> Self {
        match outcome {
            SearchOutcome::Idle => Self::Idle,
            SearchOutcome::Results(candidates) => Self::Results {
                candidates: candidates.into_iter().map(Into::into).collect(),
            },
            SearchOutcome::NoResults => Self::NoResults,
            SearchOutcome::NoSuchId { id } => Self::NoSuchId { id },
            SearchOutcome::Unreachable => Self::Unreachable,
            SearchOutcome::NoKey => Self::NoKey,
            SearchOutcome::BadKey => Self::BadKey,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCurrentFile {
    pub file_id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub duration_ms: Option<u64>,
    /// Both set for a show.
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Its year or running time differs a lot from the others.
    pub odd: bool,
    pub editable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCurrentMatch {
    pub kind: FfiMatchKind,
    pub id: u64,
    pub tmdb_id: Option<u64>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    /// The user chose it; otherwise it was recognized automatically.
    pub manual: bool,
    /// False when it all belongs to a media server.
    pub editable: bool,
    /// Versions a media server manages, which changes leave alone.
    pub server_files: u32,
    pub files: Vec<FfiCurrentFile>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRowProblem {
    NoEpisodeNumber,
    NoSuchSeason { seasons: u32 },
    NoSuchEpisode { season: u32, episodes: u32 },
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEpisodeRow {
    pub file_id: u64,
    pub file_name: String,
    /// The regular season and episode, kept while the row is a special.
    pub season: u32,
    pub episode: Option<u32>,
    /// Set when the file holds several episodes in a row.
    pub last_episode: Option<u32>,
    pub special: bool,
    /// The number in season 0, if one is known. The app need not show it;
    /// pass it back unchanged.
    pub special_number: Option<u32>,
    /// Left out of the show.
    pub excluded: bool,
    /// The number the file had before it was converted from a total count.
    pub converted_from: Option<u32>,
    /// Where the file is in this show now.
    pub linked_season: Option<u32>,
    pub linked_episode: Option<u32>,
    pub problem: Option<FfiRowProblem>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEpisodeTable {
    pub seasons: Vec<FfiSeasonCount>,
    pub rows: Vec<FfiEpisodeRow>,
    /// Rows that would change if the numbers were read as a total count.
    pub convertible: u32,
    /// Rows that applying would link.
    pub ready: u32,
    /// Rows that applying would leave unmatched.
    pub unresolved: u32,
}

impl From<EpisodeTable> for FfiEpisodeTable {
    fn from(table: EpisodeTable) -> Self {
        let ready = table.rows.iter().filter(|row| row.ready()).count() as u32;
        let unresolved = table
            .rows
            .iter()
            .filter(|row| !row.excluded && !row.ready())
            .count() as u32;
        Self {
            convertible: table.convertible() as u32,
            ready,
            unresolved,
            seasons: counts(&table.seasons),
            rows: table.rows.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<EpisodeRow> for FfiEpisodeRow {
    fn from(row: EpisodeRow) -> Self {
        Self {
            file_id: row.file_id,
            file_name: row.file_name,
            season: row.season,
            episode: row.episode,
            last_episode: row.last_episode,
            special: row.special,
            special_number: row.special_number,
            excluded: row.excluded,
            converted_from: row.converted_from,
            linked_season: row.linked.map(|spot| spot.0),
            linked_episode: row.linked.map(|spot| spot.1),
            problem: row.problem.map(|problem| match problem {
                RowProblem::NoEpisodeNumber => FfiRowProblem::NoEpisodeNumber,
                RowProblem::NoSuchSeason { seasons } => FfiRowProblem::NoSuchSeason { seasons },
                RowProblem::NoSuchEpisode { season, episodes } => {
                    FfiRowProblem::NoSuchEpisode { season, episodes }
                }
                RowProblem::Duplicate => FfiRowProblem::Duplicate,
            }),
        }
    }
}

impl From<FfiEpisodeRow> for EpisodeRow {
    fn from(row: FfiEpisodeRow) -> Self {
        Self {
            file_id: row.file_id,
            file_name: row.file_name,
            season: row.season,
            episode: row.episode,
            last_episode: row.last_episode,
            special: row.special,
            special_number: row.special_number,
            excluded: row.excluded,
            converted_from: row.converted_from,
            linked: row.linked_season.zip(row.linked_episode),
            problem: None,
        }
    }
}

fn table_of(table: &FfiEpisodeTable) -> EpisodeTable {
    let seasons: Vec<(u32, u32)> = table
        .seasons
        .iter()
        .map(|count| (count.season, count.episodes))
        .collect();
    EpisodeTable::new(
        &seasons,
        table.rows.iter().cloned().map(Into::into).collect(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEpisodeEdit {
    /// One row's season and episode. Season 0 makes it a special, with the
    /// episode as its number if given.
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
    /// Moves every regular row by this many episodes.
    Shift {
        by: i32,
    },
    /// Reads numbers beyond the first season as a total count. Keep the
    /// previous table to go back.
    Convert,
}

impl From<FfiEpisodeEdit> for EpisodeEdit {
    fn from(edit: FfiEpisodeEdit) -> Self {
        match edit {
            FfiEpisodeEdit::Set {
                file_id,
                season,
                episode,
            } => Self::Set {
                file_id,
                season,
                episode,
            },
            FfiEpisodeEdit::Special { file_id, special } => Self::Special { file_id, special },
            FfiEpisodeEdit::Exclude { file_id, excluded } => Self::Exclude { file_id, excluded },
            FfiEpisodeEdit::Shift { by } => Self::Shift { by },
            FfiEpisodeEdit::Convert => Self::Convert,
        }
    }
}

/// A film the user describes themselves.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiCustomFilm {
    pub title: String,
    pub year: Option<u16>,
    pub genre: Option<String>,
    pub overview: Option<String>,
    /// A JPEG, PNG or WebP picture.
    pub cover: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiKeyCheck {
    Valid,
    Invalid,
    Unreachable,
}

/// One wish for a candidate's poster. Releasing it cancels it.
#[derive(uniffi::Object)]
pub struct FfiPosterRequest {
    images: ImageLoader,
    url: String,
    min_width_px: u32,
    cancel: CancellationToken,
}

impl Drop for FfiPosterRequest {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[uniffi::export]
impl FfiPosterRequest {
    pub async fn load(&self) -> Result<FfiLoadedImage, FfiImageError> {
        let image = self
            .images
            .load_remote(&self.url, self.min_width_px, self.cancel.clone())
            .await?;
        Ok(image.into())
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

#[derive(Default)]
struct Latest {
    token: u64,
    undo: Option<RematchUndo>,
}

/// Fixes what files were recognized as.
#[derive(uniffi::Object)]
pub struct FfiMatching {
    core: Arc<VeloxCore>,
    /// The latest change, the only one that can be taken back.
    latest: Mutex<Latest>,
    search_number: AtomicU64,
    search_cancel: Mutex<CancellationToken>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl FfiMatching {
    pub(super) fn new(core: Arc<VeloxCore>) -> Arc<Self> {
        Arc::new(Self {
            core,
            latest: Mutex::new(Latest::default()),
            search_number: AtomicU64::new(0),
            search_cancel: Mutex::new(CancellationToken::new()),
        })
    }

    /// Runs `work` on the core's threads, ending it if the core closes.
    async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, FfiMatchError>> + Send + 'static,
    ) -> Result<T, FfiMatchError> {
        if self.core.is_closed() {
            return Err(FfiMatchError::Closed);
        }
        let shutdown = self.core.shutdown_token();
        let task = self.core.runtime_handle().spawn(async move {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => Err(FfiMatchError::Closed),
                result = work => result,
            }
        });
        match task.await {
            Ok(result) => result,
            Err(_) if self.core.is_closed() => Err(FfiMatchError::Closed),
            Err(_) => Err(FfiMatchError::Storage),
        }
    }

    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&VeloxDatabase) -> Result<T, FfiMatchError> + Send + 'static,
    ) -> Result<T, FfiMatchError> {
        let db = Arc::clone(self.core.db());
        self.run(async move {
            tokio::task::spawn_blocking(move || work(&db))
                .await
                .map_err(|_| FfiMatchError::Storage)?
        })
        .await
    }

    fn remember(&self, undo: RematchUndo) -> u64 {
        let mut latest = lock(&self.latest);
        latest.token += 1;
        latest.undo = Some(undo);
        latest.token
    }

    fn client(&self) -> Option<TmdbClient> {
        self.core.pipeline().current_tmdb()
    }
}

fn review_list(db: &VeloxDatabase) -> Result<FfiReviewList, FfiMatchError> {
    let mut items = Vec::new();
    let mut file_count = 0;
    for group in db.list_review_groups(None, true)? {
        let mut files = Vec::new();
        for id in &group.file_ids {
            if let Some(detail) = db.get_file_detail(*id)? {
                files.push(FfiReviewFile {
                    file_id: *id,
                    name: detail.file_name,
                    size_bytes: detail.file.metadata.size_bytes,
                    duration_ms: detail.file.metadata.duration_ms,
                });
            }
        }
        if files.is_empty() {
            continue;
        }
        if !group.muted {
            file_count += files.len() as u32;
        }
        items.push(FfiReviewItem {
            group_id: group.id,
            source_id: group.source_id,
            source_name: db
                .get_source(group.source_id)?
                .map(|source| source.name)
                .unwrap_or_default(),
            folder: group.folder,
            kind: match group.target {
                ReviewTarget::Movie => FfiMatchKind::Movie,
                ReviewTarget::Show => FfiMatchKind::Show,
                ReviewTarget::Unknown => FfiMatchKind::Unknown,
            },
            title: group.title,
            year: group.year,
            reason: group.reason.into(),
            muted: group.muted,
            known_show_tmdb_id: group.known_show_tmdb_id,
            files,
            candidates: group.candidates.into_iter().map(Into::into).collect(),
        });
    }
    Ok(FfiReviewList { items, file_count })
}

#[uniffi::export]
impl FfiMatching {
    /// The files that were not recognized, grouped, muted ones included.
    pub async fn review_list(&self) -> Result<FfiReviewList, FfiMatchError> {
        self.read(review_list).await
    }

    /// Searches by title and year, or looks up a TMDB id (`#123`) or link.
    /// `show` picks what a title or bare id means.
    pub async fn search(
        &self,
        text: String,
        year: Option<u16>,
        show: bool,
    ) -> Result<FfiSearchOutcome, FfiMatchError> {
        let (number, cancel) = {
            let mut current = lock(&self.search_cancel);
            current.cancel();
            *current = CancellationToken::new();
            let number = self.search_number.fetch_add(1, Ordering::SeqCst) + 1;
            (number, current.clone())
        };
        let client = self.client();
        let outcome = self
            .run(async move {
                Ok(tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    found = library::search(client.as_ref(), &text, year, !show) => Some(found),
                })
            })
            .await?;
        if self.search_number.load(Ordering::SeqCst) != number {
            return Ok(FfiSearchOutcome::Superseded);
        }
        Ok(outcome.map_or(FfiSearchOutcome::Superseded, Into::into))
    }

    /// Asks for a candidate's poster. Nothing happens until `load`.
    pub fn poster_request(
        &self,
        poster_path: String,
        min_width_px: u32,
    ) -> Result<Arc<FfiPosterRequest>, FfiMatchError> {
        if !library::is_poster_path(&poster_path) {
            return Err(FfiMatchError::InvalidInput);
        }
        let base = self.core.tmdb_defaults();
        Ok(Arc::new(FfiPosterRequest {
            images: self.core.images().clone(),
            url: base.image_url(ImageKind::Poster, &poster_path),
            min_width_px,
            cancel: CancellationToken::new(),
        }))
    }

    /// What movie or show `id` was recognized as, and its files.
    pub async fn current_match(
        &self,
        show: bool,
        id: u64,
    ) -> Result<FfiCurrentMatch, FfiMatchError> {
        self.read(move |db| {
            let current = library::current_match(db, !show, id)?;
            Ok(FfiCurrentMatch {
                kind: if current.movie {
                    FfiMatchKind::Movie
                } else {
                    FfiMatchKind::Show
                },
                id: current.id,
                tmdb_id: current.tmdb_id,
                title: current.title,
                original_title: current.original_title,
                year: current.year,
                manual: current.manual,
                editable: current.editable,
                server_files: current.server_files,
                files: current
                    .files
                    .into_iter()
                    .map(|file| FfiCurrentFile {
                        file_id: file.file_id,
                        name: file.file_name,
                        size_bytes: file.size_bytes,
                        duration_ms: file.duration_ms,
                        season: file.episode.map(|spot| spot.0),
                        episode: file.episode.map(|spot| spot.1),
                        odd: file.odd,
                        editable: file.editable,
                    })
                    .collect(),
            })
        })
        .await
    }

    /// The table to check before giving `file_ids` to show `tmdb_id`.
    pub async fn episode_table(
        &self,
        file_ids: Vec<u64>,
        tmdb_id: u64,
    ) -> Result<FfiEpisodeTable, FfiMatchError> {
        let db = Arc::clone(self.core.db());
        let client = self.client();
        self.run(async move {
            let table = library::episode_table(&db, client.as_ref(), &file_ids, tmdb_id).await?;
            Ok(table.into())
        })
        .await
    }

    /// The table after one edit. Changes nothing in the library.
    pub fn edit_episodes(
        &self,
        table: FfiEpisodeTable,
        edit: FfiEpisodeEdit,
    ) -> Result<FfiEpisodeTable, FfiMatchError> {
        match table_of(&table).edit(edit.into()) {
            Ok(table) => Ok(table.into()),
            Err(EditError::BeforeFirst) => Err(FfiMatchError::BeforeFirstEpisode),
            Err(EditError::UnknownFile | EditError::NothingToConvert) => {
                Err(FfiMatchError::InvalidInput)
            }
        }
    }

    /// Makes the files one film.
    pub async fn apply_movie(
        &self,
        file_ids: Vec<u64>,
        tmdb_id: u64,
    ) -> Result<u64, FfiMatchError> {
        let db = Arc::clone(self.core.db());
        let client = self.client();
        let undo = self
            .run(async move {
                Ok(library::apply_movie(&db, client.as_ref(), &file_ids, tmdb_id).await?)
            })
            .await?;
        Ok(self.remember(undo))
    }

    /// Links the rows that are ready to show `tmdb_id`; one row changes just
    /// that file. The other files stay as they are.
    pub async fn apply_show(
        &self,
        tmdb_id: u64,
        rows: Vec<FfiEpisodeRow>,
    ) -> Result<u64, FfiMatchError> {
        let db = Arc::clone(self.core.db());
        let client = self.client();
        let rows: Vec<EpisodeRow> = rows.into_iter().map(Into::into).collect();
        let undo = self
            .run(
                async move { Ok(library::apply_show(&db, client.as_ref(), tmdb_id, &rows).await?) },
            )
            .await?;
        Ok(self.remember(undo))
    }

    /// Makes the files one film with the details the user typed.
    pub async fn apply_custom(
        &self,
        file_ids: Vec<u64>,
        film: FfiCustomFilm,
    ) -> Result<u64, FfiMatchError> {
        let db = Arc::clone(self.core.db());
        let images = self.core.images().clone();
        let undo = self
            .run(async move {
                let cover = match film.cover {
                    Some(bytes) => {
                        let stored = images
                            .store_user_image(bytes)
                            .await
                            .map_err(|_| FfiMatchError::InvalidInput)?;
                        Some(CustomCover {
                            local_path: stored.relative_path,
                            width: stored.width,
                            height: stored.height,
                            size_bytes: stored.size_bytes,
                        })
                    }
                    None => None,
                };
                let film = CustomFilm {
                    title: film.title,
                    year: film.year,
                    genre: film.genre,
                    overview: film.overview,
                    cover,
                };
                Ok(library::apply_custom(&db, &file_ids, film)?)
            })
            .await?;
        Ok(self.remember(undo))
    }

    /// Moves files out of a film into a new one. The film keeps at least one.
    pub async fn split(&self, movie_id: u64, file_ids: Vec<u64>) -> Result<u64, FfiMatchError> {
        let undo = self
            .read(move |db| Ok(library::split(db, movie_id, &file_ids)?))
            .await?;
        Ok(self.remember(undo))
    }

    /// Lets the next scan decide about the files again.
    pub async fn restore_auto(&self, file_ids: Vec<u64>) -> Result<u64, FfiMatchError> {
        let undo = self
            .read(move |db| Ok(library::restore_auto(db, &file_ids)?))
            .await?;
        Ok(self.remember(undo))
    }

    /// Stops or resumes reminding about a group.
    pub async fn set_muted(&self, group_id: u64, muted: bool) -> Result<u64, FfiMatchError> {
        let undo = self
            .read(move |db| Ok(db.rematch(&Rematch::Mute { group_id, muted })?))
            .await?;
        Ok(self.remember(undo))
    }

    /// Takes back the latest change. False when `token` is not the latest or
    /// the same files were changed since.
    pub async fn undo(&self, token: u64) -> Result<bool, FfiMatchError> {
        let undo = {
            let mut latest = lock(&self.latest);
            if latest.token != token {
                return Ok(false);
            }
            latest.undo.take()
        };
        let Some(undo) = undo else {
            return Ok(false);
        };
        let undo = Arc::new(undo);
        let shared = Arc::clone(&undo);
        let result = self.read(move |db| Ok(db.undo_rematch(&shared)?)).await;
        if result.is_err() {
            // It can be tried again unless another change came in.
            let mut latest = lock(&self.latest);
            if latest.token == token {
                latest.undo = Arc::into_inner(undo);
            }
        }
        result
    }

    /// Tries a key without changing the one in use.
    pub async fn check_metadata_key(&self, key: String) -> Result<FfiKeyCheck, FfiMatchError> {
        let config = TmdbConfig {
            credential: key.trim().to_string(),
            language: self.core.language().to_string(),
            ..self.core.tmdb_defaults()
        };
        self.run(async move {
            Ok(match library::check_key(config).await {
                KeyCheck::Valid => FfiKeyCheck::Valid,
                KeyCheck::Invalid => FfiKeyCheck::Invalid,
                KeyCheck::Unreachable => FfiKeyCheck::Unreachable,
            })
        })
        .await
    }

    /// Scans again for the unrecognized files that are not muted, for use
    /// after a new key or when the network is back.
    pub async fn retry_unrecognized(&self) -> Result<(), FfiMatchError> {
        let sources = self.read(|db| Ok(db.retry_unrecognized()?)).await?;
        for source_id in sources {
            self.core.request_scan(source_id, None);
        }
        Ok(())
    }
}

#[uniffi::export]
impl FfiCore {
    pub fn matching(&self) -> Arc<FfiMatching> {
        Arc::clone(&self.matching)
    }
}
