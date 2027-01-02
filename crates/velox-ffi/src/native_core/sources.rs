//! Saved sources UniFFI wrapper delegating to `velox-core`.

use super::connect::FfiServerFailure;
use std::sync::Arc;

use velox_core::CoreSources;
use velox_sources::{ConnectionUpdate, Secret};

use super::connect::FfiConnectAttempt;
use super::cursor::{cancel_token, FfiCancel, FfiFolderCursor, FfiSummaryCursor};
use super::errors::FfiSourceError;
use super::types::{
    folder_query, FfiConnectionUpdate, FfiFolderOrder, FfiFolderSuggestions, FfiSourceDraft,
    FfiSourceInfo, FfiSourceStatus,
};

/// Operations on sources.
#[derive(uniffi::Object)]
pub struct FfiSources {
    pub(crate) inner: CoreSources,
}

#[uniffi::export]
impl FfiSources {
    /// Saved sources in display order.
    pub async fn list(&self) -> Result<Vec<FfiSourceInfo>, FfiSourceError> {
        Ok(self
            .inner
            .list()
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    /// More about why a saved media server source failed.
    pub fn server_failure(&self, source_id: u64) -> Option<FfiServerFailure> {
        self.inner.server_failure(source_id).map(Into::into)
    }

    /// More about why the last `update_connection` of a source failed. The
    /// saved source is not affected by such a failure.
    pub fn edit_failure(&self, source_id: u64) -> Option<FfiServerFailure> {
        self.inner.edit_failure(source_id).map(Into::into)
    }

    /// The name media servers list this device under: a general one such as
    /// "iPhone" or "iPad", never the computer's name.
    pub fn set_device_name(&self, name: String) {
        self.inner.set_device_name(&name);
    }

    /// Starts connecting to a new source.
    pub fn start_connect(&self, draft: FfiSourceDraft) -> Arc<FfiConnectAttempt> {
        FfiConnectAttempt::start(&self.inner, draft)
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
        FfiFolderCursor::wrap(self.inner.open_folder(
            source_id,
            path,
            folder_query(order, show_all),
        ))
    }

    /// Counts the contents of some folders.
    pub fn summarize(&self, source_id: u64, paths: Vec<String>) -> Arc<FfiSummaryCursor> {
        FfiSummaryCursor::wrap(self.inner.summarize(source_id, paths))
    }

    pub async fn suggest_folders(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiFolderSuggestions, FfiSourceError> {
        Ok(self
            .inner
            .suggest_folders(source_id, cancel_token(cancel))
            .await?
            .into())
    }

    /// Contacts the source and reports how that went.
    pub async fn check(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiSourceStatus, FfiSourceError> {
        Ok(self
            .inner
            .check(source_id, cancel_token(cancel))
            .await?
            .into())
    }

    /// The user asked to try again, for example after unlocking the server.
    pub async fn reconnect(
        &self,
        source_id: u64,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<FfiSourceStatus, FfiSourceError> {
        Ok(self
            .inner
            .reconnect(source_id, cancel_token(cancel))
            .await?
            .into())
    }

    pub async fn rename(&self, source_id: u64, name: String) -> Result<(), FfiSourceError> {
        Ok(self.inner.rename(source_id, name).await?)
    }

    /// Verifies and then saves a new address or login. Cancelling while it
    /// connects changes nothing; cancelling later may still save.
    pub async fn update_connection(
        &self,
        source_id: u64,
        update: FfiConnectionUpdate,
        cancel: Option<Arc<FfiCancel>>,
    ) -> Result<(), FfiSourceError> {
        let update = ConnectionUpdate {
            address: update.address,
            username: update.username,
            password: update.password.map(Secret::new),
            clear_password: update.clear_password,
            domain: update.domain,
            trusted_fingerprint: update.trusted_certificate,
        };
        Ok(self
            .inner
            .update_connection(source_id, update, cancel_token(cancel))
            .await?)
    }

    /// Records the certificate the user confirmed. Call `check` afterwards.
    pub async fn trust_certificate(
        &self,
        source_id: u64,
        sha256: String,
    ) -> Result<(), FfiSourceError> {
        Ok(self.inner.trust_certificate(source_id, sha256).await?)
    }

    pub async fn set_check_on_open(
        &self,
        source_id: u64,
        check_on_open: bool,
    ) -> Result<(), FfiSourceError> {
        Ok(self
            .inner
            .set_check_on_open(source_id, check_on_open)
            .await?)
    }

    /// Removes the source and its password. Files and watch progress stay in
    /// the database in case it is added again.
    pub async fn remove(&self, source_id: u64) -> Result<(), FfiSourceError> {
        Ok(self.inner.remove(source_id).await?)
    }
}
