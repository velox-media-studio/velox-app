//! Saved sources and source connection orchestration.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use velox_library::Pull;
use velox_model::library::{LibraryFilter, LibraryQuery, ScanStatus, Source, SourceKind};
use velox_sources::ServerProblem;
use velox_sources::{
    ConnectionUpdate, Draft, DraftConnection, FolderQuery, FolderSelection, FolderSuggestions,
    SourceOptions, SourceState, SourceStatusInfo,
};

use crate::cursor::{cancellable, CoreFolderCursor, CoreSummaryCursor};
use crate::error::CoreSourceError;
use crate::{scan, VeloxCore};

/// A saved source. Passwords are never included.
#[derive(Debug, Clone)]
pub struct SourceInfo {
    pub id: u64,
    pub kind: SourceKind,
    pub name: String,
    /// Canonical address. For local sources this is the app's opaque address.
    pub display_address: String,
    pub username: Option<String>,
    pub state: SourceState,
    pub last_connected_at_epoch_sec: Option<i64>,
    pub last_scan_at_epoch_sec: Option<i64>,
    pub last_scan_result: Option<ScanStatus>,
    /// Movies and shows from this source in the library.
    pub library_item_count: u64,
    /// Scan for new media each time the source comes online.
    pub check_on_open: bool,
}

/// What a successful connection found, before anything is saved.
#[derive(Debug, Clone)]
pub struct DraftInfo {
    pub canonical_address: String,
    /// The connection is not encrypted.
    pub unencrypted: bool,
    /// Set when this address is already saved.
    pub existing_source_id: Option<u64>,
    pub suggested_name: Option<String>,
    pub username: Option<String>,
}

type ConnectOutcome = Option<Result<Arc<CoreDraftConnection>, CoreSourceError>>;

/// A connection attempt in progress. Dropping it cancels the attempt.
pub struct CoreConnectAttempt {
    problem: Arc<std::sync::Mutex<Option<ServerProblem>>>,
    outcome: watch::Receiver<ConnectOutcome>,
    cancel: CancellationToken,
}

impl CoreConnectAttempt {
    pub(crate) fn start(core: Arc<VeloxCore>, draft: Draft) -> Self {
        let cancel = core.shutdown.child_token();
        let (sender, outcome) = watch::channel(None);
        let token = cancel.clone();
        let problem = Arc::new(std::sync::Mutex::new(None));
        let found = Arc::clone(&problem);
        let handle = core.handle.clone();
        handle.spawn(async move {
            let result = core
                .manager
                .connect_with_cancel(draft, token)
                .await
                .map(|connection| {
                    Arc::new(CoreDraftConnection {
                        core: Arc::clone(&core),
                        connection: Arc::new(connection),
                    })
                })
                .map_err(|error| {
                    if let velox_sources::SourceError::Server(problem) = &error {
                        *found.lock().unwrap_or_else(|held| held.into_inner()) =
                            Some(problem.clone());
                    }
                    CoreSourceError::from(error)
                });
            sender.send_replace(Some(result));
        });
        Self {
            outcome,
            cancel,
            problem,
        }
    }

    /// More about why a media server attempt failed, once `result` has.
    pub fn server_failure(&self) -> Option<ServerProblem> {
        self.problem
            .lock()
            .unwrap_or_else(|held| held.into_inner())
            .clone()
    }

    /// Waits for the connection. May be called again for the same answer.
    pub async fn result(&self) -> Result<Arc<CoreDraftConnection>, CoreSourceError> {
        let mut outcome = self.outcome.clone();
        let value = outcome
            .wait_for(Option::is_some)
            .await
            .map_err(|_| CoreSourceError::Closed)?;
        value.clone().unwrap_or(Err(CoreSourceError::Closed))
    }

    /// Stops the attempt; `result` then returns `Cancelled`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for CoreConnectAttempt {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A working connection that is not saved yet.
pub struct CoreDraftConnection {
    core: Arc<VeloxCore>,
    connection: Arc<DraftConnection>,
}

impl CoreDraftConnection {
    /// What was found, which for a media server may not be what was asked for.
    pub fn kind(&self) -> SourceKind {
        self.connection.kind()
    }

    pub fn info(&self) -> DraftInfo {
        DraftInfo {
            canonical_address: self.connection.canonical_address().to_string(),
            unencrypted: self.connection.is_unencrypted(),
            existing_source_id: self.connection.existing_source_id(),
            suggested_name: self.connection.suggested_name(),
            username: self.connection.username().map(str::to_string),
        }
    }

    pub fn open_folder(&self, path: String, query: FolderQuery) -> CoreFolderCursor {
        let connection = Arc::clone(&self.connection);
        CoreFolderCursor::new(Arc::clone(&self.core), async move {
            connection.open_folder(&path, query).await
        })
    }

    pub fn summarize(&self, paths: Vec<String>) -> CoreSummaryCursor {
        let connection = Arc::clone(&self.connection);
        CoreSummaryCursor::new(Arc::clone(&self.core), async move {
            Ok(connection.summarize(paths).await)
        })
    }

    pub async fn suggest_folders(
        &self,
        cancel: Option<CancellationToken>,
    ) -> Result<FolderSuggestions, CoreSourceError> {
        let connection = Arc::clone(&self.connection);
        cancellable(&self.core, cancel, async move {
            Ok(connection.suggest_folders().await)
        })
        .await
    }

    /// Saves the source. When folders are selected their scan starts at once.
    pub async fn save(
        &self,
        name: String,
        check_on_open: bool,
        selections: Vec<FolderSelection>,
    ) -> Result<SourceInfo, CoreSourceError> {
        let connection = Arc::clone(&self.connection);
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                let source = connection.save(&name, check_on_open, &selections).await?;
                if !selections.is_empty() {
                    scan::request(&core, source.id, None);
                }
                source_info(&core, source.id).await
            })
            .await
    }
}

/// Operations on saved sources.
#[derive(Clone)]
pub struct CoreSources {
    core: Arc<VeloxCore>,
}

impl CoreSources {
    pub(crate) fn new(core: Arc<VeloxCore>) -> Self {
        Self { core }
    }

    /// Saved sources in display order.
    pub async fn list(&self) -> Result<Vec<SourceInfo>, CoreSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                let db = Arc::clone(&core.db);
                let sources = tokio::task::spawn_blocking(move || db.list_sources())
                    .await
                    .map_err(|_| CoreSourceError::Storage)??;
                let mut result = Vec::with_capacity(sources.len());
                for source in sources {
                    result.push(describe(&core, source).await?);
                }
                Ok(result)
            })
            .await
    }

    /// More about why a saved media server source failed.
    pub fn server_failure(&self, source_id: u64) -> Option<ServerProblem> {
        self.core.manager.server_problem(source_id)
    }

    /// More about why the last change of a source's connection failed.
    pub fn edit_failure(&self, source_id: u64) -> Option<ServerProblem> {
        self.core.manager.edit_problem(source_id)
    }

    /// The name media servers list this device under, such as "iPad".
    pub fn set_device_name(&self, name: &str) {
        self.core.manager.set_device_name(name);
    }

    /// Starts connecting to a new source.
    pub fn start_connect(&self, draft: Draft) -> CoreConnectAttempt {
        CoreConnectAttempt::start(Arc::clone(&self.core), draft)
    }

    /// Lists a folder of a saved source.
    pub fn open_folder(
        &self,
        source_id: u64,
        path: String,
        query: FolderQuery,
    ) -> CoreFolderCursor {
        let core = Arc::clone(&self.core);
        CoreFolderCursor::new(Arc::clone(&self.core), async move {
            core.manager.open_folder(source_id, &path, query).await
        })
    }

    /// Counts the contents of some folders.
    pub fn summarize(&self, source_id: u64, paths: Vec<String>) -> CoreSummaryCursor {
        let core = Arc::clone(&self.core);
        CoreSummaryCursor::new(Arc::clone(&self.core), async move {
            core.manager.summarize(source_id, paths).await
        })
    }

    pub async fn suggest_folders(
        &self,
        source_id: u64,
        cancel: Option<CancellationToken>,
    ) -> Result<FolderSuggestions, CoreSourceError> {
        let core = Arc::clone(&self.core);
        cancellable(&self.core, cancel, async move {
            Ok(core.manager.suggest_folders(source_id).await?)
        })
        .await
    }

    /// Contacts the source and reports how that went.
    pub async fn check(
        &self,
        source_id: u64,
        cancel: Option<CancellationToken>,
    ) -> Result<SourceStatusInfo, CoreSourceError> {
        let core = Arc::clone(&self.core);
        cancellable(&self.core, cancel, async move {
            // Its own task: a check is shared between callers, so cancelling
            // only stops waiting for it.
            tokio::spawn(async move { core.manager.check(source_id, true).await })
                .await
                .map_err(|_| CoreSourceError::Other)?
                .map_err(Into::into)
        })
        .await
    }

    /// Retries connecting to a source.
    pub async fn reconnect(
        &self,
        source_id: u64,
        cancel: Option<CancellationToken>,
    ) -> Result<SourceStatusInfo, CoreSourceError> {
        self.check(source_id, cancel).await
    }

    pub async fn rename(&self, source_id: u64, name: String) -> Result<(), CoreSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                core.manager.rename_source(source_id, &name).await?;
                Ok(())
            })
            .await
    }

    pub async fn update_connection(
        &self,
        source_id: u64,
        update: ConnectionUpdate,
        cancel: Option<CancellationToken>,
    ) -> Result<(), CoreSourceError> {
        let core = Arc::clone(&self.core);
        cancellable(&self.core, cancel, async move {
            core.manager.update_connection(source_id, update).await?;
            Ok(())
        })
        .await
    }

    pub async fn trust_certificate(
        &self,
        source_id: u64,
        sha256: String,
    ) -> Result<(), CoreSourceError> {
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
    ) -> Result<(), CoreSourceError> {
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

    /// Removes the source and its password.
    pub async fn remove(&self, source_id: u64) -> Result<(), CoreSourceError> {
        let core = Arc::clone(&self.core);
        self.core
            .run(async move {
                // What is unsent goes with the source, so try to send it first.
                let flush = core
                    .server_progress
                    .sync_source(&core.manager, source_id, Pull::Never);
                let _ = tokio::time::timeout(Duration::from_secs(3), flush).await;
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

async fn describe(core: &VeloxCore, source: Source) -> Result<SourceInfo, CoreSourceError> {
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
    .map_err(|_| CoreSourceError::Storage)??;
    let options = SourceOptions::from_json_str(&source.options);
    let (state, last_connected) = match status {
        Some(status) => (status.state, status.last_connected_at_epoch_sec),
        None => (SourceState::Unknown, source.last_connected_at_epoch_sec),
    };
    Ok(SourceInfo {
        id,
        kind: source.kind,
        name: source.name,
        display_address: source.address,
        username: options.username,
        state,
        last_connected_at_epoch_sec: last_connected,
        last_scan_at_epoch_sec: source.last_scan_at_epoch_sec,
        last_scan_result: source.last_scan_status,
        library_item_count: count,
        check_on_open: options.check_on_open,
    })
}

async fn load(core: &VeloxCore, source_id: u64) -> Result<Source, CoreSourceError> {
    let db = Arc::clone(&core.db);
    tokio::task::spawn_blocking(move || db.get_source(source_id))
        .await
        .map_err(|_| CoreSourceError::Storage)??
        .ok_or(CoreSourceError::NotFound)
}

pub(crate) async fn source_info(
    core: &VeloxCore,
    source_id: u64,
) -> Result<SourceInfo, CoreSourceError> {
    let source = load(core, source_id).await?;
    describe(core, source).await
}
