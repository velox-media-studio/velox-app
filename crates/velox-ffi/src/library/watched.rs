//! Watched marks for files picked from a folder listing.

use super::{map_storage_error, FfiLibrary, FfiLibraryError, FfiWatchedChange};

#[uniffi::export]
impl FfiLibrary {
    /// Marks files of a source watched or clears their play states, whether or
    /// not they were recognized. Files not seen before are registered but stay
    /// outside the library. The result undoes the whole call.
    pub async fn mark_files_watched(
        &self,
        source_id: u64,
        paths: Vec<String>,
        watched: bool,
    ) -> Result<FfiWatchedChange, FfiLibraryError> {
        self.run(move |db| {
            db.mark_paths_watched(source_id, &paths, watched)
                .map(Into::into)
                .map_err(map_storage_error)
        })
        .await
    }
}
