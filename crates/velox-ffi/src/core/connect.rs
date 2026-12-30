//! Adding a source: the connection attempt and the unsaved connection.

use std::sync::Arc;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use velox_sources::{Draft, DraftConnection, FolderSelection};

use super::cursor::{cancellable, FfiCancel, FfiFolderCursor, FfiSummaryCursor};
use super::errors::FfiSourceError;
use super::sources::source_info;
use super::types::{
    folder_query, source_kind, FfiDraftInfo, FfiFolderOrder, FfiFolderSelection,
    FfiFolderSuggestions, FfiSourceDraft, FfiSourceInfo,
};
use super::{scan, CoreShared};

type Outcome = Option<Result<Arc<FfiDraftConnection>, FfiSourceError>>;

/// A connection in progress.
#[derive(uniffi::Object)]
pub struct FfiConnectAttempt {
    outcome: watch::Receiver<Outcome>,
    cancel: CancellationToken,
}

impl FfiConnectAttempt {
    pub(crate) fn start(core: Arc<CoreShared>, draft: FfiSourceDraft) -> Arc<Self> {
        let cancel = core.shutdown.child_token();
        let (sender, outcome) = watch::channel(None);
        let token = cancel.clone();
        let mut input = Draft::new(source_kind(draft.kind), draft.address);
        if let Some(username) = draft.username {
            input = input.with_username(username);
        }
        if let Some(password) = draft.password {
            input = input.with_password(password);
        }
        if let Some(domain) = draft.domain {
            input = input.with_domain(domain);
        }
        if let Some(fingerprint) = draft.trusted_certificate {
            input = input.with_trusted_fingerprint(fingerprint);
        }
        let handle = core.handle.clone();
        handle.spawn(async move {
            let result = core
                .manager
                .connect_with_cancel(input, token)
                .await
                .map(|connection| {
                    Arc::new(FfiDraftConnection {
                        core: Arc::clone(&core),
                        connection: Arc::new(connection),
                    })
                })
                .map_err(FfiSourceError::from);
            sender.send_replace(Some(result));
        });
        Arc::new(Self { outcome, cancel })
    }
}

#[uniffi::export]
impl FfiConnectAttempt {
    /// Waits for the connection. May be called again for the same answer.
    pub async fn result(&self) -> Result<Arc<FfiDraftConnection>, FfiSourceError> {
        let mut outcome = self.outcome.clone();
        let value = outcome
            .wait_for(Option::is_some)
            .await
            .map_err(|_| FfiSourceError::Closed)?;
        value.clone().unwrap_or(Err(FfiSourceError::Closed))
    }

    /// Stops the attempt; `result` then returns `Cancelled`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

impl Drop for FfiConnectAttempt {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A working connection that is not saved yet. Releasing it leaves nothing
/// behind.
#[derive(uniffi::Object)]
pub struct FfiDraftConnection {
    core: Arc<CoreShared>,
    connection: Arc<DraftConnection>,
}

#[uniffi::export]
impl FfiDraftConnection {
    pub fn info(&self) -> FfiDraftInfo {
        FfiDraftInfo {
            canonical_address: self.connection.canonical_address().to_string(),
            unencrypted: self.connection.is_unencrypted(),
            existing_source_id: self.connection.existing_source_id(),
            suggested_name: self.connection.suggested_name(),
            username: self.connection.username().map(str::to_string),
        }
    }

    pub fn open_folder(
        &self,
        path: String,
        order: FfiFolderOrder,
        show_all: bool,
    ) -> Arc<FfiFolderCursor> {
        let connection = Arc::clone(&self.connection);
        let query = folder_query(order, show_all);
        FfiFolderCursor::new(Arc::clone(&self.core), async move {
            connection.open_folder(&path, query).await
        })
    }

    pub fn summarize(&self, paths: Vec<String>) -> Arc<FfiSummaryCursor> {
        let connection = Arc::clone(&self.connection);
        FfiSummaryCursor::new(Arc::clone(&self.core), async move {
            Ok(connection.summarize(paths).await)
        })
    }

    pub async fn suggest_folders(
        &self,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiFolderSuggestions, FfiSourceError> {
        let connection = Arc::clone(&self.connection);
        cancellable(&self.core, cancel, async move {
            Ok(connection.suggest_folders().await.into())
        })
        .await
    }

    /// Saves the source. When folders are selected their scan starts at once.
    pub async fn save(
        &self,
        name: String,
        check_on_open: bool,
        selections: Vec<FfiFolderSelection>,
    ) -> Result<FfiSourceInfo, FfiSourceError> {
        let connection = Arc::clone(&self.connection);
        let core = Arc::clone(&self.core);
        let selections: Vec<FolderSelection> = selections
            .into_iter()
            .map(|selection| FolderSelection {
                path: selection.path,
                kind: selection.kind.into(),
            })
            .collect();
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
