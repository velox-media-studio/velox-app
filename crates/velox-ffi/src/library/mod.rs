//! Library database bindings for the native apps.
//!
//! All queries and writes run on `spawn_blocking`; callers never block the UI
//! thread. Revision notifications are coalesced on a dedicated thread.

pub mod browse;
mod notify;
pub mod progress;
pub mod types;
pub mod watched;

pub use browse::{
    FfiGenreCount, FfiLibraryCategory, FfiLibraryOverview, FfiLibrarySection, FfiLibrarySections,
    FfiOfflineSource, FfiSectionLabel, FfiUnrecognizedSummary, FfiYearCount,
};
pub use types::{
    FfiAdjacentEpisodes, FfiArtRef, FfiContinueWatchingItem, FfiCredit, FfiEpisode,
    FfiEpisodeWithProgress, FfiFacetCount, FfiFileDetail, FfiFileMatchState, FfiFileMetadata,
    FfiFileTrack, FfiFolderFile, FfiFolderKind, FfiHdrFormat, FfiImageKind, FfiImageRecord,
    FfiItemProgress, FfiLibraryFacets, FfiLibraryFile, FfiLibraryFilter, FfiLibraryFolderRule,
    FfiLibraryItem, FfiLibraryPage, FfiLibraryQuery, FfiLibrarySort, FfiMatchStatus, FfiMediaRef,
    FfiMediaType, FfiMovie, FfiMovieDetail, FfiMovieVersion, FfiNextUp, FfiPerson, FfiPinnedFolder,
    FfiPlayAction, FfiPlayActionKind, FfiPlayState, FfiPlayedOn, FfiRemovedSource,
    FfiResolutionBucket, FfiScanStatus, FfiSearchEpisode, FfiSearchEpisodeGroup, FfiSearchFile,
    FfiSearchFileGroup, FfiSearchFileOwner, FfiSearchMedia, FfiSearchMediaGroup, FfiSearchPerson,
    FfiSearchPersonGroup, FfiSearchProgress, FfiSearchResults, FfiSearchScope, FfiSearchTicket,
    FfiSeason, FfiSeasonDetail, FfiShow, FfiShowDetail, FfiSortDirection, FfiSource,
    FfiSourceFacet, FfiSourceInput, FfiSourceKind, FfiTrackKind, FfiUnmatchedItems,
    FfiWatchedChange, FfiWatchedFileState,
};

use std::path::Path;
use std::sync::Arc;

use notify::LibraryNotifier;
use velox_storage::{StorageError, VeloxDatabase};

/// Error returned by library operations.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiLibraryError {
    /// The requested item does not exist.
    #[error("not found")]
    NotFound,
    /// A value was rejected before reaching the database.
    #[error("invalid argument for {field}: {reason}")]
    InvalidArgument { field: String, reason: String },
    /// The database is locked or a connection lock was poisoned.
    #[error("library is busy")]
    Busy,
    /// A newer search replaced this one.
    #[error("superseded by a newer search")]
    Superseded,
    /// The database reported another storage failure.
    #[error("storage error: {detail}")]
    Storage { detail: String },
}

pub(crate) fn map_storage_error(error: StorageError) -> FfiLibraryError {
    if error.is_busy() {
        return FfiLibraryError::Busy;
    }
    match error {
        StorageError::InvalidData(reason) => FfiLibraryError::InvalidArgument {
            field: "input".into(),
            reason,
        },
        StorageError::DuplicateSource { id } => FfiLibraryError::InvalidArgument {
            field: "source".into(),
            reason: format!("source already exists: {id}"),
        },
        StorageError::NotFound { .. } => FfiLibraryError::NotFound,
        StorageError::LockPoisoned => FfiLibraryError::Busy,
        StorageError::Superseded => FfiLibraryError::Superseded,
        other => FfiLibraryError::Storage {
            detail: other.to_string(),
        },
    }
}

/// Received after library writes change the database revision.
///
/// Callbacks run serially on one dedicated thread without any Rust lock held,
/// so the callback may call back into the library. Rapid changes are
/// coalesced to at most one callback per 300 ms and the final revision is
/// always delivered.
#[uniffi::export(callback_interface)]
pub trait FfiLibraryListener: Send + Sync {
    /// Called with the latest committed library revision.
    fn on_library_changed(&self, revision: u64);
}

/// Library database handle for the native apps.
#[derive(uniffi::Object)]
pub struct FfiLibrary {
    pub(crate) db: Arc<VeloxDatabase>,
    /// `None` when the handle belongs to an `FfiCore`, which owns the
    /// database revision listener itself.
    notifier: Option<Arc<LibraryNotifier>>,
    /// Runtime whose blocking pool runs the queries; `None` uses the caller's.
    runtime: Option<tokio::runtime::Handle>,
}

impl Drop for FfiLibrary {
    fn drop(&mut self) {
        if let Some(notifier) = &self.notifier {
            self.db.set_revision_listener(None);
            notifier.shutdown();
        }
    }
}

impl FfiLibrary {
    /// Handle sharing the database of an `FfiCore`.
    pub(crate) fn shared(db: Arc<VeloxDatabase>, runtime: tokio::runtime::Handle) -> Arc<Self> {
        Arc::new(Self {
            db,
            notifier: None,
            runtime: Some(runtime),
        })
    }

    async fn run<T, F>(&self, work: F) -> Result<T, FfiLibraryError>
    where
        T: Send + 'static,
        F: FnOnce(&VeloxDatabase) -> Result<T, FfiLibraryError> + Send + 'static,
    {
        let db = Arc::clone(&self.db);
        let runtime = self
            .runtime
            .clone()
            .unwrap_or_else(tokio::runtime::Handle::current);
        runtime
            .spawn_blocking(move || work(&db))
            .await
            .map_err(|error| FfiLibraryError::Storage {
                detail: format!("database task failed: {error}"),
            })?
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl FfiLibrary {
    /// Opens or creates the library database at `database_path`, creating its
    /// parent directory and applying schema migrations on a blocking worker
    /// thread, and registers `listener` for change notifications.
    #[uniffi::constructor]
    pub async fn open(
        database_path: String,
        listener: Box<dyn FfiLibraryListener>,
    ) -> Result<Arc<Self>, FfiLibraryError> {
        let db = tokio::task::spawn_blocking(move || -> Result<VeloxDatabase, FfiLibraryError> {
            let path = Path::new(&database_path);
            if database_path != ":memory:" {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|error| {
                            FfiLibraryError::Storage {
                                detail: format!("create database directory: {error}"),
                            }
                        })?;
                    }
                }
            }
            VeloxDatabase::open(path).map_err(map_storage_error)
        })
        .await
        .map_err(|error| FfiLibraryError::Storage {
            detail: format!("database task failed: {error}"),
        })??;
        let db = Arc::new(db);
        let notifier = LibraryNotifier::spawn(listener);
        let weak = Arc::downgrade(&notifier);
        db.set_revision_listener(Some(Arc::new(move |revision| {
            if let Some(notifier) = weak.upgrade() {
                notifier.notify(revision);
            }
        })));
        Ok(Arc::new(Self {
            db,
            notifier: Some(notifier),
            runtime: None,
        }))
    }

    /// Returns one page of library movies and shows with total count and
    /// revision.
    pub async fn get_library_page(
        &self,
        query: FfiLibraryQuery,
    ) -> Result<FfiLibraryPage, FfiLibraryError> {
        let query: velox_model::library::LibraryQuery = query.into();
        self.run(move |db| {
            db.get_library_page(&query)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns counts for every library filter dimension.
    pub async fn get_library_facets(&self) -> Result<FfiLibraryFacets, FfiLibraryError> {
        self.run(|db| {
            db.get_library_facets()
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns in-progress movies, standalone files and next-up show episodes.
    pub async fn get_continue_watching(
        &self,
        limit: u32,
    ) -> Result<Vec<FfiContinueWatchingItem>, FfiLibraryError> {
        self.run(move |db| {
            db.get_continue_watching(limit as usize)
                .map(|items| items.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns recently added movies and shows.
    pub async fn get_recently_added(
        &self,
        limit: u32,
    ) -> Result<Vec<FfiLibraryItem>, FfiLibraryError> {
        self.run(move |db| {
            db.get_recently_added(limit as usize)
                .map(|items| items.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns items added more than `days` days ago that were never played.
    pub async fn get_long_unwatched(
        &self,
        days: u32,
        limit: u32,
    ) -> Result<Vec<FfiLibraryItem>, FfiLibraryError> {
        self.run(move |db| {
            db.get_long_unwatched(days, limit as usize)
                .map(|items| items.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Takes the next place in line for [`Self::search`]. Every search asked
    /// for before is superseded from this moment. It does not suspend, so the
    /// places follow the order of the calls.
    pub fn begin_search(&self) -> Arc<FfiSearchTicket> {
        Arc::new(FfiSearchTicket(self.db.begin_search()))
    }

    /// Searches folders, movies, shows, episodes, video files and people.
    /// Fails with [`FfiLibraryError::Superseded`] once a later ticket is taken.
    pub async fn search(
        &self,
        ticket: Arc<FfiSearchTicket>,
        text: String,
        scope: Option<FfiSearchScope>,
        limit: u32,
    ) -> Result<FfiSearchResults, FfiLibraryError> {
        let query = velox_model::library::SearchQuery {
            text,
            scope: scope.map(Into::into),
            limit: limit as usize,
        };
        self.run(move |db| {
            db.search(ticket.0, &query)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// The visible movies and shows a person is credited in, newest first.
    pub async fn person_works(
        &self,
        person_id: u64,
    ) -> Result<Vec<FfiSearchMedia>, FfiLibraryError> {
        self.run(move |db| {
            db.person_works(person_id)
                .map(|items| items.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns movie detail with versions, credits, artwork and play action.
    pub async fn get_movie_detail(&self, movie_id: u64) -> Result<FfiMovieDetail, FfiLibraryError> {
        self.run(move |db| {
            db.get_movie_detail(movie_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Returns show detail with seasons, episodes, credits, artwork and
    /// next-up action.
    pub async fn get_show_detail(&self, show_id: u64) -> Result<FfiShowDetail, FfiLibraryError> {
        self.run(move |db| {
            db.get_show_detail(show_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Returns the previous and next playable episodes around an episode.
    pub async fn get_adjacent_episodes(
        &self,
        episode_id: u64,
        file_id: Option<u64>,
    ) -> Result<FfiAdjacentEpisodes, FfiLibraryError> {
        self.run(move |db| {
            db.get_adjacent_episodes(episode_id, file_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Returns movies, shows, episodes and files that still need matching.
    pub async fn get_unmatched_media(&self) -> Result<FfiUnmatchedItems, FfiLibraryError> {
        self.run(|db| {
            db.get_unmatched_media()
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }
    /// Returns complete information about one file, including tracks and
    /// source availability.
    pub async fn get_file_detail(&self, file_id: u64) -> Result<FfiFileDetail, FfiLibraryError> {
        self.run(move |db| {
            db.get_file_detail(file_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Saves the single pause frame for a file and returns the previous local
    /// path when it changed.
    pub async fn save_pause_frame(
        &self,
        file_id: u64,
        local_path: String,
        width: Option<u32>,
        height: Option<u32>,
        size_bytes: u64,
    ) -> Result<Option<String>, FfiLibraryError> {
        self.run(move |db| {
            db.save_pause_frame(file_id, &local_path, width, height, size_bytes)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns the pause frame for a file, if one exists.
    pub async fn get_file_pause_frame(
        &self,
        file_id: u64,
    ) -> Result<Option<FfiImageRecord>, FfiLibraryError> {
        self.run(move |db| {
            db.get_file_pause_frame(file_id)
                .map(|record| record.map(Into::into))
                .map_err(map_storage_error)
        })
        .await
    }

    /// Lists known files directly inside a folder with match and progress
    /// information.
    pub async fn list_folder(
        &self,
        source_id: u64,
        folder: String,
    ) -> Result<Vec<FfiFolderFile>, FfiLibraryError> {
        self.run(move |db| {
            db.list_folder(source_id, &folder)
                .map(|files| files.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Lists active sources in display order.
    pub async fn list_sources(&self) -> Result<Vec<FfiSource>, FfiLibraryError> {
        self.run(|db| {
            db.list_sources()
                .map(|sources| sources.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns one active source.
    pub async fn get_source(&self, source_id: u64) -> Result<FfiSource, FfiLibraryError> {
        self.run(move |db| {
            db.get_source(source_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Marks a movie watched or clears its playback states.
    pub async fn mark_movie_watched(
        &self,
        movie_id: u64,
        watched: bool,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            if db.get_movie(movie_id).map_err(map_storage_error)?.is_none() {
                return Err(FfiLibraryError::NotFound);
            }
            db.mark_movie_watched(movie_id, watched)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Marks a show watched or clears its playback states.
    pub async fn mark_show_watched(
        &self,
        show_id: u64,
        watched: bool,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            if db.get_show(show_id).map_err(map_storage_error)?.is_none() {
                return Err(FfiLibraryError::NotFound);
            }
            db.mark_show_watched(show_id, watched)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Marks every episode in a season watched or clears its playback states.
    pub async fn mark_season_watched(
        &self,
        show_id: u64,
        season_number: u32,
        watched: bool,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            if db.get_show(show_id).map_err(map_storage_error)?.is_none() {
                return Err(FfiLibraryError::NotFound);
            }
            db.mark_season_watched(show_id, season_number, watched)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Marks an episode watched or clears its playback states.
    pub async fn mark_episode_watched(
        &self,
        episode_id: u64,
        watched: bool,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            if db
                .get_episode(episode_id)
                .map_err(map_storage_error)?
                .is_none()
            {
                return Err(FfiLibraryError::NotFound);
            }
            db.mark_episode_watched(episode_id, watched)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Marks regular episodes before the given episode watched without
    /// touching shared files that also belong to the target or later episodes.
    pub async fn mark_episodes_before_watched(
        &self,
        show_id: u64,
        season_number: u32,
        episode_number: u32,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            if db.get_show(show_id).map_err(map_storage_error)?.is_none() {
                return Err(FfiLibraryError::NotFound);
            }
            db.mark_episodes_before_watched(show_id, season_number, episode_number)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Restores the exact playback states recorded by a watched-mark call.
    pub async fn undo_watched_change(
        &self,
        change: FfiWatchedChange,
    ) -> Result<(), FfiLibraryError> {
        let change: velox_model::library::WatchedChange = change.into();
        self.run(move |db| db.undo_watched_change(&change).map_err(map_storage_error))
            .await
    }

    /// Creates a source and returns it.
    pub async fn create_source(&self, input: FfiSourceInput) -> Result<FfiSource, FfiLibraryError> {
        let input: velox_model::library::SourceInput = input.into();
        self.run(move |db| {
            db.create_source(&input)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Updates an existing source and returns the stored source.
    pub async fn update_source(
        &self,
        source_id: u64,
        input: FfiSourceInput,
    ) -> Result<FfiSource, FfiLibraryError> {
        let input: velox_model::library::SourceInput = input.into();
        self.run(move |db| {
            db.update_source(source_id, &input)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Removes a source without deleting its files or progress and returns
    /// the removed source info, including its previous credential reference.
    pub async fn remove_source(&self, source_id: u64) -> Result<FfiRemovedSource, FfiLibraryError> {
        self.run(move |db| {
            db.remove_source(source_id)
                .map_err(map_storage_error)?
                .map(Into::into)
                .ok_or(FfiLibraryError::NotFound)
        })
        .await
    }

    /// Permanently deletes a previously removed source and its orphaned data.
    pub async fn purge_source(&self, source_id: u64) -> Result<bool, FfiLibraryError> {
        self.run(move |db| db.purge_source(source_id).map_err(map_storage_error))
            .await
    }

    /// Reorders active sources; ids not listed keep their relative order after
    /// the listed ones.
    pub async fn reorder_sources(&self, ordered_ids: Vec<u64>) -> Result<(), FfiLibraryError> {
        self.run(move |db| db.reorder_sources(&ordered_ids).map_err(map_storage_error))
            .await
    }

    /// Sets whether a source is currently online and returns whether it
    /// changed.
    pub async fn set_source_available(
        &self,
        source_id: u64,
        available: bool,
    ) -> Result<bool, FfiLibraryError> {
        self.run(move |db| {
            if db
                .get_source(source_id)
                .map_err(map_storage_error)?
                .is_none()
            {
                return Err(FfiLibraryError::NotFound);
            }
            db.set_source_available(source_id, available)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Registers a file by source and locator without scanning and returns its
    /// file id, creating a placeholder when needed.
    pub async fn register_file(
        &self,
        source_id: u64,
        locator: String,
    ) -> Result<u64, FfiLibraryError> {
        self.run(move |db| {
            db.register_file(source_id, &locator)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Lists folder inclusion rules for a source.
    pub async fn list_library_folders(
        &self,
        source_id: u64,
    ) -> Result<Vec<FfiLibraryFolderRule>, FfiLibraryError> {
        self.run(move |db| {
            db.list_library_folders(source_id)
                .map(|rules| rules.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Replaces all folder inclusion rules for a source and updates library
    /// membership.
    pub async fn set_library_folders(
        &self,
        source_id: u64,
        rules: Vec<FfiLibraryFolderRule>,
    ) -> Result<(), FfiLibraryError> {
        let rules: Vec<velox_model::library::LibraryFolderRule> =
            rules.into_iter().map(Into::into).collect();
        self.run(move |db| {
            db.set_library_folders(source_id, &rules)
                .and_then(|()| velox_library::sync_local_artwork(db, source_id).map(|_| ()))
                .map_err(map_storage_error)
        })
        .await
    }

    /// Sets one folder rule, replacing more specific rules below that folder.
    pub async fn set_folder_in_library(
        &self,
        source_id: u64,
        path: String,
        included: bool,
        kind: FfiFolderKind,
    ) -> Result<(), FfiLibraryError> {
        let kind: velox_model::library::FolderKind = kind.into();
        self.run(move |db| {
            db.set_folder_in_library(source_id, &path, included, kind)
                .and_then(|()| velox_library::sync_local_artwork(db, source_id).map(|_| ()))
                .map_err(map_storage_error)
        })
        .await
    }

    /// Returns the effective rule for a folder path.
    pub async fn effective_folder_rule(
        &self,
        source_id: u64,
        path: String,
    ) -> Result<FfiLibraryFolderRule, FfiLibraryError> {
        self.run(move |db| {
            db.effective_folder_rule(source_id, &path)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }

    /// Pins a folder to the sidebar.
    pub async fn pin_folder(&self, source_id: u64, path: String) -> Result<(), FfiLibraryError> {
        self.run(move |db| db.pin_folder(source_id, &path).map_err(map_storage_error))
            .await
    }

    /// Unpins a folder and returns whether it was pinned.
    pub async fn unpin_folder(
        &self,
        source_id: u64,
        path: String,
    ) -> Result<bool, FfiLibraryError> {
        self.run(move |db| db.unpin_folder(source_id, &path).map_err(map_storage_error))
            .await
    }

    /// Lists pinned folders ordered by pin order.
    pub async fn list_pinned_folders(&self) -> Result<Vec<FfiPinnedFolder>, FfiLibraryError> {
        self.run(|db| {
            db.list_pinned_folders()
                .map(|folders| folders.into_iter().map(Into::into).collect())
                .map_err(map_storage_error)
        })
        .await
    }

    /// Stores a string setting.
    pub async fn set_setting(&self, key: String, value: String) -> Result<(), FfiLibraryError> {
        self.run(move |db| db.set_setting(&key, &value).map_err(map_storage_error))
            .await
    }

    /// Reads a string setting.
    pub async fn get_setting(&self, key: String) -> Result<Option<String>, FfiLibraryError> {
        self.run(move |db| db.get_setting(&key).map_err(map_storage_error))
            .await
    }

    /// Deletes a setting and returns whether it existed.
    pub async fn delete_setting(&self, key: String) -> Result<bool, FfiLibraryError> {
        self.run(move |db| db.delete_setting(&key).map_err(map_storage_error))
            .await
    }

    /// Deletes pause frames for finished or unstarted files, keeps the most
    /// recent `max` remaining frames, and returns local paths to remove.
    pub async fn prune_pause_frames(&self, max: u32) -> Result<Vec<String>, FfiLibraryError> {
        self.run(move |db| {
            db.prune_pause_frames(max as usize)
                .map_err(map_storage_error)
        })
        .await
    }
}

#[cfg(test)]
mod tests;
