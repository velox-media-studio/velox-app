//! What playing one file needs from a source.

use std::path::PathBuf;
use std::sync::Arc;

use velox_model::library::SourceKind;
use velox_protocol::{path_segments, DirEntry};

use super::SourceManager;
use crate::backend::BackendSpec;
use crate::error::{AddressErrorCode, SourceError};
use crate::local::LocalRootGuard;

/// A file of a local source, with a folder grant of its own.
#[derive(Debug)]
pub struct LocalFile {
    /// The granted folder.
    pub root: PathBuf,
    pub path: PathBuf,
    /// Returns the grant when dropped. It does not depend on the source, so
    /// removing the source leaves it in place.
    pub guard: Option<LocalRootGuard>,
}

impl SourceManager {
    /// Grants a local file to a player that reads it directly. Returns `None`
    /// for sources that are not local folders.
    pub async fn local_file(
        &self,
        source_id: u64,
        path: &str,
    ) -> Result<Option<LocalFile>, SourceError> {
        let (_runtime, shared) = self.inner.acquire_fs(source_id).await?;
        if shared.real_path.is_none() {
            return Ok(None);
        }
        let segments = path_segments(path).map_err(|_| SourceError::InvalidAddress {
            code: AddressErrorCode::InvalidPath,
        })?;
        let source = crate::db_async::get_source(Arc::clone(&self.inner.db), source_id)
            .await?
            .ok_or(SourceError::SourceRemoved)?;
        let spec = BackendSpec {
            kind: SourceKind::Local,
            address: source.address,
            username: None,
            secret: None,
            domain: None,
            login_method: None,
            trusted_cert_fingerprints: Vec::new(),
            local_roots: Arc::clone(&self.inner.local_roots),
        };
        let factory = Arc::clone(&self.inner.factory);
        // Resolving a grant calls into the platform and may block.
        let built = tokio::task::spawn_blocking(move || factory.build(&spec))
            .await
            .map_err(|_| SourceError::Other)??;
        let root = built.real_path.ok_or(SourceError::Other)?;
        let mut full = root.clone();
        full.extend(segments);
        Ok(Some(LocalFile {
            root,
            path: full,
            guard: built.guard,
        }))
    }

    /// Metadata of one entry of a source.
    pub async fn stat(&self, source_id: u64, path: &str) -> Result<DirEntry, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        self.inner.ensure_active(&runtime).await?;
        self.file_system(source_id)
            .stat(path)
            .await
            .map_err(|error| self.map_protocol_for_source(source_id, error))
    }
}
