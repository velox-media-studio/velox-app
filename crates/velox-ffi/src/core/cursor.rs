//! Explicit cancellation and streaming cursor wrappers over `velox-core`.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_core::{CoreFolderCursor, CoreSummaryCursor};

use super::errors::FfiSourceError;
use super::types::{FfiFolderSnapshot, FfiFolderSummary};

/// Cancels one operation. Create it, pass it in, and call `cancel` from any
/// thread.
#[derive(Default, uniffi::Object)]
pub struct FfiCancel {
    pub(crate) token: CancellationToken,
}

#[uniffi::export]
impl FfiCancel {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }
}

pub(crate) fn cancel_token(cancel: Option<Arc<FfiCancel>>) -> Option<CancellationToken> {
    cancel.map(|cancel| cancel.token.clone())
}

/// A folder listing that arrives in steps.
#[derive(uniffi::Object)]
pub struct FfiFolderCursor {
    inner: CoreFolderCursor,
}

impl FfiFolderCursor {
    pub(crate) fn wrap(inner: CoreFolderCursor) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

#[uniffi::export]
impl FfiFolderCursor {
    /// The next complete snapshot, or `None` when there are no more or after
    /// `cancel`. An error ends the listing.
    pub async fn next(&self) -> Result<Option<FfiFolderSnapshot>, FfiSourceError> {
        Ok(self.inner.next().await?.map(Into::into))
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

/// Folder captions, one per requested path, in order.
#[derive(uniffi::Object)]
pub struct FfiSummaryCursor {
    inner: CoreSummaryCursor,
}

impl FfiSummaryCursor {
    pub(crate) fn wrap(inner: CoreSummaryCursor) -> Arc<Self> {
        Arc::new(Self { inner })
    }
}

#[uniffi::export]
impl FfiSummaryCursor {
    /// The next folder's counts, or `None` when done or cancelled.
    pub async fn next(&self) -> Result<Option<FfiFolderSummary>, FfiSourceError> {
        Ok(self.inner.next().await?.map(Into::into))
    }

    pub fn cancel(&self) {
        self.inner.cancel();
    }
}
