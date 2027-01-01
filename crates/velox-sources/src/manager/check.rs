use crate::backend::BuiltFs;
use crate::media_server::{MediaServerFileSystem, SERVER_ID_OPTION};
use crate::options::LoginMethod;
use crate::secret::Secret;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use velox_model::library::SourceKind;
use velox_protocol::ProtocolError;

use crate::address::SourceAddress;
use crate::backend::BackendSpec;
use crate::connect::map_protocol_error;
use crate::error::SourceError;
use crate::local::LocalRootGuard;
use crate::options::SourceOptions;

use super::file_system::source_to_protocol;
use super::runtime::{ActiveCheck, CheckWaitResult, ManagerInner, SharedSource, SourceRuntime};
use super::{SourceState, SourceStatusInfo};

enum CheckCall {
    Done(Result<(), SourceError>),
    Stale,
}

impl ManagerInner {
    pub(crate) async fn build_or_get_shared(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
    ) -> Result<Arc<SharedSource>, SourceError> {
        if runtime.removed.load(Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        if let Some(shared) = runtime.shared() {
            return Ok(shared);
        }
        let _build_guard = runtime.build_lock.lock().await;
        if runtime.removed.load(Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        if let Some(shared) = runtime.shared() {
            return Ok(shared);
        }
        let started_generation = runtime.generation();
        let source = match crate::db_async::get_source(Arc::clone(&self.db), runtime.id).await? {
            Some(source) => source,
            None => {
                return if runtime.removed.load(Ordering::SeqCst) {
                    Err(SourceError::SourceRemoved)
                } else {
                    Err(SourceError::NotFound)
                }
            }
        };
        {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.available_written.is_none() {
                state.available_written = Some(source.available);
            }
            if state.last_connected_at_epoch_sec.is_none() {
                state.last_connected_at_epoch_sec = source.last_connected_at_epoch_sec;
            }
            if state.last_persisted_connected.is_none() {
                state.last_persisted_connected = source.last_connected_at_epoch_sec;
            }
        }
        let parsed_address = SourceAddress::parse(source.kind, &source.address).ok();
        let options = SourceOptions::from_json_str(&source.options);
        let secret = match &source.credential_ref {
            Some(reference) => match self.secrets.load(reference).await {
                Ok(Some(secret)) => Some(secret),
                Ok(None) => {
                    self.set_wrong_secret(runtime, started_generation).await;
                    return Err(SourceError::WrongPassword);
                }
                Err(error) => {
                    return Err(self
                        .set_keychain_error(runtime, started_generation, error)
                        .await)
                }
            },
            None => None,
        };
        let is_server = matches!(source.kind, SourceKind::Jellyfin | SourceKind::Emby);
        let mut server = None;
        let spec = BackendSpec {
            kind: source.kind,
            address: source.address.clone(),
            username: options.username.clone(),
            secret,
            domain: options.domain.clone().or_else(|| {
                parsed_address
                    .as_ref()
                    .and_then(|parsed| parsed.domain.clone())
            }),
            login_method: options.login_method,
            trusted_cert_fingerprints: options.trusted_cert_fingerprints.clone(),
            local_roots: Arc::clone(&self.local_roots),
        };
        let built = if is_server {
            let mut spec = self
                .server_spec(
                    source.kind,
                    source.address.clone(),
                    spec.username.clone().unwrap_or_default(),
                    spec.secret.clone().unwrap_or_else(|| Secret::new("")),
                    spec.trusted_cert_fingerprints.clone(),
                    Some(self.session_store(runtime.id)),
                )
                .await?;
            spec.server_id = options
                .extra
                .get(SERVER_ID_OPTION)
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let fs = MediaServerFileSystem::new(spec);
            server = Some(fs.clone());
            Ok(BuiltFs {
                fs: Arc::new(fs),
                real_path: None,
                guard: None,
                encrypted: source.address.starts_with("https://"),
                canonical_address: source.address.clone(),
                login_method: Some(LoginMethod::ServerPassword),
            })
        } else {
            self.factory.build(&spec)
        };
        let built = match built {
            Ok(built) => built,
            Err(error) => {
                if source.kind == SourceKind::Local {
                    self.set_status_only(
                        runtime,
                        started_generation,
                        SourceState::Offline,
                        Some(false),
                        true,
                        false,
                    )
                    .await;
                    return Err(SourceError::Offline);
                }
                return Err(error);
            }
        };
        let parsed = SourceAddress::parse(source.kind, &built.canonical_address)
            .or_else(|_| SourceAddress::parse(source.kind, &source.address))?;
        let credential_identity = format!(
            "{}:{}:{}",
            source.credential_ref.as_deref().unwrap_or(""),
            options.username.as_deref().unwrap_or(""),
            built
                .login_method
                .map(|method| method.as_str())
                .unwrap_or("")
        );
        let built_fs = Arc::clone(&built.fs);
        let built_real_path = built.real_path.clone();
        let built_canonical = built.canonical_address.clone();
        let make_shared = |generation: u64, guard: Option<LocalRootGuard>| {
            Arc::new(SharedSource {
                parsed: parsed.clone(),
                canonical: built_canonical.clone(),
                fs: Arc::clone(&built_fs),
                _guard: guard,
                real_path: built_real_path.clone(),
                account: options.username.clone(),
                trusted: options.trusted_cert_fingerprints.clone(),
                kind: source.kind,
                generation,
                credential_identity: credential_identity.clone(),
                server: server.clone(),
            })
        };
        let guard = built.guard;
        if runtime.removed.load(Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        let (installed, old) = {
            let mut connection = runtime
                .connection
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if runtime.removed.load(Ordering::SeqCst) {
                return Err(SourceError::SourceRemoved);
            }
            if connection.generation != started_generation {
                // Configuration changed while building: let this caller finish
                // on the old connection without installing it as current.
                return Ok(make_shared(started_generation, guard));
            }
            let generation = connection.generation.wrapping_add(1);
            let installed = make_shared(generation, guard);
            connection.generation = generation;
            let old = connection.shared.replace(Arc::clone(&installed));
            (installed, old)
        };
        runtime.expire_stale_check_waiters(installed.generation);
        drop(old);
        Ok(installed)
    }
}

impl ManagerInner {
    pub(crate) async fn acquire_fs(
        self: &Arc<Self>,
        source_id: u64,
    ) -> Result<(Arc<SourceRuntime>, Arc<SharedSource>), SourceError> {
        let runtime = self.runtime_entry(source_id);
        for _ in 0..8 {
            self.ensure_active(&runtime).await?;
            let shared = self.build_or_get_shared(&runtime).await?;
            if runtime.generation() != shared.generation {
                continue;
            }
            self.prepare_auth(&runtime, &shared).await?;
            if runtime.removed.load(Ordering::SeqCst) {
                return Err(SourceError::SourceRemoved);
            }
            if runtime.generation() != shared.generation {
                continue;
            }
            return Ok((runtime, shared));
        }
        Err(SourceError::Offline)
    }

    async fn prepare_auth(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
    ) -> Result<(), SourceError> {
        if runtime.removed.load(Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        let (blocked, need_check) = {
            let state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                state.blocked,
                matches!(
                    state.status,
                    SourceState::Unknown | SourceState::Connecting | SourceState::Offline
                ),
            )
        };
        if blocked {
            return Err(SourceError::WrongPassword);
        }
        if need_check {
            self.coalesce_check(runtime, shared, false, false, false)
                .await
        } else {
            Ok(())
        }
    }

    pub(crate) async fn coalesce_check(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        user_initiated: bool,
        force_requested: bool,
        fresh: bool,
    ) -> Result<(), SourceError> {
        let mut shared = Arc::clone(shared);
        for _ in 0..8 {
            if runtime.removed.load(Ordering::SeqCst) {
                return Err(SourceError::SourceRemoved);
            }
            if runtime.generation() != shared.generation {
                shared = self.build_or_get_shared(runtime).await?;
                continue;
            }
            match self
                .coalesce_check_once(runtime, &shared, user_initiated, force_requested, fresh)
                .await
            {
                CheckCall::Done(result) => return result,
                CheckCall::Stale => {
                    shared = self.build_or_get_shared(runtime).await?;
                }
            }
        }
        Err(SourceError::Offline)
    }

    async fn coalesce_check_once(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        user_initiated: bool,
        force_requested: bool,
        fresh: bool,
    ) -> CheckCall {
        if runtime.removed.load(Ordering::SeqCst) {
            return CheckCall::Done(Err(SourceError::SourceRemoved));
        }
        if runtime.generation() != shared.generation {
            return CheckCall::Stale;
        }
        let mut force = user_initiated || force_requested || fresh;
        let now = self.now_mono();
        {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, shared.generation) {
                return CheckCall::Stale;
            }
            if state.blocked {
                if state.allow_once {
                    state.allow_once = false;
                    force = true;
                } else if !(user_initiated || force_requested) {
                    return CheckCall::Done(Err(SourceError::WrongPassword));
                }
            }
            if !force {
                if let (Some(finished), Some(result)) = (
                    state.last_check_finished_mono,
                    state.last_check_result.clone(),
                ) {
                    if now.saturating_sub(finished) < Duration::from_secs(2) {
                        if let Err(error) = result {
                            return CheckCall::Done(Err(error));
                        }
                    }
                }
            }
        }
        let generation = shared.generation;
        let (rx, start_token) = {
            let mut flight = runtime
                .check
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut stale_waiters = Vec::new();
            let (tx, rx) = oneshot::channel();
            let start_token = match &mut flight.active {
                Some(active) if active.generation == generation => {
                    active.waiters.push(tx);
                    None
                }
                Some(_) => {
                    if let Some(old) = flight.active.take() {
                        stale_waiters = old.waiters;
                    }
                    let token = flight.next_token;
                    flight.next_token = flight.next_token.wrapping_add(1);
                    flight.active = Some(ActiveCheck {
                        token,
                        generation,
                        waiters: vec![tx],
                    });
                    Some(token)
                }
                None => {
                    let token = flight.next_token;
                    flight.next_token = flight.next_token.wrapping_add(1);
                    flight.active = Some(ActiveCheck {
                        token,
                        generation,
                        waiters: vec![tx],
                    });
                    Some(token)
                }
            };
            drop(flight);
            for waiter in stale_waiters {
                let _ = waiter.send(CheckWaitResult::Stale);
            }
            (rx, start_token)
        };
        if let Some(token) = start_token {
            let inner = Arc::clone(self);
            let runtime_clone = Arc::clone(runtime);
            let shared_clone = Arc::clone(shared);
            self.handle.spawn(async move {
                let result = inner
                    .run_check_once(&runtime_clone, &shared_clone, user_initiated)
                    .await;
                let finished_at = inner.now_mono();
                {
                    let mut state = runtime_clone
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if inner.generation_is_current(&runtime_clone, shared_clone.generation) {
                        state.last_check_finished_mono = Some(finished_at);
                        state.last_check_result = Some(result.clone());
                    }
                }
                let waiters = {
                    let mut flight = runtime_clone
                        .check
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    match &flight.active {
                        Some(active)
                            if active.token == token
                                && active.generation == shared_clone.generation =>
                        {
                            flight
                                .active
                                .take()
                                .map(|active| active.waiters)
                                .unwrap_or_default()
                        }
                        _ => Vec::new(),
                    }
                };
                for tx in waiters {
                    let _ = tx.send(CheckWaitResult::Done(result.clone()));
                }
            });
        }
        match rx.await {
            Ok(CheckWaitResult::Done(result)) => CheckCall::Done(result),
            Ok(CheckWaitResult::Stale) => CheckCall::Stale,
            Err(_) => CheckCall::Done(Err(SourceError::Other)),
        }
    }

    async fn run_check_once(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        user_initiated: bool,
    ) -> Result<(), SourceError> {
        if runtime.removed.load(Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        if runtime.generation() != shared.generation {
            return Err(SourceError::Offline);
        }
        let show_connecting = {
            let mut state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !self.generation_is_current(runtime, shared.generation) {
                return Err(SourceError::Offline);
            }
            let current = state.status.clone();
            if ((user_initiated && current != SourceState::Online)
                || current == SourceState::Unknown)
                && current != SourceState::Connecting
            {
                state.previous_status = Some(current);
                state.status = SourceState::Connecting;
                true
            } else {
                false
            }
        };
        if show_connecting {
            self.notify_runtime(runtime);
        }
        let timeout = self.config.check_timeout;
        let check = tokio::select! {
            _ = self.clock.sleep(timeout) => Err(ProtocolError::Timeout(timeout)),
            result = shared.fs.check() => result,
        };
        match check {
            Ok(()) => {
                self.mark_check_online(runtime, shared.generation).await;
                Ok(())
            }
            Err(error) => Err(self
                .handle_check_protocol_error(runtime, shared, error)
                .await),
        }
    }

    async fn handle_check_protocol_error(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        error: ProtocolError,
    ) -> SourceError {
        let generation = shared.generation;
        let local_missing = shared.kind == SourceKind::Local
            && match &error {
                ProtocolError::NotFound(_) => true,
                ProtocolError::Io(io) => io.kind() == std::io::ErrorKind::NotFound,
                _ => false,
            };
        if local_missing {
            self.set_status_only(
                runtime,
                generation,
                SourceState::Offline,
                Some(false),
                true,
                false,
            )
            .await;
            self.drop_shared_keep_status(runtime, generation);
            return SourceError::Offline;
        }
        let mapped = map_protocol_error(error, &shared.trusted, shared.account.as_deref());
        match mapped {
            SourceError::WrongPassword => {
                self.set_wrong_secret(runtime, generation).await;
                SourceError::WrongPassword
            }
            SourceError::CertificateUntrusted(_) | SourceError::CertificateChanged { .. } => {
                self.set_certificate_error(runtime, generation, mapped)
                    .await
            }
            SourceError::PermissionDenied { .. } => {
                self.mark_online(runtime, generation).await;
                mapped
            }
            SourceError::NotFound => {
                self.set_status_only(
                    runtime,
                    generation,
                    SourceState::NotFound,
                    Some(false),
                    false,
                    true,
                )
                .await;
                mapped
            }
            SourceError::TemporarilyUnavailable => {
                let online = runtime
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .status
                    .is_online();
                if !online {
                    self.set_status_only(
                        runtime,
                        generation,
                        SourceState::Offline,
                        Some(false),
                        true,
                        false,
                    )
                    .await;
                }
                mapped
            }
            SourceError::Offline => {
                self.set_status_only(
                    runtime,
                    generation,
                    SourceState::Offline,
                    Some(false),
                    true,
                    false,
                )
                .await;
                SourceError::Offline
            }
            SourceError::ShareListingDenied
            | SourceError::NotAServer
            | SourceError::Unsupported => {
                self.set_status_only(
                    runtime,
                    generation,
                    SourceState::NotFound,
                    Some(false),
                    false,
                    false,
                )
                .await;
                mapped
            }
            other => {
                self.set_status_only(
                    runtime,
                    generation,
                    SourceState::Offline,
                    Some(false),
                    true,
                    false,
                )
                .await;
                other
            }
        }
    }

    pub(crate) async fn handle_operation_protocol_error(
        self: &Arc<Self>,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        path_is_root: bool,
        error: ProtocolError,
    ) -> ProtocolError {
        if runtime.removed.load(Ordering::SeqCst) {
            return source_to_protocol(SourceError::SourceRemoved);
        }
        if runtime.generation() != shared.generation {
            return error;
        }
        let generation = shared.generation;
        let mapped = map_protocol_error(
            error.duplicate(),
            &shared.trusted,
            shared.account.as_deref(),
        );
        match mapped {
            SourceError::WrongPassword => {
                if !path_is_root {
                    match self
                        .coalesce_check(runtime, shared, false, false, false)
                        .await
                    {
                        Ok(()) => {
                            return ProtocolError::PermissionDenied("permission denied".into());
                        }
                        Err(error) => return source_to_protocol(error),
                    }
                }
                self.set_wrong_secret(runtime, generation).await;
                error
            }
            SourceError::PermissionDenied { .. } => {
                self.mark_online(runtime, generation).await;
                error
            }
            SourceError::CertificateUntrusted(_) | SourceError::CertificateChanged { .. } => {
                self.set_certificate_error(runtime, generation, mapped)
                    .await;
                error
            }
            SourceError::NotFound => {
                if path_is_root {
                    if shared.kind == SourceKind::Local {
                        self.set_status_only(
                            runtime,
                            generation,
                            SourceState::Offline,
                            Some(false),
                            true,
                            false,
                        )
                        .await;
                        self.drop_shared_keep_status(runtime, generation);
                        return source_to_protocol(SourceError::Offline);
                    } else {
                        self.set_status_only(
                            runtime,
                            generation,
                            SourceState::NotFound,
                            Some(false),
                            false,
                            true,
                        )
                        .await;
                    }
                }
                error
            }
            SourceError::TemporarilyUnavailable => error,
            SourceError::Offline => {
                match self
                    .coalesce_check(runtime, shared, false, false, false)
                    .await
                {
                    Ok(()) => {
                        self.mark_online(runtime, generation).await;
                        error
                    }
                    Err(error) => source_to_protocol(error),
                }
            }
            SourceError::ShareListingDenied
            | SourceError::NotAServer
            | SourceError::Unsupported => error,
            _ => error,
        }
    }

    fn drop_shared_keep_status(&self, runtime: &SourceRuntime, generation: u64) {
        let (_changed, old) = runtime.take_shared_if_generation_silent(generation);
        drop(old);
    }

    pub(crate) async fn check_source(
        self: &Arc<Self>,
        source_id: u64,
        user_initiated: bool,
    ) -> Result<SourceStatusInfo, SourceError> {
        let runtime = self.runtime_entry(source_id);
        for _ in 0..8 {
            self.ensure_active(&runtime).await?;
            let shared = self.build_or_get_shared(&runtime).await?;
            if runtime.generation() != shared.generation {
                continue;
            }
            match self
                .coalesce_check(&runtime, &shared, user_initiated, false, false)
                .await
            {
                Ok(()) => return Ok(self.status_snapshot(&runtime)),
                Err(error) => return Err(error),
            }
        }
        Err(SourceError::Offline)
    }

    pub(crate) async fn check_source_fresh(
        self: &Arc<Self>,
        source_id: u64,
    ) -> Result<SourceStatusInfo, SourceError> {
        let runtime = self.runtime_entry(source_id);
        for _ in 0..8 {
            self.ensure_active(&runtime).await?;
            let shared = self.build_or_get_shared(&runtime).await?;
            if runtime.generation() != shared.generation {
                continue;
            }
            match self
                .coalesce_check(&runtime, &shared, false, false, true)
                .await
            {
                Ok(()) => return Ok(self.status_snapshot(&runtime)),
                Err(error) => return Err(error),
            }
        }
        Err(SourceError::Offline)
    }

    pub(crate) fn status_snapshot(&self, runtime: &SourceRuntime) -> SourceStatusInfo {
        let (state, last) = {
            let guard = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (guard.status.clone(), guard.last_connected_at_epoch_sec)
        };
        SourceStatusInfo {
            source_id: runtime.id,
            state,
            last_connected_at_epoch_sec: last,
        }
    }
}
