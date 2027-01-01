//! Sync between devices: what the app needs to move records to and from a
//! store such as iCloud. The core decides what to send, merges what arrives and
//! writes it into the database; it never talks to the store itself.
//!
//! See `docs/design/icloud-sync.md`.

use std::sync::Arc;

use velox_model::library::Source;
use velox_storage::{
    SentRecord, StoredRecord, SyncDevice, SyncOutcome, SyncRecord, SyncSwitches, VeloxDatabase,
};

use velox_core::VeloxCore;

use crate::library::{map_storage_error, FfiLibraryError};

mod notify;

pub(crate) use notify::SyncHub;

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

/// What applying records did. The sources have already been added, changed
/// or removed; the app treats new ones as it does those the user adds.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct FfiSyncOutcome {
    /// Ids of sources that are new here, or back after being removed.
    pub sources_added: Vec<u64>,
    /// Ids of sources removed on another device, and now here.
    pub sources_removed: Vec<u64>,
    /// Ids of sources whose settings or folders changed.
    pub sources_changed: Vec<u64>,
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

impl From<SyncRecord> for FfiSyncRecord {
    fn from(value: SyncRecord) -> Self {
        Self {
            name: value.name,
            kind: value.kind,
            content: value.content,
            modified_ms: value.modified_ms,
            device_id: value.device_id,
            deleted: value.deleted,
            server_tag: value.server_tag,
            revision: value.revision,
        }
    }
}

impl From<FfiStoredRecord> for StoredRecord {
    fn from(value: FfiStoredRecord) -> Self {
        Self {
            name: value.name,
            kind: value.kind,
            content: value.content,
            modified_ms: value.modified_ms,
            device_id: value.device_id,
            deleted: value.deleted,
            server_tag: value.server_tag,
            server_modified_ms: value.server_modified_ms,
        }
    }
}

impl From<FfiSentRecord> for SentRecord {
    fn from(value: FfiSentRecord) -> Self {
        Self {
            name: value.name,
            revision: value.revision,
            server_tag: value.server_tag,
            server_modified_ms: value.server_modified_ms,
        }
    }
}

impl From<SyncSwitches> for FfiSyncSwitches {
    fn from(value: SyncSwitches) -> Self {
        Self {
            sources: value.sources,
            progress: value.progress,
            settings: value.settings,
        }
    }
}

impl From<FfiSyncSwitches> for SyncSwitches {
    fn from(value: FfiSyncSwitches) -> Self {
        Self {
            sources: value.sources,
            progress: value.progress,
            settings: value.settings,
        }
    }
}

impl From<SyncDevice> for FfiSyncDevice {
    fn from(value: SyncDevice) -> Self {
        Self {
            device_id: value.device_id,
            name: value.name,
            model: value.model,
            last_sync_ms: value.last_sync_ms,
            this_device: value.this_device,
        }
    }
}

/// Runs `work` on the core runtime; the caller's thread only waits.
async fn on_core<T: Send + 'static>(
    core: &Arc<VeloxCore>,
    work: impl std::future::Future<Output = Result<T, FfiLibraryError>> + Send + 'static,
) -> Result<T, FfiLibraryError> {
    let closed = || FfiLibraryError::Storage {
        detail: "the core is closed".into(),
    };
    if core.is_closed() {
        return Err(closed());
    }
    match core.runtime_handle().spawn(work).await {
        Ok(result) => result,
        Err(_) if core.is_closed() => Err(closed()),
        Err(error) => Err(FfiLibraryError::Storage {
            detail: format!("sync task failed: {error}"),
        }),
    }
}

async fn database<T: Send + 'static>(
    core: &Arc<VeloxCore>,
    work: impl FnOnce(&VeloxDatabase) -> Result<T, velox_storage::StorageError> + Send + 'static,
) -> Result<T, FfiLibraryError> {
    let db = Arc::clone(core.db());
    tokio::task::spawn_blocking(move || work(&db))
        .await
        .map_err(|error| FfiLibraryError::Storage {
            detail: format!("database task failed: {error}"),
        })?
        .map_err(map_storage_error)
}

/// Removes sources the way the user would.
async fn remove_sources(core: &Arc<VeloxCore>, ids: &[u64]) {
    let mut removed = false;
    for &id in ids {
        match core.manager().remove_synced_source(id).await {
            Ok(()) => {
                core.forget_source(id);
                removed = true;
            }
            // Asked for again at the next fetch.
            Err(error) => tracing::warn!(id, %error, "a removed source was not removed"),
        }
    }
    if removed {
        // A leftover file is cleaned up later.
        let _ = core.images().remove_unused().await;
    }
}

/// Does what applying records leaves to the core and tells whoever listens,
/// as after a change made here. `before` holds the sources as they were.
async fn applied(
    core: &Arc<VeloxCore>,
    sync: &Arc<SyncHub>,
    before: Vec<Source>,
    outcome: SyncOutcome,
) -> Result<FfiSyncOutcome, FfiLibraryError> {
    remove_sources(core, &outcome.sources_removed).await;
    for &id in &outcome.sources_added {
        core.manager().source_revived(id).await;
    }
    for source in &before {
        if outcome.sources_changed.contains(&source.id) {
            core.manager().source_updated(source).await;
        }
    }
    for &id in outcome.sources_added.iter().chain(&outcome.sources_changed) {
        if let Ok(Some(status)) = core.manager().source_status(id).await {
            core.notify_source_changed(status);
        }
    }
    let password_needed = credentials(core)
        .await?
        .into_iter()
        .filter(|one| one.password_needed)
        .map(|one| one.source_id)
        .collect();
    sync.settings_changed(outcome.settings_changed);
    sync.credentials_may_have_changed();
    announce_pending(core, sync).await?;
    Ok(FfiSyncOutcome {
        sources_added: outcome.sources_added,
        sources_removed: outcome.sources_removed,
        sources_changed: outcome.sources_changed,
        progress_applied: outcome.progress_applied,
        progress_waiting: outcome.progress_waiting,
        password_needed,
    })
}

async fn announce_pending(
    core: &Arc<VeloxCore>,
    sync: &Arc<SyncHub>,
) -> Result<(), FfiLibraryError> {
    if database(core, VeloxDatabase::sync_has_pending).await? {
        sync.announce();
    }
    Ok(())
}

async fn credentials(core: &Arc<VeloxCore>) -> Result<Vec<FfiSyncedCredential>, FfiLibraryError> {
    let synced = database(core, VeloxDatabase::sync_credentials).await?;
    let mut credentials = Vec::with_capacity(synced.len());
    for one in synced {
        let password_needed = match &one.credential_ref {
            Some(reference) => core.manager().password_missing(reference).await,
            None => false,
        };
        credentials.push(FfiSyncedCredential {
            source_id: one.source_id,
            uuid: one.uuid,
            credential_ref: one.credential_ref,
            password_needed,
        });
    }
    Ok(credentials)
}

/// Operations for syncing.
#[derive(uniffi::Object)]
pub struct FfiSync {
    pub(crate) core: Arc<VeloxCore>,
    pub(crate) sync: Arc<SyncHub>,
}

#[uniffi::export]
impl FfiSync {
    /// Replaces the listener; `None` removes it.
    pub fn set_listener(&self, listener: Option<Box<dyn FfiSyncListener>>) {
        self.sync.set_listener(listener);
        if self.sync.is_listening() && !self.core.is_closed() {
            // A removal the app never got to hear of is carried out now.
            let core = Arc::clone(&self.core);
            self.core.runtime_handle().spawn(async move {
                if let Ok(ids) = database(&core, VeloxDatabase::sync_pending_removals).await {
                    remove_sources(&core, &ids).await;
                }
            });
        }
    }

    /// Names this device in its record.
    pub async fn set_device(&self, name: String, model: String) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            database(&core, move |db| db.sync_set_device(&name, &model)).await?;
            announce_pending(&core, &sync).await
        })
        .await
    }

    /// Names of the records waiting to be sent. Records of a kind that is
    /// switched off are left out.
    pub async fn pending_record_names(&self) -> Result<Vec<String>, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            database(&core, VeloxDatabase::sync_pending_names).await
        })
        .await
    }

    /// One record as it should be saved now; `None` if there is none by that
    /// name.
    pub async fn record(&self, name: String) -> Result<Option<FfiSyncRecord>, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            let record = database(&core, move |db| db.sync_record(&name)).await?;
            Ok(record.map(Into::into))
        })
        .await
    }

    /// The store saved these.
    pub async fn sent(&self, records: Vec<FfiSentRecord>) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            let records: Vec<SentRecord> = records.into_iter().map(Into::into).collect();
            database(&core, move |db| db.sync_sent(&records)).await
        })
        .await
    }

    /// The store refused a save because it has this copy instead. The two are
    /// merged; if the local one wins it stays queued, with the new tag.
    pub async fn rejected(
        &self,
        stored: FfiStoredRecord,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        self.received(vec![stored]).await
    }

    /// Records fetched from the store, at most 400 at a time. Receiving one
    /// again changes nothing.
    pub async fn received(
        &self,
        records: Vec<FfiStoredRecord>,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            let records: Vec<StoredRecord> = records.into_iter().map(Into::into).collect();
            let before = database(&core, VeloxDatabase::list_sources).await?;
            let outcome = database(&core, move |db| db.sync_receive(records)).await?;
            applied(&core, &sync, before, outcome).await
        })
        .await
    }

    /// The store no longer has records that were saved or fetched before. Local
    /// content stays; their tags are forgotten.
    pub async fn missing_on_server(&self, names: Vec<String>) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            database(&core, move |db| db.sync_missing_on_server(&names)).await?;
            announce_pending(&core, &sync).await
        })
        .await
    }

    /// A fetch has finished. The first one ends joining, during which settings
    /// in the store beat local ones.
    pub async fn fetch_completed(&self) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            database(&core, VeloxDatabase::sync_fetch_completed).await?;
            let removals = database(&core, VeloxDatabase::sync_pending_removals).await?;
            remove_sources(&core, &removals).await;
            announce_pending(&core, &sync).await
        })
        .await
    }

    /// Announces waiting changes now, for an app going to the background.
    pub async fn flush(&self) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(
            &self.core,
            async move { announce_pending(&core, &sync).await },
        )
        .await
    }

    pub async fn switches(&self) -> Result<FfiSyncSwitches, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            let switches = database(&core, VeloxDatabase::sync_switches).await?;
            Ok(switches.into())
        })
        .await
    }

    /// Turning a kind on applies what was received meanwhile and queues local
    /// changes.
    pub async fn set_switches(
        &self,
        switches: FfiSyncSwitches,
    ) -> Result<FfiSyncOutcome, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            let before = database(&core, VeloxDatabase::list_sources).await?;
            let outcome = database(&core, move |db| db.sync_set_switches(switches.into())).await?;
            applied(&core, &sync, before, outcome).await
        })
        .await
    }

    /// Forgets what the store knows and queues everything local again; local
    /// content is not touched. For an account change, turning sync off and
    /// deleting the store's data. Discard the sync engine's saved state too.
    pub async fn reset_server_state(&self) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        let sync = Arc::clone(&self.sync);
        on_core(&self.core, async move {
            database(&core, VeloxDatabase::sync_reset).await?;
            announce_pending(&core, &sync).await
        })
        .await
    }

    pub async fn summary(&self) -> Result<FfiSyncSummary, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            let summary = database(&core, VeloxDatabase::sync_summary).await?;
            Ok(FfiSyncSummary {
                sources: summary.sources,
                titles_with_progress: summary.titles_with_progress,
                devices: summary.devices.into_iter().map(Into::into).collect(),
            })
        })
        .await
    }

    /// Every synced source with its uuid and password reference.
    pub async fn source_credentials(&self) -> Result<Vec<FfiSyncedCredential>, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move { credentials(&core).await }).await
    }

    /// Stores a setting to be synced; `None` removes it.
    pub async fn set_setting(
        &self,
        name: String,
        value: Option<String>,
    ) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            database(&core, move |db| {
                db.sync_set_setting(&name, value.as_deref())
            })
            .await
        })
        .await
    }

    pub async fn settings(&self) -> Result<Vec<FfiSyncSetting>, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            let settings = database(&core, VeloxDatabase::sync_settings).await?;
            Ok(settings
                .into_iter()
                .map(|(name, value)| FfiSyncSetting { name, value })
                .collect())
        })
        .await
    }

    /// Names of deletions older than 180 days, to delete from the store.
    pub async fn expired_deletions(&self) -> Result<Vec<String>, FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            database(&core, VeloxDatabase::sync_expired_deletions).await
        })
        .await
    }

    /// The app deleted these from the store.
    pub async fn forget_records(&self, names: Vec<String>) -> Result<(), FfiLibraryError> {
        let core = Arc::clone(&self.core);
        on_core(&self.core, async move {
            database(&core, move |db| db.sync_forget(&names)).await
        })
        .await
    }
}
