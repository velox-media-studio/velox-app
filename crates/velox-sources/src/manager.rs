use crate::media_server::{MediaServerFileSystem, ServerProblem};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use velox_model::library::Source;
use velox_model::library::SourceKind;
use velox_protocol::{CertificateInfo, MediaSource};
use velox_storage::VeloxDatabase;

use crate::backend::{BackendFactory, SystemBackendFactory};
use crate::browse::{open_folder_cursor, FolderCursor, FolderQuery, OpenFolderParams};
use crate::cache::DirectoryCache;
use crate::clock::{Clock, RealClock};
use crate::connect::map_protocol_error;
use crate::error::SourceError;
use crate::local::LocalRoots;
use crate::notify::{SourceStatusListener, StatusNotifier};
use crate::options::SourceOptions;
use crate::secret::{Secret, SecretService, SecretStore};
use crate::summarize::FolderSummarizer;

mod check;
mod connection;
mod file_system;
mod playback;
mod runtime;
mod scheduler;

pub use playback::LocalFile;
pub(crate) use runtime::ManagerInner;
#[cfg(test)]
pub(crate) use runtime::SourceRuntime;

/// Current coarse connection state of a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    Unknown,
    Connecting,
    Online,
    Offline,
    WrongPassword,
    CertificateUntrusted(CertificateInfo),
    CertificateChanged {
        expected: Vec<String>,
        presented: CertificateInfo,
    },
    KeychainUnavailable,
    NotFound,
}

impl SourceState {
    pub fn is_online(&self) -> bool {
        matches!(self, SourceState::Online)
    }
}

/// Live connection state notification; only carries the source id, state and
/// last connected time.
#[derive(Clone, PartialEq)]
pub struct SourceStatusInfo {
    pub source_id: u64,
    pub state: SourceState,
    pub last_connected_at_epoch_sec: Option<i64>,
}

impl fmt::Debug for SourceStatusInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceStatusInfo")
            .field("source_id", &self.source_id)
            .field("state", &self.state)
            .field(
                "last_connected_at_epoch_sec",
                &self.last_connected_at_epoch_sec,
            )
            .finish()
    }
}

/// Manager configuration.
#[derive(Debug, Clone)]
pub struct SourceManagerConfig {
    /// Directory for offline folder snapshots; `None` disables disk caching.
    pub cache_dir: Option<PathBuf>,
    /// Total connect timeout budget.
    pub connect_timeout: Duration,
    /// Timeout for a single check operation.
    pub check_timeout: Duration,
    /// Timeout for one request to a media server.
    pub server_request_timeout: Duration,
}

impl Default for SourceManagerConfig {
    fn default() -> Self {
        Self {
            cache_dir: None,
            connect_timeout: Duration::from_secs(20),
            check_timeout: Duration::from_secs(20),
            server_request_timeout: Duration::from_secs(30),
        }
    }
}

impl SourceManagerConfig {
    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = Some(dir.into());
        self
    }
}

/// Update payload for changing a saved source address or login.
#[derive(Default)]
pub struct ConnectionUpdate {
    pub address: Option<String>,
    pub username: Option<String>,
    pub password: Option<Secret>,
    /// Explicitly remove the stored password (distinct from "do not change").
    pub clear_password: bool,
    pub domain: Option<String>,
    pub trusted_fingerprint: Option<String>,
}

impl ConnectionUpdate {
    pub fn clear_credentials(mut self) -> Self {
        self.clear_password = true;
        self
    }
}

impl fmt::Debug for ConnectionUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionUpdate")
            .field("has_address", &self.address.is_some())
            .field("has_username", &self.username.is_some())
            .field("has_secret", &self.password.is_some())
            .field("clear_secret", &self.clear_password)
            .finish()
    }
}

/// Manages connections, credentials, browsing and status for sources.
#[derive(Clone)]
pub struct SourceManager {
    pub(crate) inner: Arc<ManagerInner>,
}

impl fmt::Debug for SourceManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceManager").finish()
    }
}

impl SourceManager {
    pub fn new(
        db: Arc<VeloxDatabase>,
        secrets: Arc<dyn SecretStore>,
        local_roots: Arc<dyn LocalRoots>,
        config: SourceManagerConfig,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        Self::with_factory(
            db,
            secrets,
            local_roots,
            config,
            clock,
            SystemBackendFactory::boxed(),
        )
    }

    pub fn with_factory(
        db: Arc<VeloxDatabase>,
        secrets: Arc<dyn SecretStore>,
        local_roots: Arc<dyn LocalRoots>,
        config: SourceManagerConfig,
        clock: Arc<dyn Clock>,
        factory: Arc<dyn BackendFactory>,
    ) -> Arc<Self> {
        let cache = config
            .cache_dir
            .as_ref()
            .map(|dir| DirectoryCache::new(dir.clone()));
        let inner = ManagerInner::new(
            db,
            SecretService::new(secrets),
            cache,
            clock,
            factory,
            local_roots,
            config,
        );
        let manager = Arc::new(Self { inner });
        Self::spawn_scheduler(&manager);
        manager
    }

    pub fn new_with_real_clock(
        db: Arc<VeloxDatabase>,
        secrets: Arc<dyn SecretStore>,
        local_roots: Arc<dyn LocalRoots>,
        config: SourceManagerConfig,
    ) -> Arc<Self> {
        Self::new(db, secrets, local_roots, config, RealClock::boxed())
    }

    fn spawn_scheduler(manager: &Arc<Self>) {
        let handle = manager.inner.handle.clone();
        let weak = Arc::downgrade(&manager.inner);
        handle.spawn(async move {
            scheduler::scheduler_loop(weak).await;
        });
    }

    pub fn set_status_listener(&self, listener: Option<Arc<dyn SourceStatusListener>>) {
        let old = {
            let mut guard = self
                .inner
                .notifier
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.take()
        };
        if let Some(old) = old {
            old.shutdown();
        }
        let new = listener.map(StatusNotifier::spawn);
        let previous = {
            let mut guard = self
                .inner
                .notifier
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let previous = guard.take();
            *guard = new;
            previous
        };
        if let Some(previous) = previous {
            previous.shutdown();
        }
    }

    pub async fn list_sources(&self) -> Result<Vec<SourceStatusInfo>, SourceError> {
        let sources = crate::db_async::list_sources(Arc::clone(&self.inner.db)).await?;
        let mut result = Vec::with_capacity(sources.len());
        for source in sources {
            let runtime = self.inner.runtime_existing(source.id);
            let (state, last) = match runtime {
                Some(runtime) => {
                    let guard = runtime
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    (guard.status.clone(), guard.last_connected_at_epoch_sec)
                }
                None => (SourceState::Unknown, source.last_connected_at_epoch_sec),
            };
            result.push(SourceStatusInfo {
                source_id: source.id,
                last_connected_at_epoch_sec: last.or(source.last_connected_at_epoch_sec),
                state,
            });
        }
        Ok(result)
    }

    /// Whether the saved password was turned down and nothing should sign in.
    pub fn sign_in_rejected(&self, source_id: u64) -> bool {
        self.inner
            .runtime_existing(source_id)
            .is_some_and(|runtime| self.inner.runtime_blocked(&runtime))
    }

    /// The server turned the saved password down somewhere other than a
    /// listing: no more sign-ins until it is replaced or tried again later.
    pub async fn server_rejected_sign_in(&self, source_id: u64) {
        if let Some(runtime) = self.inner.runtime_existing(source_id) {
            if let Some(shared) = runtime.shared() {
                self.inner
                    .set_wrong_secret(&runtime, shared.generation)
                    .await;
            }
        }
    }

    pub async fn source_status(
        &self,
        source_id: u64,
    ) -> Result<Option<SourceStatusInfo>, SourceError> {
        let Some(source) =
            crate::db_async::get_source(Arc::clone(&self.inner.db), source_id).await?
        else {
            return Ok(None);
        };
        let (state, last) = match self.inner.runtime_existing(source_id) {
            Some(runtime) => {
                let guard = runtime
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (guard.status.clone(), guard.last_connected_at_epoch_sec)
            }
            None => (SourceState::Unknown, source.last_connected_at_epoch_sec),
        };
        Ok(Some(SourceStatusInfo {
            source_id,
            last_connected_at_epoch_sec: last.or(source.last_connected_at_epoch_sec),
            state,
        }))
    }

    pub async fn check(
        &self,
        source_id: u64,
        user_initiated: bool,
    ) -> Result<SourceStatusInfo, SourceError> {
        if user_initiated {
            // Asked for by the user, so a refused password gets one more try.
            self.inner.session_store(source_id).forget_rejection().await;
        }
        self.inner.check_source(source_id, user_initiated).await
    }

    /// Explicit user "reconnect" click; performs at most one network attempt.
    pub async fn reconnect(&self, source_id: u64) -> Result<SourceStatusInfo, SourceError> {
        self.check(source_id, true).await
    }

    pub fn set_foreground(&self, foreground: bool) {
        let previous = self.inner.foreground.swap(foreground, Ordering::SeqCst);
        if !foreground {
            if previous {
                *self
                    .inner
                    .background_since
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(self.inner.now_mono());
            }
            if let Some(token) = self
                .inner
                .network_cancel
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                token.cancel();
                self.inner
                    .pending_network_change
                    .store(true, Ordering::SeqCst);
            }
        } else if !previous {
            let since = self
                .inner
                .background_since
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            let long_background = since.is_some_and(|started| {
                self.inner.now_mono().saturating_sub(started) >= Duration::from_secs(300)
            });
            let pending_network = self
                .inner
                .pending_network_change
                .swap(false, Ordering::SeqCst);
            if pending_network {
                schedule_network_change(Arc::clone(&self.inner));
            } else {
                spawn_foreground_checks(Arc::clone(&self.inner), long_background);
            }
        }
        if previous != foreground {
            self.inner.scheduler_notify.notify_one();
        }
    }

    pub fn on_network_changed(self: &Arc<Self>) {
        if !self.inner.foreground.load(Ordering::SeqCst) {
            self.inner
                .pending_network_change
                .store(true, Ordering::SeqCst);
            return;
        }
        schedule_network_change(Arc::clone(&self.inner));
    }

    pub async fn rename_source(&self, source_id: u64, name: &str) -> Result<Source, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        let _lock = Arc::clone(&runtime.modify).lock_owned().await;
        let current = crate::db_async::get_source(Arc::clone(&self.inner.db), source_id)
            .await?
            .ok_or(SourceError::NotFound)?;
        let input = velox_model::library::SourceInput {
            kind: current.kind,
            name: name.to_string(),
            address: current.address,
            options: current.options,
            credential_ref: current.credential_ref,
        };
        crate::db_async::update_source(Arc::clone(&self.inner.db), source_id, input).await
    }

    pub async fn update_connection(
        &self,
        source_id: u64,
        update: ConnectionUpdate,
    ) -> Result<Source, SourceError> {
        self.inner.update_source_connection(source_id, update).await
    }

    /// Updates the "check for new media on open" option while preserving
    /// unknown option fields.
    pub async fn set_check_on_open(
        &self,
        source_id: u64,
        check_on_open: bool,
    ) -> Result<Source, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        let _lock = Arc::clone(&runtime.modify).lock_owned().await;
        let current = crate::db_async::get_source(Arc::clone(&self.inner.db), source_id)
            .await?
            .ok_or(SourceError::NotFound)?;
        let mut options = SourceOptions::from_json_str(&current.options);
        options.check_on_open = check_on_open;
        let input = velox_model::library::SourceInput {
            kind: current.kind,
            name: current.name,
            address: current.address,
            options: options.to_json_string(),
            credential_ref: current.credential_ref,
        };
        crate::db_async::update_source(Arc::clone(&self.inner.db), source_id, input).await
    }

    /// Trusts a newly confirmed certificate fingerprint for a saved source.
    pub async fn trust_certificate(
        &self,
        source_id: u64,
        fingerprint: &str,
    ) -> Result<Source, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        let _lock = Arc::clone(&runtime.modify).lock_owned().await;
        let current = crate::db_async::get_source(Arc::clone(&self.inner.db), source_id)
            .await?
            .ok_or(SourceError::NotFound)?;
        let mut options = SourceOptions::from_json_str(&current.options);
        options.trust_fingerprint(fingerprint);
        let input = velox_model::library::SourceInput {
            kind: current.kind,
            name: current.name,
            address: current.address,
            options: options.to_json_string(),
            credential_ref: current.credential_ref,
        };
        let updated =
            crate::db_async::update_source(Arc::clone(&self.inner.db), source_id, input).await?;
        self.inner.invalidate_runtime(&runtime, true).await;
        Ok(updated)
    }

    pub async fn remove_source(&self, source_id: u64) -> Result<(), SourceError> {
        self.remove(source_id, false).await
    }

    /// Removes a source that sync reports as removed on another device, the
    /// way [`Self::remove_source`] does.
    pub async fn remove_synced_source(&self, source_id: u64) -> Result<(), SourceError> {
        self.remove(source_id, true).await
    }

    /// Follows a change made to a source directly in the database, `before`
    /// being the source as it was. The connection is dropped only if what it is
    /// made with changed: a new name or order leaves it alone.
    pub async fn source_updated(&self, before: &Source) {
        self.inner.follow_source_change(before).await;
    }

    /// Lets a source that was removed and is back in the database be used again.
    pub async fn source_revived(&self, source_id: u64) {
        let Some(runtime) = self.inner.runtime_existing(source_id) else {
            return;
        };
        if !runtime.removed.load(Ordering::SeqCst) {
            return;
        }
        let _lifecycle = runtime.lifecycle.lock().await;
        runtime.reset_connection(Some(false), |_| {});
        self.inner.invalidate_runtime(&runtime, false).await;
        self.inner.scheduler_notify.notify_one();
    }

    /// Whether the secret store has nothing under a reference. A store that
    /// cannot be read does not count as missing it.
    pub async fn password_missing(&self, reference: &str) -> bool {
        matches!(self.inner.secrets.load(reference).await, Ok(None))
    }

    /// Ends a removed source's login: asks the server to, without waiting for
    /// it, and forgets the session here.
    async fn forget_session(&self, source: &Source) {
        let sessions = self.inner.session_store(source.id);
        let Ok(Some(session)) = sessions.secrets.load(&sessions.reference).await else {
            return;
        };
        let options = SourceOptions::from_json_str(&source.options);
        let spec = self
            .inner
            .server_spec(
                source.kind,
                source.address.clone(),
                options.username.unwrap_or_default(),
                Secret::new(""),
                options.trusted_cert_fingerprints,
                None,
            )
            .await;
        if let Ok(spec) = spec {
            let server = MediaServerFileSystem::new(spec);
            self.inner.handle.spawn(async move {
                let logout = server.end_session(&session);
                let _ = tokio::time::timeout(Duration::from_secs(5), logout).await;
            });
        }
        if sessions.secrets.delete(&sessions.reference).await.is_err() {
            tracing::warn!("login session of a removed source was not deleted");
        }
    }

    /// The name media servers list this device under, such as "iPad".
    pub fn set_device_name(&self, name: &str) {
        let name = name.trim();
        *self
            .inner
            .device_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            (!name.is_empty()).then(|| name.to_string());
    }

    /// What more there is to say about a saved media server source that
    /// failed, as its own connection found it.
    pub fn server_problem(&self, source_id: u64) -> Option<ServerProblem> {
        let shared = self.inner.runtime_existing(source_id)?.shared()?;
        shared.server.as_ref()?.problem()
    }

    /// Why the last change of a source's connection failed, if there is more
    /// to say. The saved source is not affected by such a failure.
    pub fn edit_problem(&self, source_id: u64) -> Option<ServerProblem> {
        self.inner
            .edit_problems
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&source_id)
            .cloned()
    }

    /// The server behind a media server source, for library and progress work.
    pub async fn media_server(
        &self,
        source_id: u64,
    ) -> Result<Option<MediaServerFileSystem>, SourceError> {
        let (_, shared) = self.inner.acquire_fs(source_id).await?;
        Ok(shared.server.clone())
    }

    fn live_server(&self, source_id: u64) -> Option<MediaServerFileSystem> {
        self.inner
            .runtime_existing(source_id)?
            .shared()?
            .server
            .clone()
    }

    /// The name of a server entry already seen. `None` for other sources,
    /// whose paths end in their names.
    pub fn known_name(&self, source_id: u64, path: &str) -> Option<String> {
        self.live_server(source_id)?.known_name(path)
    }

    /// Keeps a name read from a listing of a server source.
    pub fn note_name(&self, source_id: u64, path: &str, name: &str) {
        if let Some(server) = self.live_server(source_id) {
            server.note_name(path, name);
        }
    }

    /// Asks a server for the name of `path`, so that `known_name` has it.
    /// Does nothing for other sources. A failure only costs the name.
    pub async fn load_name(&self, source_id: u64, path: &str) {
        if let Ok(Some(server)) = self.media_server(source_id).await {
            let _ = velox_protocol::FileSystem::stat(&server, path).await;
        }
    }

    /// A server video and its subtitle files, asking for that item only.
    /// `None` when the source is not a media server.
    pub async fn companion_entries(
        &self,
        source_id: u64,
        path: &str,
    ) -> Result<Option<Vec<velox_protocol::DirEntry>>, SourceError> {
        let (_, shared) = self.inner.acquire_fs(source_id).await?;
        let Some(server) = &shared.server else {
            return Ok(None);
        };
        server
            .companions(path)
            .await
            .map(Some)
            .map_err(|error| self.map_protocol_for_source(source_id, error))
    }

    async fn remove(&self, source_id: u64, synced: bool) -> Result<(), SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        let lifecycle_guard = runtime.lifecycle.lock().await;
        let previously_removed = runtime.removed.load(Ordering::SeqCst);
        // Taken before the connection goes, to stop it keeping a session.
        let live = runtime.shared().and_then(|shared| shared.server.clone());
        if let Some(server) = &live {
            server.retire();
        }
        let server_source = crate::db_async::get_source(Arc::clone(&self.inner.db), source_id)
            .await
            .ok()
            .flatten()
            .filter(|source| matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby));
        runtime.reset_connection(Some(true), |state| {
            state.clear_connecting();
        });
        let db = Arc::clone(&self.inner.db);
        let removed = if synced {
            crate::db_async::remove_synced_source(db, source_id).await
        } else {
            crate::db_async::remove_source(db, source_id).await
        };
        if matches!(removed, Ok(Some(_))) {
            if let Some(source) = &server_source {
                self.forget_session(source).await;
            }
        }
        let removed = match removed {
            Ok(Some(removed)) => removed,
            Ok(None) => return Err(SourceError::NotFound),
            Err(error) => {
                runtime.removed.store(previously_removed, Ordering::SeqCst);
                return Err(error);
            }
        };
        drop(lifecycle_guard);
        if let Some(cache) = &self.inner.cache {
            let _ = cache.remove_source(source_id).await;
        }
        if let Some(reference) = removed.credential_ref {
            let _ = self.inner.secrets.delete(&reference).await;
        }
        self.inner.scheduler_notify.notify_one();
        Ok(())
    }

    pub async fn clean_orphan_secrets(&self) -> Result<usize, SourceError> {
        let all_references = self.inner.secrets.list().await?;
        let pending = self.inner.secrets.pending_snapshot();
        let active =
            crate::db_async::list_active_credential_refs(Arc::clone(&self.inner.db)).await?;
        self.inner
            .secrets
            .remove_orphans_from(all_references, &active, &pending)
            .await
    }

    pub async fn open_folder(
        &self,
        source_id: u64,
        path: &str,
        query: FolderQuery,
    ) -> Result<FolderCursor, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        self.inner.ensure_active(&runtime).await?;
        if self.inner.runtime_blocked(&runtime) {
            return Err(SourceError::WrongPassword);
        }
        let fs = self.file_system(source_id);
        let (account, trusted) = self.inner.source_identity(source_id, &runtime).await?;
        let map_account = account.clone();
        let map_trusted = trusted.clone();
        let map_error: crate::browse::ErrorMapper =
            Arc::new(move |error| map_protocol_error(error, &map_trusted, map_account.as_deref()));
        open_folder_cursor(OpenFolderParams {
            fs,
            source_id: Some(source_id),
            cache: self.inner.cache.clone(),
            db: Arc::clone(&self.inner.db),
            clock: Arc::clone(&self.inner.clock),
            path: path.to_string(),
            query,
            map_error,
        })
        .await
    }

    /// What a folder holds, for looking around a file known to be in it.
    ///
    /// A kept listing answers without asking the source, unless it is cut
    /// short or lacks `holding`, a name the folder has to show. Otherwise the
    /// folder is read, once. No entry is asked about by itself.
    pub async fn folder_entries(
        &self,
        source_id: u64,
        path: &str,
        holding: Option<&str>,
    ) -> Result<Vec<velox_protocol::DirEntry>, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        self.inner.ensure_active(&runtime).await?;
        let kept = match &self.inner.cache {
            Some(cache) => cache.load_raw(source_id, path).await,
            None => None,
        };
        if let Some(kept) = kept {
            let shows =
                // Server entries are named by title; their paths end in what is meant.
                holding.is_none_or(|name| {
                    kept.entries
                        .iter()
                        .any(|entry| entry.path.rsplit('/').next() == Some(name))
                });
            if shows && !kept.truncated {
                return Ok(kept.entries);
            }
        }
        if self.inner.runtime_blocked(&runtime) {
            return Err(SourceError::WrongPassword);
        }
        let failed = |error| self.map_protocol_for_source(source_id, error);
        let fs = self.file_system(source_id);
        let mut listing = fs.list(path).await.map_err(failed)?;
        let mut entries = Vec::new();
        while let Some(batch) = listing.next_batch().await {
            entries.extend(batch.map_err(failed)?);
        }
        Ok(entries)
    }

    pub async fn summarize(
        &self,
        source_id: u64,
        paths: Vec<String>,
    ) -> Result<FolderSummarizer, SourceError> {
        let (runtime, shared) = self.inner.acquire_fs(source_id).await?;
        let fs = self.file_system(source_id);
        let source_key = format!(
            "{}:{}:{}",
            source_id, shared.canonical, shared.credential_identity
        );
        let is_offline: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
            runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .status
                == SourceState::Offline
        });
        Ok(crate::summarize::spawn_summarizer(
            fs,
            Arc::clone(&self.inner.clock),
            source_key,
            shared.account.clone(),
            shared.trusted.clone(),
            Some(Arc::clone(&self.inner.summary_cache)),
            paths,
            false,
            self.inner.config.check_timeout,
            Some(is_offline),
        ))
    }

    pub async fn suggest_folders(
        &self,
        source_id: u64,
    ) -> Result<crate::FolderSuggestions, SourceError> {
        let (_runtime, shared) = self.inner.acquire_fs(source_id).await?;
        if let Some(server) = &shared.server {
            return Ok(crate::suggest::server_libraries(server).await);
        }
        let is_smb_server =
            shared.kind == velox_model::library::SourceKind::Smb && shared.parsed.share.is_none();
        let fs = self.file_system(source_id);
        let root_name =
            crate::suggest::source_root_name(&shared.parsed, shared.real_path.as_deref());
        let mut found = crate::suggest::suggest_folders_with_options(
            fs,
            is_smb_server,
            Arc::clone(&self.inner.clock),
            shared.account.clone(),
            false,
            root_name,
        )
        .await;
        let listed = std::mem::take(&mut found.listed);
        crate::connect::record_listed(Arc::clone(&self.inner.db), source_id, listed).await;
        Ok(found)
    }

    pub async fn open_media(
        &self,
        source_id: u64,
        path: &str,
    ) -> Result<Arc<dyn MediaSource>, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        self.inner.ensure_active(&runtime).await?;
        let fs = self.file_system(source_id);
        match fs.open(path).await {
            Ok(source) => Ok(source),
            Err(error) => {
                if runtime.removed.load(Ordering::SeqCst) {
                    return Err(SourceError::SourceRemoved);
                }
                Err(self.map_protocol_for_source(source_id, error))
            }
        }
    }

    pub async fn read_small(
        &self,
        source_id: u64,
        path: &str,
        max_bytes: u64,
    ) -> Result<bytes::Bytes, SourceError> {
        let runtime = self.inner.runtime_entry(source_id);
        self.inner.ensure_active(&runtime).await?;
        let fs = self.file_system(source_id);
        match fs.read_small(path, max_bytes).await {
            Ok(bytes) => Ok(bytes),
            Err(error) => {
                if runtime.removed.load(Ordering::SeqCst) {
                    return Err(SourceError::SourceRemoved);
                }
                Err(self.map_protocol_for_source(source_id, error))
            }
        }
    }

    pub async fn real_path(
        &self,
        source_id: u64,
        path: &str,
    ) -> Result<Option<PathBuf>, SourceError> {
        let (_runtime, shared) = self.inner.acquire_fs(source_id).await?;
        let Some(root) = &shared.real_path else {
            return Ok(None);
        };
        let segments = velox_protocol::path_segments(path).map_err(|_| SourceError::Other)?;
        let mut full = PathBuf::from(root);
        for segment in segments {
            full.push(segment);
        }
        Ok(Some(full))
    }

    fn map_protocol_for_source(
        &self,
        source_id: u64,
        error: velox_protocol::ProtocolError,
    ) -> SourceError {
        let (account, trusted) = match self.inner.current_shared(source_id) {
            Some(shared) => (shared.account.clone(), shared.trusted.clone()),
            None => (None, Vec::new()),
        };
        map_protocol_error(error, &trusted, account.as_deref())
    }
}

fn schedule_network_change(inner: Arc<ManagerInner>) {
    let token = CancellationToken::new();
    {
        let mut guard = inner
            .network_cancel
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(old) = guard.take() {
            old.cancel();
        }
        *guard = Some(token.clone());
    }
    let handle = inner.handle.clone();
    let deadline = inner.clock.now_monotonic() + Duration::from_secs(1);
    handle.spawn(async move {
        tokio::select! {
            _ = token.cancelled() => return,
            _ = inner.clock.sleep_until(deadline) => {}
        }
        if !inner.foreground.load(Ordering::SeqCst) {
            inner.pending_network_change.store(true, Ordering::SeqCst);
            return;
        }
        let sources = match crate::db_async::list_sources(Arc::clone(&inner.db)).await {
            Ok(sources) => sources,
            Err(_) => return,
        };
        let mut ids = Vec::with_capacity(sources.len());
        for source in &sources {
            let runtime = inner.runtime_entry(source.id);
            inner.invalidate_for_network(&runtime);
            ids.push(source.id);
        }
        run_fresh_checks(Arc::clone(&inner), ids).await;
    });
}

fn spawn_foreground_checks(inner: Arc<ManagerInner>, long_background: bool) {
    let handle = inner.handle.clone();
    handle.spawn(async move {
        let sources = match crate::db_async::list_sources(Arc::clone(&inner.db)).await {
            Ok(sources) => sources,
            Err(_) => return,
        };
        let mut ids = Vec::new();
        for source in sources {
            let Some(runtime) = inner.runtime_existing(source.id) else {
                continue;
            };
            let status = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .status
                .clone();
            let due = (long_background && status == SourceState::Online)
                || status == SourceState::KeychainUnavailable;
            if due {
                inner.invalidate_for_network(&runtime);
                ids.push(source.id);
            }
        }
        run_fresh_checks(inner, ids).await;
    });
}

async fn run_fresh_checks(inner: Arc<ManagerInner>, ids: Vec<u64>) {
    for chunk in ids.chunks(4) {
        let mut handles = Vec::new();
        for id in chunk {
            let inner_clone = Arc::clone(&inner);
            let id = *id;
            handles.push(inner.handle.spawn(async move {
                let _ = inner_clone.check_source_fresh(id).await;
            }));
        }
        for handle in handles {
            let _ = handle.await;
        }
    }
}
