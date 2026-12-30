//! Watched marks by file path, for files that nothing has recognized.

use velox_model::library::WatchedChange;

use crate::progress::mark_files;
use crate::sources::{register_file_on, require_source};
use crate::util::{now_epoch_sec, validate_relative_path};
use crate::{StorageError, VeloxDatabase};

impl VeloxDatabase {
    /// Marks files of a source watched or clears their play states, all or
    /// none. Files not seen before are registered outside the library.
    ///
    /// Blocking: performs synchronous SQLite I/O. Do not call from a UI thread.
    pub fn mark_paths_watched(
        &self,
        source_id: u64,
        locators: &[String],
        watched: bool,
    ) -> Result<WatchedChange, StorageError> {
        for locator in locators {
            validate_relative_path(locator, false)?;
        }
        let mut conn = self.write_conn()?;
        let tx = conn.transaction()?;
        require_source(&tx, source_id)?;
        let mut file_ids = Vec::with_capacity(locators.len());
        for locator in locators {
            file_ids.push(register_file_on(&tx, source_id, locator, 0, None)?);
        }
        let change = mark_files(&tx, &file_ids, watched, now_epoch_sec())?;
        tx.commit()?;
        Ok(change)
    }
}
