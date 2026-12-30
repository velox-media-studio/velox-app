//! Saved sources: list, browse and change them.

use std::sync::Arc;

use velox_model::library::Source;
use velox_model::library::{LibraryFilter, LibraryQuery};
use velox_sources::{ConnectionUpdate, Secret, SourceOptions, SourceState};

use super::connect::FfiConnectAttempt;
use super::cursor::{cancellable, FfiCancel, FfiFolderCursor, FfiSummaryCursor};
use super::errors::FfiSourceError;
use super::types::{
    folder_query, FfiConnectionUpdate, FfiFolderOrder, FfiFolderSuggestions, FfiSourceDraft,
    FfiSourceInfo, FfiSourceStatus,
};
use super::{scan, CoreShared};

/// Operations on sources.
#[derive(uniffi::Object)]
pub struct FfiSources {
    pub(crate) core: Arc<CoreShared>,
}

async fn describe(core: &CoreShared, source: Source) -> Result<FfiSourceInfo, FfiSourceError> {
    let status = core.manager.source_status(source.id).await?;
    let db = Arc::clone(&core.db);
    let id = source.id;
    let count = tokio::task::spawn_blocking(move || {
        // Only the total is wanted, so ask for the smallest page.
        db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                source_id: Some(id),
                ..LibraryFilter::default()
            },
            limit: 1,
            ..LibraryQuery::default()
        })
        .map(|page| page.total)
    })
    .await
    .map_err(|_| FfiSourceError::Storage)??;
    let options = SourceOptions::from_json_str(&source.options);
    let (state, last_connected) = match status {
        Some(status) => (status.state, status.last_connected_at_epoch_sec),
        None => (SourceState::Unknown, source.last_connected_at_epoch_sec),
    };
    Ok(FfiSourceInfo {
        id,
        kind: source.kind.into(),
        name: source.name,
        display_address: source.address,
        username: options.username,
        state: state.into(),
        last_connected_at_epoch_sec: last_connected,
        last_scan_at_epoch_sec: source.last_scan_at_epoch_sec,
        last_scan_result: source.last_scan_status.map(Into::into),
        library_item_count: count,
        check_on_open: options.check_on_open,
    })
}

async fn load(core: &CoreShared, source_id: u64) -> Result<Source, FfiSourceError> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || db.get_source(source_id))
        .await
        .map_err(|_| FfiSourceError::Storage)??
        .ok_or(FfiSourceError::NotFound)
}

pub(crate) async fn source_info(
    core: &CoreShared,
    source_id: u64,
) -> Result<FfiSourceInfo, FfiSourceError> {
    let source = load(core, source_id).await?;
    describe(core, source).await
}

impl FfiSources {
    async fn check_now(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiSourceStatus, FfiSourceError> {
        let core = Arc::clone(&self.core);
        cancellable(&self.core, cancel, async move {
            // Its own task: a check is shared between callers, so cancelling
            // only stops waiting for it.
            tokio::spawn(async move { core.manager.check(source_id, true).await })
                .await
                .map_err(|_| FfiSourceError::Other)?
                .map(Into::into)
                .map_err(Into::into)
        })
        .await
    }
}

#[uniffi::export]
impl FfiSources {
    /// Saved sources in display order.
    pub async fn list(&self) -> Result<Vec<FfiSourceInfo>, FfiSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                let db = Arc::clone(&core.db);
                let sources = tokio::task::spawn_blocking(move || db.list_sources())
                    .await
                    .map_err(|_| FfiSourceError::Storage)??;
                let mut result = Vec::with_capacity(sources.len());
                for source in sources {
                    result.push(describe(&core, source).await?);
                }
                Ok(result)
            })
            .await
    }

    /// Starts connecting to a new source.
    pub fn start_connect(&self, draft: FfiSourceDraft) -> Arc<FfiConnectAttempt> {
        FfiConnectAttempt::start(Arc::clone(&self.core), draft)
    }

    /// Lists a folder of a saved source. Offline sources give the last listing
    /// that was read.
    pub fn open_folder(
        &self,
        source_id: u64,
        path: String,
        order: FfiFolderOrder,
        show_all: bool,
    ) -> Arc<FfiFolderCursor> {
        let core = Arc::clone(&self.core);
        let query = folder_query(order, show_all);
        FfiFolderCursor::new(Arc::clone(&self.core), async move {
            core.manager.open_folder(source_id, &path, query).await
        })
    }

    /// Counts the contents of some folders.
    pub fn summarize(&self, source_id: u64, paths: Vec<String>) -> Arc<FfiSummaryCursor> {
        let core = Arc::clone(&self.core);
        FfiSummaryCursor::new(Arc::clone(&self.core), async move {
            core.manager.summarize(source_id, paths).await
        })
    }

    pub async fn suggest_folders(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiFolderSuggestions, FfiSourceError> {
        let core = Arc::clone(&self.core);
        cancellable(&self.core, cancel, async move {
            Ok(core.manager.suggest_folders(source_id).await?.into())
        })
        .await
    }

    /// Contacts the source and reports how that went.
    pub async fn check(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiSourceStatus, FfiSourceError> {
        self.check_now(source_id, cancel).await
    }

    /// The user asked to try again, for example after unlocking the server.
    pub async fn reconnect(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiSourceStatus, FfiSourceError> {
        self.check_now(source_id, cancel).await
    }

    pub async fn rename(&self, source_id: u64, name: String) -> Result<(), FfiSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                core.manager.rename_source(source_id, &name).await?;
                Ok(())
            })
            .await
    }

    /// Verifies and then saves a new address or login. Cancelling while it
    /// connects changes nothing; cancelling later may still save.
    pub async fn update_connection(
        &self,
        source_id: u64,
        update: FfiConnectionUpdate,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<(), FfiSourceError> {
        let core = Arc::clone(&self.core);
        let update = ConnectionUpdate {
            address: update.address,
            username: update.username,
            password: update.password.map(Secret::new),
            clear_password: update.clear_password,
            domain: update.domain,
            trusted_fingerprint: update.trusted_certificate,
        };
        cancellable(&self.core, cancel, async move {
            core.manager.update_connection(source_id, update).await?;
            Ok(())
        })
        .await
    }

    /// Records the certificate the user confirmed. Call `check` afterwards.
    pub async fn trust_certificate(
        &self,
        source_id: u64,
        sha256: String,
    ) -> Result<(), FfiSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                core.manager.trust_certificate(source_id, &sha256).await?;
                Ok(())
            })
            .await
    }

    pub async fn set_check_on_open(
        &self,
        source_id: u64,
        check_on_open: bool,
    ) -> Result<(), FfiSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                core.manager
                    .set_check_on_open(source_id, check_on_open)
                    .await?;
                if check_on_open {
                    tokio::spawn(scan::consider_auto(core, source_id));
                }
                Ok(())
            })
            .await
    }

    /// Removes the source and its password. Files and watch progress stay in
    /// the database in case it is added again.
    pub async fn remove(&self, source_id: u64) -> Result<(), FfiSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                core.manager.remove_source(source_id).await?;
                scan::forget(&core, source_id);
                // The source is gone either way; a leftover file is cleaned
                // up later.
                let _ = core.images.remove_unused().await;
                Ok(())
            })
            .await
    }
}
