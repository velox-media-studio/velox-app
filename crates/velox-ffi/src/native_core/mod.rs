//! Thin UniFFI facade over `velox-core`.
//!
//! See `docs/design/native-core.md`.

pub mod connect;
pub mod cursor;
pub mod errors;
pub mod events;
pub mod images;
pub mod matching;
pub mod platform;
pub mod playback;
pub mod queue;
pub mod sources;
pub mod sync;
pub mod types;

pub use errors::{FfiAddressProblem, FfiCertificate, FfiCoreError, FfiSourceError};
pub use events::FfiCoreListener;
pub use matching::{
    FfiCandidate, FfiCurrentFile, FfiCurrentMatch, FfiCustomFilm, FfiEpisodeEdit, FfiEpisodeRow,
    FfiEpisodeTable, FfiKeyCheck, FfiMatchError, FfiMatchKind, FfiMatching, FfiPosterRequest,
    FfiReviewFile, FfiReviewItem, FfiReviewList, FfiReviewReason, FfiRowProblem, FfiSearchOutcome,
    FfiSeasonCount,
};
pub use platform::{
    FfiLocalRoot, FfiLocalRootError, FfiLocalRoots, FfiSecretStore, FfiSecretStoreError,
};
pub use queue::{
    FfiAfterPlayback, FfiOpenError, FfiOpenErrorCategory, FfiPlayTarget, FfiPlaysOnItsOwn,
    FfiQueueContents, FfiQueueItem, FfiQueueItemKind, FfiQueueMode, FfiQueueState, FfiSleepTimer,
};
pub use sources::FfiSources;
pub use sync::{
    FfiSentRecord, FfiStoredRecord, FfiSync, FfiSyncDevice, FfiSyncListener, FfiSyncOutcome,
    FfiSyncRecord, FfiSyncSetting, FfiSyncSummary, FfiSyncSwitches, FfiSyncedCredential,
};
#[cfg(test)]
use types::folder_query;
pub use types::{
    FfiConnectionUpdate, FfiCoreConfig, FfiDraftInfo, FfiFileCategory, FfiFolderEntry,
    FfiFolderOrder, FfiFolderSelection, FfiFolderSnapshot, FfiFolderSortField,
    FfiFolderSuggestions, FfiFolderSummary, FfiMetadataStatus, FfiRefreshProblem, FfiScanFailure,
    FfiScanPhase, FfiScanState, FfiSourceDraft, FfiSourceInfo, FfiSourceState, FfiSourceStatus,
    FfiSuggestedFolder,
};

use std::sync::Arc;
use std::time::Duration;

use velox_core::{CoreConfig, VeloxCore, RESCAN_AFTER};

use crate::library::FfiLibrary;
use events::ListenerAdapter;
use platform::{LocalRootsAdapter, SecretStoreAdapter};

/// The app's one core object. Keep it alive for as long as the app uses
/// anything obtained from it.
#[derive(uniffi::Object)]
pub struct FfiCore {
    pub(crate) inner: Arc<VeloxCore>,
    library: Arc<FfiLibrary>,
    sources: Arc<FfiSources>,
    matching: Arc<FfiMatching>,
    sync_hub: Arc<sync::SyncHub>,
}

impl FfiCore {
    #[cfg(test)]
    async fn open_with(
        config: FfiCoreConfig,
        secret_store: Box<dyn FfiSecretStore>,
        local_roots: Box<dyn FfiLocalRoots>,
        listener: Box<dyn FfiCoreListener>,
        rescan_after: Duration,
    ) -> Result<Arc<Self>, FfiCoreError> {
        Self::open_inner(config, secret_store, local_roots, listener, rescan_after).await
    }

    async fn open_inner(
        config: FfiCoreConfig,
        secret_store: Box<dyn FfiSecretStore>,
        local_roots: Box<dyn FfiLocalRoots>,
        listener: Box<dyn FfiCoreListener>,
        rescan_after: Duration,
    ) -> Result<Arc<Self>, FfiCoreError> {
        let inner = VeloxCore::open_with(
            CoreConfig {
                database_path: config.database_path,
                cache_dir: config.cache_dir,
                language: config.language,
                library_from_names: config.library_from_names,
            },
            Arc::new(SecretStoreAdapter(secret_store)),
            Arc::new(LocalRootsAdapter(Arc::from(local_roots))),
            Box::new(ListenerAdapter(listener)),
            rescan_after,
        )
        .await?;
        let sync_hub = Arc::new(sync::SyncHub::new(Arc::clone(inner.db())));
        Ok(Arc::new(Self {
            library: FfiLibrary::shared(Arc::clone(inner.db()), inner.runtime_handle().clone()),
            sources: Arc::new(FfiSources {
                inner: inner.sources(),
            }),
            matching: FfiMatching::new(Arc::clone(&inner)),
            sync_hub,
            inner,
        }))
    }
}

#[uniffi::export]
impl FfiCore {
    /// Opens the database, creating it if needed, and starts checking the
    /// sources that are checked on open. The app starts in the foreground.
    #[uniffi::constructor]
    pub async fn open(
        config: FfiCoreConfig,
        secret_store: Box<dyn FfiSecretStore>,
        local_roots: Box<dyn FfiLocalRoots>,
        listener: Box<dyn FfiCoreListener>,
    ) -> Result<Arc<Self>, FfiCoreError> {
        Self::open_inner(config, secret_store, local_roots, listener, RESCAN_AFTER).await
    }

    /// The library over the same database.
    pub fn library(&self) -> Arc<FfiLibrary> {
        Arc::clone(&self.library)
    }

    pub fn sources(&self) -> Arc<FfiSources> {
        Arc::clone(&self.sources)
    }

    pub fn sync(&self) -> Arc<FfiSync> {
        Arc::new(FfiSync {
            core: Arc::clone(&self.inner),
            sync: Arc::clone(&self.sync_hub),
        })
    }

    /// Tell the core when the app enters or leaves the foreground. Nothing
    /// starts by itself in the background.
    pub fn set_foreground(&self, foreground: bool) {
        self.inner.set_foreground(foreground);
    }

    pub fn on_network_changed(&self) {
        self.inner.on_network_changed();
    }

    /// Sets or clears the metadata service key. The core does not store it.
    pub fn set_metadata_key(&self, key: Option<String>) -> Result<(), FfiCoreError> {
        Ok(self.inner.set_metadata_key(key)?)
    }

    /// Scans a source, or one folder of it. Progress arrives on the listener.
    pub fn start_scan(&self, source_id: u64, path: Option<String>) -> Result<(), FfiSourceError> {
        Ok(self.inner.start_scan(source_id, path)?)
    }

    /// Cancels the running and queued scans of a source.
    pub fn cancel_scan(&self, source_id: u64) {
        self.inner.cancel_scan(source_id);
    }

    /// The latest scan state of every source scanned since opening.
    pub fn scan_states(&self) -> Vec<FfiScanState> {
        self.inner
            .scan_states()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// Reads these files before the others: their resolution, HDR format,
    /// codecs, sound, length and tracks. For what a page is showing. Returns
    /// at once; the results arrive as library changes. Files already read are
    /// ignored, and the newest call goes first.
    pub fn read_media_info(&self, file_ids: Vec<u64>) {
        self.inner.read_media_info(file_ids);
    }

    /// Tell the core when the network is one the user pays by the byte for.
    /// Only the files asked for with `read_media_info` are then read from
    /// servers. Local folders are read as usual.
    pub fn set_network_metered(&self, metered: bool) {
        self.inner.set_network_metered(metered);
    }

    /// Cancels everything and stops callbacks. Returns at once; later calls
    /// fail with `Closed`. Releasing the object does the same. Not called
    /// `close`, which Kotlin already has on every object to release it.
    pub fn shutdown(&self) {
        self.sync_hub.stop();
        self.inner.shutdown();
    }
}

impl Drop for FfiCore {
    fn drop(&mut self) {
        self.sync_hub.stop();
        self.inner.shutdown();
    }
}

#[cfg(test)]
mod tests;
