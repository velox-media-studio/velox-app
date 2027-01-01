//! Adding a source: UniFFI wrappers over `velox-core` connection attempts.

use crate::library::FfiSourceKind;
use std::sync::Arc;
use velox_core::ServerProblem;

use velox_core::{CoreConnectAttempt, CoreDraftConnection, CoreSources};
use velox_sources::{Draft, FolderSelection};

use super::cursor::{cancel_token, FfiCancel, FfiFolderCursor, FfiSummaryCursor};
use super::errors::FfiSourceError;
use super::types::{
    folder_query, source_kind, FfiDraftInfo, FfiFolderOrder, FfiFolderSelection,
    FfiFolderSuggestions, FfiSourceDraft, FfiSourceInfo,
};

/// A connection in progress.
/// More about why a media server attempt or source failed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiServerFailure {
    /// It answers at another address, or only over plain HTTP.
    AddressChanged {
        address: String,
    },
    TooOld {
        version: String,
        minimum: String,
    },
    AccountDisabled,
    TimedOut,
    /// Another server answers at this address now; add it as a new source.
    DifferentServer,
}

impl From<ServerProblem> for FfiServerFailure {
    fn from(value: ServerProblem) -> Self {
        match value {
            ServerProblem::AddressChanged { address } => Self::AddressChanged { address },
            ServerProblem::TooOld { version, minimum } => Self::TooOld { version, minimum },
            ServerProblem::AccountDisabled => Self::AccountDisabled,
            ServerProblem::TimedOut => Self::TimedOut,
            ServerProblem::DifferentServer => Self::DifferentServer,
        }
    }
}

/// Whether a path of a media server source is a disc, which cannot be played.
#[uniffi::export]
pub fn server_path_is_disc(path: String) -> bool {
    velox_core::is_disc_path(&path)
}

#[derive(uniffi::Object)]
pub struct FfiConnectAttempt {
    inner: CoreConnectAttempt,
}

impl FfiConnectAttempt {
    pub(crate) fn start(sources: &CoreSources, draft: FfiSourceDraft) -> Arc<Self> {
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
        Arc::new(Self {
            inner: sources.start_connect(input),
        })
    }
}

#[uniffi::export]
impl FfiConnectAttempt {
    /// Waits for the connection. May be called again for the same answer.
    pub async fn result(&self) -> Result<Arc<FfiDraftConnection>, FfiSourceError> {
        let inner = self.inner.result().await?;
        Ok(Arc::new(FfiDraftConnection { inner }))
    }

    /// More about why a media server attempt failed, once `result` has.
    pub fn server_failure(&self) -> Option<FfiServerFailure> {
        self.inner.server_failure().map(Into::into)
    }

    /// Stops the attempt; `result` then returns `Cancelled`.
    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

/// A working connection that is not saved yet. Releasing it leaves nothing
/// behind.
#[derive(uniffi::Object)]
pub struct FfiDraftConnection {
    inner: Arc<CoreDraftConnection>,
}

#[uniffi::export]
impl FfiDraftConnection {
    /// What was found, which for a media server may not be what was asked for.
    pub fn kind(&self) -> FfiSourceKind {
        self.inner.kind().into()
    }

    pub fn info(&self) -> FfiDraftInfo {
        self.inner.info().into()
    }

    pub fn open_folder(
        &self,
        path: String,
        order: FfiFolderOrder,
        show_all: bool,
    ) -> Arc<FfiFolderCursor> {
        FfiFolderCursor::wrap(self.inner.open_folder(path, folder_query(order, show_all)))
    }

    pub fn summarize(&self, paths: Vec<String>) -> Arc<FfiSummaryCursor> {
        FfiSummaryCursor::wrap(self.inner.summarize(paths))
    }

    pub async fn suggest_folders(
        &self,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiFolderSuggestions, FfiSourceError> {
        Ok(self
            .inner
            .suggest_folders(cancel_token(cancel))
            .await?
            .into())
    }

    /// Saves the source. When folders are selected their scan starts at once.
    pub async fn save(
        &self,
        name: String,
        check_on_open: bool,
        selections: Vec<FfiFolderSelection>,
    ) -> Result<FfiSourceInfo, FfiSourceError> {
        let selections: Vec<FolderSelection> = selections
            .into_iter()
            .map(|selection| FolderSelection {
                path: selection.path,
                kind: selection.kind.into(),
            })
            .collect();
        Ok(self
            .inner
            .save(name, check_on_open, selections)
            .await?
            .into())
    }
}
