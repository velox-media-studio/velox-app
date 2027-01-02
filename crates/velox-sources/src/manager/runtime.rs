use crate::media_server::{MediaServerFileSystem, ServerProblem, ServerSpec, SessionStore};
use crate::secret::Secret;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokio::sync::{oneshot, Notify};
use tokio_util::sync::CancellationToken;
use velox_model::library::{Source, SourceKind};
use velox_protocol::FileSystem;
use velox_storage::VeloxDatabase;

use crate::address::ParsedAddress;
use crate::backend::BackendFactory;
use crate::cache::DirectoryCache;
use crate::clock::Clock;
use crate::error::SourceError;
use crate::local::{LocalRootGuard, LocalRoots};
use crate::notify::StatusNotifier;
use crate::options::SourceOptions;
use crate::secret::SecretService;
use crate::summarize::SummaryCache;

use super::{SourceManagerConfig, SourceState, SourceStatusInfo};

pub(crate) struct SharedSource {
    pub parsed: ParsedAddress,
    pub canonical: String,
    pub fs: Arc<dyn FileSystem>,
    pub _guard: Option<LocalRootGuard>,
    pub real_path: Option<PathBuf>,
    pub account: Option<String>,
    pub trusted: Vec<String>,
    pub kind: SourceKind,
    pub generation: u64,
    pub credential_identity: String,
    pub server: Option<MediaServerFileSystem>,
}

pub(crate) struct RuntimeState {
    pub status: SourceState,
    pub previous_status: Option<SourceState>,
    pub last_connected_at_epoch_sec: Option<i64>,
    pub last_persisted_connected: Option<i64>,
    pub available_written: Option<bool>,
    pub blocked: bool,
    pub blocked_at_mono: Option<Duration>,
    pub auto_stage: u8,
    pub next_auth_retry_mono: Option<Duration>,
    pub allow_once: bool,
    pub offline_retry_index: usize,
    pub next_offline_retry_mono: Option<Duration>,
    pub next_not_found_retry_mono: Option<Duration>,
    pub last_check_finished_mono: Option<Duration>,
    pub last_check_result: Option<Result<(), SourceError>>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            status: SourceState::Unknown,
            previous_status: None,
            last_connected_at_epoch_sec: None,
            last_persisted_connected: None,
            available_written: None,
            blocked: false,
            blocked_at_mono: None,
            auto_stage: 0,
            next_auth_retry_mono: None,
            allow_once: false,
            offline_retry_index: 0,
            next_offline_retry_mono: None,
            next_not_found_retry_mono: None,
            last_check_finished_mono: None,
            last_check_result: None,
        }
    }
}

impl RuntimeState {
    /// Puts back the status shown before "connecting"; the check that would
    /// have replaced it no longer counts.
    pub(crate) fn clear_connecting(&mut self) -> bool {
        if self.status != SourceState::Connecting {
            return false;
        }
        self.status = self.previous_status.take().unwrap_or(SourceState::Unknown);
        true
    }
}

pub(crate) enum CheckWaitResult {
    Done(Result<(), SourceError>),
    Stale,
}

pub(crate) struct ActiveCheck {
    pub(crate) token: u64,
    pub(crate) generation: u64,
    pub(crate) waiters: Vec<oneshot::Sender<CheckWaitResult>>,
}

pub(crate) struct CheckFlight {
    pub(crate) active: Option<ActiveCheck>,
    pub(crate) next_token: u64,
}

pub(crate) struct ConnectionSlot {
    pub generation: u64,
    pub shared: Option<Arc<SharedSource>>,
}

pub(crate) struct SourceRuntime {
    pub id: u64,
    pub removed: AtomicBool,
    pub connection: RwLock<ConnectionSlot>,
    pub(crate) build_lock: tokio::sync::Mutex<()>,
    pub modify: Arc<tokio::sync::Mutex<()>>,
    pub lifecycle: tokio::sync::Mutex<()>,
    pub state: Mutex<RuntimeState>,
    pub(crate) check: Mutex<CheckFlight>,
    /// Serializes the status columns written to the database, so that an
    /// older write cannot land after a newer one.
    persist: tokio::sync::Mutex<()>,
    #[cfg(test)]
    pub(crate) pause: Mutex<Option<PauseHook>>,
}

/// Lets a test stop a thread between two steps.
#[cfg(test)]
pub(crate) type PauseHook = Arc<dyn Fn(&'static str) + Send + Sync>;

impl SourceRuntime {
    fn new(id: u64) -> Self {
        Self {
            id,
            removed: AtomicBool::new(false),
            connection: RwLock::new(ConnectionSlot {
                generation: 0,
                shared: None,
            }),
            build_lock: tokio::sync::Mutex::new(()),
            modify: Arc::new(tokio::sync::Mutex::new(())),
            lifecycle: tokio::sync::Mutex::new(()),
            state: Mutex::new(RuntimeState::default()),
            check: Mutex::new(CheckFlight {
                active: None,
                next_token: 1,
            }),
            persist: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            pause: Mutex::new(None),
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.connection
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .generation
    }

    pub(crate) fn shared(&self) -> Option<Arc<SharedSource>> {
        self.connection
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shared
            .clone()
    }

    pub(crate) fn is_generation_current(&self, generation: u64) -> bool {
        !self.removed.load(Ordering::SeqCst) && self.generation() == generation
    }

    #[cfg(test)]
    pub(crate) fn pause_point(&self, name: &'static str) {
        let hook = self
            .pause
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if let Some(hook) = hook {
            hook(name);
        }
    }

    /// Wakes the waiters of a check of an older generation. A check already
    /// started on `generation` or a later one is left alone.
    pub(crate) fn expire_stale_check_waiters(&self, generation: u64) {
        let waiters = {
            let mut flight = self
                .check
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            flight
                .active
                .take_if(|active| active.generation < generation)
                .map(|active| active.waiters)
                .unwrap_or_default()
        };
        for waiter in waiters {
            let _ = waiter.send(CheckWaitResult::Stale);
        }
    }

    /// Starts a new generation without a connection and rewrites the state in
    /// the same critical section: whoever sees the new generation also sees the
    /// new state, so a result obtained on it cannot be overwritten afterwards.
    /// Waiters of the old generation are woken only after that.
    pub(crate) fn reset_connection(
        &self,
        removed: Option<bool>,
        edit: impl FnOnce(&mut RuntimeState),
    ) -> u64 {
        let (generation, old) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut connection = self
                .connection
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(removed) = removed {
                self.removed.store(removed, Ordering::SeqCst);
            }
            connection.generation = connection.generation.wrapping_add(1);
            edit(&mut state);
            (connection.generation, connection.shared.take())
        };
        #[cfg(test)]
        self.pause_point("reset");
        self.expire_stale_check_waiters(generation);
        drop(old);
        generation
    }

    #[cfg(test)]
    pub(crate) fn bump_generation(&self) {
        let mut connection = self
            .connection
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        connection.generation = connection.generation.wrapping_add(1);
    }

    pub(crate) fn take_shared_if_generation_silent(
        &self,
        generation: u64,
    ) -> (bool, Option<Arc<SharedSource>>) {
        let mut connection = self
            .connection
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if connection.generation != generation {
            return (false, None);
        }
        let old = connection.shared.take();
        connection.generation = connection.generation.wrapping_add(1);
        (true, old)
    }
}

pub(crate) struct ManagerInner {
    pub db: Arc<VeloxDatabase>,
    pub secrets: SecretService,
    pub cache: Option<Arc<DirectoryCache>>,
    pub clock: Arc<dyn Clock>,
    pub factory: Arc<dyn BackendFactory>,
    pub local_roots: Arc<dyn LocalRoots>,
    pub config: SourceManagerConfig,
    pub runtimes: Mutex<HashMap<u64, Arc<SourceRuntime>>>,
    pub notifier: Mutex<Option<Arc<StatusNotifier>>>,
    pub foreground: AtomicBool,
    pub scheduler_notify: Arc<Notify>,
    pub network_cancel: Mutex<Option<CancellationToken>>,
    pub background_since: Mutex<Option<Duration>>,
    pub pending_network_change: AtomicBool,
    pub summary_cache: Arc<SummaryCache>,
    pub handle: tokio::runtime::Handle,
    dedicated_runtime: Mutex<Option<tokio::runtime::Runtime>>,
    /// What media servers show this device as.
    pub device_name: Mutex<Option<String>>,
    pub install_id: tokio::sync::OnceCell<String>,
    /// Why the last change of a server connection failed, by source. Says
    /// nothing about the saved source.
    pub edit_problems: Mutex<HashMap<u64, ServerProblem>>,
}

impl ManagerInner {
    pub(crate) fn new(
        db: Arc<VeloxDatabase>,
        secrets: SecretService,
        cache: Option<Arc<DirectoryCache>>,
        clock: Arc<dyn Clock>,
        factory: Arc<dyn BackendFactory>,
        local_roots: Arc<dyn LocalRoots>,
        config: SourceManagerConfig,
    ) -> Arc<Self> {
        let (handle, dedicated_runtime) = match tokio::runtime::Handle::try_current() {
            Ok(handle) => (handle, None),
            Err(_) => {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .thread_name("velox-sources-rt")
                    .build()
                    .expect("build source manager runtime");
                let handle = runtime.handle().clone();
                (handle, Some(runtime))
            }
        };
        Arc::new(Self {
            db,
            secrets,
            cache,
            clock,
            factory,
            local_roots,
            config,
            runtimes: Mutex::new(HashMap::new()),
            notifier: Mutex::new(None),
            foreground: AtomicBool::new(true),
            scheduler_notify: Arc::new(Notify::new()),
            network_cancel: Mutex::new(None),
            background_since: Mutex::new(None),
            pending_network_change: AtomicBool::new(false),
            summary_cache: Arc::new(SummaryCache::new()),
            handle,
            dedicated_runtime: Mutex::new(dedicated_runtime),
            device_name: Mutex::new(None),
            install_id: tokio::sync::OnceCell::new(),
            edit_problems: Mutex::new(HashMap::new()),
        })
    }

    /// Everything needed to reach a server, without reaching it.
    pub(crate) async fn server_spec(
        &self,
        kind: SourceKind,
        address: String,
        username: String,
        password: Secret,
        trusted: Vec<String>,
        sessions: Option<SessionStore>,
    ) -> Result<ServerSpec, SourceError> {
        let install_id = self
            .install_id
            .get_or_try_init(|| crate::db_async::install_id(Arc::clone(&self.db)))
            .await?
            .clone();
        let device_name = self
            .device_name
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
            .unwrap_or_else(|| "Velox".to_string());
        Ok(ServerSpec {
            kind,
            address,
            username,
            password,
            trusted_cert_fingerprints: trusted,
            device_name,
            install_id,
            sessions,
            server_id: None,
            request_timeout: self.config.server_request_timeout,
        })
    }

    pub(crate) fn session_store(&self, source_id: u64) -> SessionStore {
        SessionStore {
            secrets: self.secrets.clone(),
            reference: format!("velox.session.{source_id}"),
        }
    }

    pub(crate) fn runtime_entry(self: &Arc<Self>, source_id: u64) -> Arc<SourceRuntime> {
        let mut map = self
            .runtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.entry(source_id)
            .or_insert_with(|| Arc::new(SourceRuntime::new(source_id)))
            .clone()
    }

    pub(crate) fn runtime_existing(&self, source_id: u64) -> Option<Arc<SourceRuntime>> {
        self.runtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&source_id)
            .cloned()
    }

    fn all_runtimes(&self) -> Vec<Arc<SourceRuntime>> {
        self.runtimes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect()
    }

    pub(crate) fn now_mono(&self) -> Duration {
        self.clock.now_monotonic()
    }

    pub(crate) fn current_shared(&self, source_id: u64) -> Option<Arc<SharedSource>> {
        self.runtime_existing(source_id)?.shared()
    }

    pub(crate) fn runtime_blocked(&self, runtime: &SourceRuntime) -> bool {
        runtime
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .blocked
    }

    pub(crate) fn notify_runtime(&self, runtime: &SourceRuntime) {
        let notifier = self
            .notifier
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(notifier) = notifier else {
            return;
        };
        // Read and queue under one lock: the queue keeps the latest entry per
        // source, so an older state must not be queued after a newer one.
        let state = runtime
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let info = SourceStatusInfo {
            source_id: runtime.id,
            state: state.status.clone(),
            last_connected_at_epoch_sec: state.last_connected_at_epoch_sec,
        };
        #[cfg(test)]
        runtime.pause_point("notify");
        notifier.notify(info);
    }

    pub(crate) fn generation_is_current(&self, runtime: &SourceRuntime, generation: u64) -> bool {
        runtime.is_generation_current(generation)
    }

    pub(crate) async fn write_available_if_changed(
        &self,
        runtime: &SourceRuntime,
        generation: u64,
        available: bool,
    ) {
        let _persist = runtime.persist.lock().await;
        if !self.generation_is_current(runtime, generation) {
            return;
        }
        let need = {
            let state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.available_written != Some(available)
        };
        if !need {
            return;
        }
        if crate::db_async::set_source_available(Arc::clone(&self.db), runtime.id, available)
            .await
            .is_ok()
        {
            // Recorded even if the generation moved on: it is what the database
            // holds now.
            runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .available_written = Some(available);
        }
    }

    async fn persist_last_connected(&self, runtime: &SourceRuntime, generation: u64, epoch: i64) {
        let _persist = runtime.persist.lock().await;
        if !self.generation_is_current(runtime, generation) {
            return;
        }
        let need = {
            let state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.last_persisted_connected != Some(epoch)
        };
        if !need {
            return;
        }
        if crate::db_async::set_source_last_connected_at(Arc::clone(&self.db), runtime.id, epoch)
            .await
            .is_ok()
        {
            runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .last_persisted_connected = Some(epoch);
        }
    }

    pub(crate) async fn mark_online(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
    ) -> bool {
        self.mark_online_inner(runtime, generation, false).await
    }

    pub(crate) async fn mark_check_online(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
    ) -> bool {
        self.mark_online_inner(runtime, generation, true).await
    }

    async fn mark_online_inner(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
        clear_blocked: bool,
    ) -> bool {
        let now_epoch = self.clock.now_epoch_sec();
        let (changed, last_connected, persist_due) = {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, generation) {
                return false;
            }
            if state.blocked && !clear_blocked {
                return true;
            }
            let previous = state.status.clone();
            let changed = previous != SourceState::Online;
            if changed {
                state.previous_status = None;
            }
            state.status = SourceState::Online;
            state.last_connected_at_epoch_sec = Some(now_epoch);
            if clear_blocked {
                state.blocked = false;
                state.blocked_at_mono = None;
                state.auto_stage = 0;
                state.next_auth_retry_mono = None;
                state.allow_once = false;
            }
            state.offline_retry_index = 0;
            state.next_offline_retry_mono = None;
            state.next_not_found_retry_mono = None;
            state.last_check_result = Some(Ok(()));
            let persist_due = match state.last_persisted_connected {
                None => true,
                Some(last) => now_epoch.saturating_sub(last) >= 600,
            };
            (changed, state.last_connected_at_epoch_sec, persist_due)
        };
        self.write_available_if_changed(runtime, generation, true)
            .await;
        if persist_due {
            if let Some(last) = last_connected {
                self.persist_last_connected(runtime, generation, last).await;
            }
        }
        if changed {
            self.notify_runtime(runtime);
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn set_status_only(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
        status: SourceState,
        available: Option<bool>,
        schedule_offline: bool,
        schedule_not_found: bool,
    ) -> bool {
        let now_mono = self.now_mono();
        let (changed, previous_online, last_connected) = {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, generation) {
                return false;
            }
            let status = if state.blocked && status != SourceState::WrongPassword {
                SourceState::WrongPassword
            } else {
                status
            };
            let previous = state.status.clone();
            let effective_previous = if previous == SourceState::Connecting {
                state
                    .previous_status
                    .take()
                    .unwrap_or(SourceState::Connecting)
            } else {
                state.previous_status = None;
                previous.clone()
            };
            if schedule_offline {
                if effective_previous == SourceState::Offline {
                    state.offline_retry_index = state.offline_retry_index.saturating_add(1);
                } else {
                    state.offline_retry_index = 0;
                }
                let delay = match state.offline_retry_index {
                    0 => 5,
                    1 => 15,
                    2 => 30,
                    _ => 60,
                };
                state.next_offline_retry_mono = Some(now_mono + Duration::from_secs(delay));
            } else if status != SourceState::Offline {
                state.next_offline_retry_mono = None;
            }
            if schedule_not_found {
                state.next_not_found_retry_mono = Some(now_mono + Duration::from_secs(60));
            } else if status != SourceState::NotFound {
                state.next_not_found_retry_mono = None;
            }
            let changed = effective_previous != status;
            state.status = status;
            (
                changed,
                effective_previous == SourceState::Online,
                state.last_connected_at_epoch_sec,
            )
        };
        if let Some(available) = available {
            self.write_available_if_changed(runtime, generation, available)
                .await;
        }
        if previous_online {
            if let Some(last) = last_connected {
                self.persist_last_connected(runtime, generation, last).await;
            }
        }
        if changed {
            self.notify_runtime(runtime);
        }
        self.scheduler_notify.notify_one();
        previous_online
    }

    pub(crate) async fn set_wrong_secret(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
    ) {
        let now_mono = self.now_mono();
        let server = runtime
            .shared()
            .is_some_and(|shared| shared.server.is_some());
        {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, generation) {
                return;
            }
            if !state.blocked {
                state.blocked = true;
                state.blocked_at_mono = Some(now_mono);
                state.auto_stage = 0;
                // A media server locks an account after a few wrong passwords,
                // so it is never tried again unasked.
                state.next_auth_retry_mono = (!server).then(|| now_mono + Duration::from_secs(600));
            }
            state.next_offline_retry_mono = None;
            state.next_not_found_retry_mono = None;
            state.allow_once = false;
        }
        self.set_status_only(
            runtime,
            generation,
            SourceState::WrongPassword,
            Some(false),
            false,
            false,
        )
        .await;
        self.scheduler_notify.notify_one();
    }

    pub(crate) async fn set_certificate_error(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
        error: SourceError,
    ) -> SourceError {
        let status = match &error {
            SourceError::CertificateUntrusted(info) => {
                SourceState::CertificateUntrusted(info.clone())
            }
            SourceError::CertificateChanged {
                expected,
                presented,
            } => SourceState::CertificateChanged {
                expected: expected.clone(),
                presented: presented.clone(),
            },
            _ => SourceState::Unknown,
        };
        self.set_status_only(runtime, generation, status, Some(false), false, false)
            .await;
        error
    }

    pub(crate) async fn set_keychain_error(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        generation: u64,
        error: SourceError,
    ) -> SourceError {
        let previous_online = {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, generation) {
                return error;
            }
            let previous = state.status.clone();
            state.status = SourceState::KeychainUnavailable;
            previous == SourceState::Online
        };
        self.write_available_if_changed(runtime, generation, false)
            .await;
        if previous_online {
            let last = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .last_connected_at_epoch_sec;
            if let Some(last) = last {
                self.persist_last_connected(runtime, generation, last).await;
            }
        }
        self.scheduler_notify.notify_one();
        self.notify_runtime(runtime);
        error
    }

    pub(crate) async fn invalidate_runtime(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        notify_unknown: bool,
    ) {
        runtime.reset_connection(None, |state| {
            state.status = SourceState::Unknown;
            state.previous_status = None;
            state.blocked = false;
            state.blocked_at_mono = None;
            state.auto_stage = 0;
            state.next_auth_retry_mono = None;
            state.allow_once = false;
            state.next_offline_retry_mono = None;
            state.next_not_found_retry_mono = None;
            state.last_check_finished_mono = None;
            state.last_check_result = None;
        });
        if notify_unknown && !runtime.removed.load(Ordering::SeqCst) {
            self.notify_runtime(runtime);
        }
    }

    pub(crate) fn invalidate_for_network(&self, runtime: &SourceRuntime) {
        if runtime.removed.load(Ordering::SeqCst) {
            return;
        }
        let mut connecting_cleared = false;
        runtime.reset_connection(None, |state| {
            state.last_check_finished_mono = None;
            state.last_check_result = None;
            connecting_cleared = state.clear_connecting();
        });
        if connecting_cleared {
            self.notify_runtime(runtime);
        }
    }

    pub(crate) async fn record_saved_online(self: &Arc<Self>, source: Source) {
        let runtime = self.runtime_entry(source.id);
        let _lifecycle = runtime.lifecycle.lock().await;
        // Only an active row may be marked online. Re-adding a removed source
        // with the same address reuses its id, so clear the removed flag here.
        match crate::db_async::get_source(Arc::clone(&self.db), source.id).await {
            Ok(Some(_)) => {}
            _ => return,
        }
        let now = self.clock.now_epoch_sec();
        let now_mono = self.now_mono();
        // Held from before the new generation starts: a check on it may report
        // the opposite, and its write has to land after these.
        let persist = runtime.persist.lock().await;
        let generation = runtime.reset_connection(Some(false), |state| {
            state.status = SourceState::Online;
            state.previous_status = None;
            state.last_connected_at_epoch_sec = Some(now);
            state.blocked = false;
            state.blocked_at_mono = None;
            state.auto_stage = 0;
            state.next_auth_retry_mono = None;
            state.allow_once = false;
            state.offline_retry_index = 0;
            state.next_offline_retry_mono = None;
            state.next_not_found_retry_mono = None;
            state.last_check_result = Some(Ok(()));
            state.last_check_finished_mono = Some(now_mono);
            state.available_written = Some(true);
            state.last_persisted_connected = Some(now);
        });
        let _ = crate::db_async::set_source_available(Arc::clone(&self.db), source.id, true).await;
        let _ = crate::db_async::set_source_last_connected_at(Arc::clone(&self.db), source.id, now)
            .await;
        drop(persist);
        if self.generation_is_current(&runtime, generation) {
            self.notify_runtime(&runtime);
        }
        self.scheduler_notify.notify_one();
    }

    pub(crate) async fn ensure_active(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
    ) -> Result<(), SourceError> {
        if !runtime.removed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let _guard = runtime.lifecycle.lock().await;
        if !runtime.removed.load(Ordering::SeqCst) {
            return Ok(());
        }
        match crate::db_async::get_source(Arc::clone(&self.db), runtime.id).await? {
            Some(source) => {
                runtime.reset_connection(Some(false), |state| {
                    state.status = SourceState::Unknown;
                    state.previous_status = None;
                    state.blocked = false;
                    state.blocked_at_mono = None;
                    state.auto_stage = 0;
                    state.next_auth_retry_mono = None;
                    state.allow_once = false;
                    state.next_offline_retry_mono = None;
                    state.next_not_found_retry_mono = None;
                    state.last_check_finished_mono = None;
                    state.last_check_result = None;
                    state.available_written = Some(source.available);
                    if state.last_connected_at_epoch_sec.is_none() {
                        state.last_connected_at_epoch_sec = source.last_connected_at_epoch_sec;
                    }
                    if state.last_persisted_connected.is_none() {
                        state.last_persisted_connected = source.last_connected_at_epoch_sec;
                    }
                });
                Ok(())
            }
            None => Err(SourceError::SourceRemoved),
        }
    }

    pub(crate) async fn source_identity(
        self: &Arc<Self>,
        source_id: u64,
        runtime: &Arc<SourceRuntime>,
    ) -> Result<(Option<String>, Vec<String>), SourceError> {
        if let Some(shared) = runtime.shared() {
            return Ok((shared.account.clone(), shared.trusted.clone()));
        }
        let source = crate::db_async::get_source(Arc::clone(&self.db), source_id)
            .await?
            .ok_or_else(|| {
                if runtime.removed.load(Ordering::SeqCst) {
                    SourceError::SourceRemoved
                } else {
                    SourceError::NotFound
                }
            })?;
        let options = SourceOptions::from_json_str(&source.options);
        Ok((
            options.username.clone(),
            options.trusted_cert_fingerprints.clone(),
        ))
    }

    pub(crate) fn all_runtime_list(&self) -> Vec<Arc<SourceRuntime>> {
        self.all_runtimes()
    }
}

impl Drop for ManagerInner {
    fn drop(&mut self) {
        self.scheduler_notify.notify_waiters();
        let runtime = self
            .dedicated_runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(runtime) = runtime {
            let _ = std::thread::Builder::new()
                .name("velox-sources-drop".into())
                .spawn(move || drop(runtime));
        }
    }
}
