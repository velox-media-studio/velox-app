//! Sync between devices: what the app needs to move records to and from a
//! store such as iCloud. The core decides what to send, merges what arrives and
//! writes it into the database; it never talks to the store itself.
//!
//! See `docs/design/icloud-sync.md`. Nothing here is implemented yet: every
//! operation fails.

use std::sync::Arc;

use super::CoreShared;
use crate::library::FfiLibraryError;

/// One record as it should be saved in the store.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncRecord {
    /// ASCII, at most 200 bytes.
    pub name: String,
    /// `source`, `progress`, `tracks`, `setting`, `device`, or a kind a newer
    /// version added.
    pub kind: String,
    /// JSON with a version number `v`.
    pub content: String,
    /// When the change was made, milliseconds since 1970.
    pub modified_ms: i64,
    pub device_id: String,
    pub deleted: bool,
    /// What the store gave when it last held this record; `None` for one it
    /// does not have.
    pub server_tag: Option<Vec<u8>>,
    /// Hand this back to [`FfiSync::sent`].
    pub revision: u64,
}

/// One record as the store holds it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiStoredRecord {
    pub name: String,
    pub kind: String,
    pub content: String,
    pub modified_ms: i64,
    pub device_id: String,
    pub deleted: bool,
    pub server_tag: Vec<u8>,
    /// When the store recorded it, milliseconds since 1970. It limits what a
    /// device with a fast clock can claim.
    pub server_modified_ms: i64,
}

/// A record the store has saved.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSentRecord {
    pub name: String,
    /// [`FfiSyncRecord::revision`] of what was sent. A change made since then
    /// stays queued.
    pub revision: u64,
    pub server_tag: Vec<u8>,
    pub server_modified_ms: i64,
}

/// What applying records did.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct FfiSyncOutcome {
    pub sources_added: u32,
    pub sources_removed: u32,
    /// Titles and files whose progress was written.
    pub progress_applied: u32,
    /// Progress kept until its file is found.
    pub progress_waiting: u32,
    /// Ids of sources that cannot connect until a password is entered or
    /// arrives in the keychain.
    pub password_needed: Vec<u64>,
}

/// What is synced on this device. All are on until changed.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct FfiSyncSwitches {
    pub sources: bool,
    /// Watch progress and the tracks chosen.
    pub progress: bool,
    /// Playback settings.
    pub settings: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncDevice {
    pub device_id: String,
    pub name: String,
    pub model: String,
    pub last_sync_ms: i64,
    pub this_device: bool,
}

/// What the records known here add up to.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncSummary {
    pub sources: u32,
    pub titles_with_progress: u32,
    pub devices: Vec<FfiSyncDevice>,
}

/// Where the password of a synced source belongs.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncedCredential {
    pub source_id: u64,
    /// The same on every device; the key to file a synced password under.
    pub uuid: String,
    /// This device's secret store reference; `None` when no password is needed.
    pub credential_ref: Option<String>,
    /// There is a reference and the secret store has nothing for it.
    pub password_needed: bool,
}

/// A playback setting the app syncs, as the text it stored.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiSyncSetting {
    pub name: String,
    pub value: String,
}

/// Callbacks run one at a time on a thread of their own, with no lock held.
#[uniffi::export(callback_interface)]
pub trait FfiSyncListener: Send + Sync {
    /// There is something to send; ask for [`FfiSync::pending_record_names`].
    /// While playing, progress alone is announced at most once a minute.
    fn on_pending_changes(&self);
    /// Another device changed these settings; read them again.
    fn on_settings_changed(&self, names: Vec<String>);
    /// [`FfiSync::source_credentials`] changed.
    fn on_credentials_changed(&self);
}

/// Operations for syncing.
#[derive(uniffi::Object)]
pub struct FfiSync {
    pub(crate) core: Arc<CoreShared>,
}

impl FfiSync {
    fn missing<T>(&self) -> Result<T, FfiLibraryError> {
        let detail = if self.core.is_closed() {
            "the core is closed"
        } else {
            "sync is not implemented yet"
        };
        Err(FfiLibraryError::Storage {
            detail: detail.into(),
        })
    }
}

#[uniffi::export]
impl FfiSync {
    /// Replaces the listener; `None` removes it.
    pub fn set_listener(&self, listener: Option<Box<dyn FfiSyncListener>>) {
        drop(listener);
    }

    /// Names this device in its record.
    pub async fn set_device(&self, name: String, model: String) -> Result<(), FfiLibraryError> {
        let _ = (name, model);
        self.missing()
    }

    /// Names of the records waiting to be sent. Records of a kind that is
    /// switched off are left out.
    pub async fn pending_record_names(&self) -> Result<Vec<String>, FfiLibraryError> {
        self.missing()
    }

    /// One record as it should be saved now; `None` if there is none by that
    /// name.
    pub async fn record(&self, name: String) -> Result<Option<FfiSyncRecord>, FfiLibraryError> {
        let _ = name;
        self.missing()
    }

    /// The store saved these.
    pub async fn sent(&self, records: Vec<FfiSentRecord>) -> Result<(), FfiLibraryError> {
        let _ = records;
        self.missing()
    }

    /// The store refused a save because it has this copy instead. The two are
    /// merged; if the local one wins it stays queued, with the new tag.
    pub async fn rejected(
        &self,
        stored: FfiStoredRecord,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        let _ = stored;
        self.missing()
    }

    /// Records fetched from the store, at most 400 at a time. Receiving one
    /// again changes nothing.
    pub async fn received(
        &self,
        records: Vec<FfiStoredRecord>,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        let _ = records;
        self.missing()
    }

    /// The store no longer has records that were saved or fetched before. Local
    /// content stays; their tags are forgotten.
    pub async fn missing_on_server(&self, names: Vec<String>) -> Result<(), FfiLibraryError> {
        let _ = names;
        self.missing()
    }

    /// A fetch has finished. The first one ends joining, during which settings
    /// in the store beat local ones.
    pub async fn fetch_completed(&self) -> Result<(), FfiLibraryError> {
        self.missing()
    }

    /// Announces waiting changes now, for an app going to the background.
    pub async fn flush(&self) -> Result<(), FfiLibraryError> {
        self.missing()
    }

    pub async fn switches(&self) -> Result<FfiSyncSwitches, FfiLibraryError> {
        self.missing()
    }

    /// Turning a kind on applies what was received meanwhile and queues local
    /// changes.
    pub async fn set_switches(
        &self,
        switches: FfiSyncSwitches,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        let _ = switches;
        self.missing()
    }

    /// Forgets what the store knows and queues everything local again; local
    /// content is not touched. For an account change, turning sync off and
    /// deleting the store's data. Discard the sync engine's saved state too.
    pub async fn reset_server_state(&self) -> Result<(), FfiLibraryError> {
        self.missing()
    }

    pub async fn summary(&self) -> Result<FfiSyncSummary, FfiLibraryError> {
        self.missing()
    }

    /// Every synced source with its uuid and password reference.
    pub async fn source_credentials(&self) -> Result<Vec<FfiSyncedCredential>, FfiLibraryError> {
        self.missing()
    }

    /// Stores a setting to be synced; `None` removes it.
    pub async fn set_setting(
        &self,
        name: String,
        value: Option<String>,
    ) -> Result<(), FfiLibraryError> {
        let _ = (name, value);
        self.missing()
    }

    pub async fn settings(&self) -> Result<Vec<FfiSyncSetting>, FfiLibraryError> {
        self.missing()
    }

    /// Names of deletions older than 180 days, to delete from the store.
    pub async fn expired_deletions(&self) -> Result<Vec<String>, FfiLibraryError> {
        self.missing()
    }

    /// The app deleted these from the store.
    pub async fn forget_records(&self, names: Vec<String>) -> Result<(), FfiLibraryError> {
        let _ = names;
        self.missing()
    }
}
