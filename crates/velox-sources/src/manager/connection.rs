use crate::media_server::{SERVER_ID_OPTION, USER_ID_OPTION};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use velox_model::library::{Source, SourceInput, SourceKind};

use crate::connect::Draft;
use crate::error::SourceError;
use crate::options::{LoginMethod, SourceOptions};

use super::runtime::ManagerInner;
use super::{ConnectionUpdate, SourceManager};

const MAX_REVALIDATIONS: u8 = 2;

#[derive(PartialEq, Eq)]
struct ValidationSnapshot {
    kind: SourceKind,
    address: String,
    username: Option<String>,
    domain: Option<String>,
    credential_ref: Option<String>,
    trusted: Vec<String>,
    login_method: Option<LoginMethod>,
}

impl ValidationSnapshot {
    fn from_source(source: &Source) -> Self {
        let options = SourceOptions::from_json_str(&source.options);
        Self {
            kind: source.kind,
            address: source.address.clone(),
            username: options.username,
            domain: options.domain,
            credential_ref: source.credential_ref.clone(),
            trusted: options.trusted_cert_fingerprints,
            login_method: options.login_method,
        }
    }
}

enum CommitOutcome {
    Done(Result<Source, SourceError>),
    Conflict,
}

impl ManagerInner {
    pub(crate) async fn follow_source_change(self: &Arc<Self>, before: &Source) {
        let Ok(Some(after)) = crate::db_async::get_source(Arc::clone(&self.db), before.id).await
        else {
            return;
        };
        if ValidationSnapshot::from_source(before) == ValidationSnapshot::from_source(&after) {
            return;
        }
        let runtime = self.runtime_entry(before.id);
        if before.address != after.address {
            if let Some(cache) = &self.cache {
                let _ = cache.remove_source(before.id).await;
            }
            let _ = crate::db_async::forget_browsed(Arc::clone(&self.db), before.id).await;
        }
        self.invalidate_runtime(&runtime, true).await;
        self.scheduler_notify.notify_one();
    }

    pub(crate) async fn update_source_connection(
        self: &Arc<Self>,
        source_id: u64,
        update: ConnectionUpdate,
    ) -> Result<Source, SourceError> {
        self.edit_problems
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&source_id);
        let runtime = self.runtime_entry(source_id);
        if runtime.removed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SourceError::SourceRemoved);
        }
        let manager = SourceManager {
            inner: Arc::clone(self),
        };
        let mut revalidations = 0u8;
        loop {
            let current = crate::db_async::get_source(Arc::clone(&self.db), source_id)
                .await?
                .ok_or(SourceError::NotFound)?;
            let snapshot = ValidationSnapshot::from_source(&current);
            let mut options = SourceOptions::from_json_str(&current.options);
            let new_address = update
                .address
                .clone()
                .unwrap_or_else(|| current.address.clone());
            let username_cleared = update
                .username
                .as_ref()
                .is_some_and(|username| username.trim().is_empty());
            if let Some(username) = update.username.clone() {
                options.username = if username.trim().is_empty() {
                    None
                } else {
                    Some(username.trim().to_string())
                };
            }
            if let Some(domain) = update.domain.clone() {
                options.domain = if domain.trim().is_empty() {
                    None
                } else {
                    Some(domain.trim().to_string())
                };
            }
            if let Some(fingerprint) = update.trusted_fingerprint.clone() {
                options.trust_fingerprint(&fingerprint);
            }
            let clear_flag = update.clear_password
                || update
                    .password
                    .as_ref()
                    .is_some_and(|secret| secret.is_empty());
            let new_secret = update.password.clone().filter(|secret| !secret.is_empty());
            let clear_credentials = clear_flag || username_cleared;
            let password_replaced = new_secret.is_some();
            let existing_secret = if new_secret.is_none()
                && !clear_credentials
                && current.kind != SourceKind::Local
            {
                match &current.credential_ref {
                    Some(reference) => self.secrets.load(reference).await?,
                    None => None,
                }
            } else {
                None
            };
            let draft = Draft {
                kind: current.kind,
                address: new_address,
                username: options.username.clone(),
                password: new_secret.clone().or(existing_secret),
                domain: options.domain.clone(),
                trusted_cert_fingerprints: options.trusted_cert_fingerprints.clone(),
            };
            let expected_server = options
                .extra
                .get(SERVER_ID_OPTION)
                .and_then(|value| value.as_str())
                .map(str::to_string);
            let connecting =
                manager.connect_expecting(draft, expected_server, CancellationToken::new());
            let connection = match connecting.await {
                Ok(connection) => connection,
                Err(error) => {
                    if let SourceError::Server(problem) = &error {
                        self.edit_problems
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .insert(source_id, problem.clone());
                    }
                    return Err(error);
                }
            };
            let server = connection.server.clone();
            let identity = match &server {
                Some((server, _)) => server.identity().await,
                None => None,
            };
            let canonical = connection.canonical.clone();
            let login_method = connection.login_method;
            let needs_secret = current.kind != SourceKind::Local
                && !matches!(
                    login_method,
                    Some(LoginMethod::Anonymous)
                        | Some(LoginMethod::Local)
                        | Some(LoginMethod::SmbGuest)
                );
            let clear_after = clear_credentials || !needs_secret;
            let options_username = options.username.clone();
            let options_domain = options.domain.clone();
            let options_trusted = options.trusted_cert_fingerprints.clone();
            let inner = Arc::clone(self);
            let runtime_clone = Arc::clone(&runtime);
            let modify_lock = Arc::clone(&runtime.modify);
            let task = self.handle.spawn(async move {
                let _modify_guard = modify_lock.lock_owned().await;
                if runtime_clone
                    .removed
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    return CommitOutcome::Done(Err(SourceError::SourceRemoved));
                }
                let fresh =
                    match crate::db_async::get_source(Arc::clone(&inner.db), source_id).await {
                        Ok(Some(source)) => source,
                        Ok(None) => {
                            return CommitOutcome::Done(Err(SourceError::SourceRemoved));
                        }
                        Err(error) => return CommitOutcome::Done(Err(error)),
                    };
                if ValidationSnapshot::from_source(&fresh) != snapshot {
                    return CommitOutcome::Conflict;
                }
                let mut fresh_options = SourceOptions::from_json_str(&fresh.options);
                fresh_options.username = options_username;
                fresh_options.domain = options_domain;
                fresh_options.login_method = login_method;
                fresh_options.trusted_cert_fingerprints = options_trusted;
                if let Some((server_id, user_id)) = identity {
                    let extra = &mut fresh_options.extra;
                    extra.insert(SERVER_ID_OPTION.to_string(), server_id.into());
                    extra.insert(USER_ID_OPTION.to_string(), user_id.into());
                }
                let fresh_options_json = fresh_options.to_json_string();
                let old_ref = fresh.credential_ref.clone();
                let (credential_ref, pending_guard) =
                    if needs_secret && !clear_after && new_secret.is_some() {
                        let reference = crate::secret::new_secret_reference();
                        let guard = inner.secrets.mark_pending(&reference);
                        if let Some(secret) = &new_secret {
                            if let Err(error) = inner.secrets.save(&reference, secret).await {
                                drop(guard);
                                return CommitOutcome::Done(Err(error));
                            }
                        }
                        (Some(reference), Some(guard))
                    } else if needs_secret && !clear_after && fresh_options.username.is_some() {
                        (fresh.credential_ref.clone(), None)
                    } else {
                        (None, None)
                    };
                let input = SourceInput {
                    kind: fresh.kind,
                    name: fresh.name.clone(),
                    address: canonical.clone(),
                    options: fresh_options_json,
                    credential_ref: credential_ref.clone(),
                };
                let updated =
                    match crate::db_async::update_source(Arc::clone(&inner.db), source_id, input)
                        .await
                    {
                        Ok(updated) => updated,
                        Err(error) => {
                            if let Some(reference) = &credential_ref {
                                if pending_guard.is_some() {
                                    let _ = inner.secrets.delete(reference).await;
                                }
                            }
                            drop(pending_guard);
                            return CommitOutcome::Done(Err(error));
                        }
                    };
                drop(pending_guard);
                if let Some(old_ref) = old_ref {
                    if Some(&old_ref) != credential_ref.as_ref() {
                        let _ = inner.secrets.delete(&old_ref).await;
                    }
                }
                if runtime_clone
                    .removed
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    return CommitOutcome::Done(Err(SourceError::SourceRemoved));
                }
                let address_changed = canonical != fresh.address;
                if address_changed {
                    if let Some(cache) = &inner.cache {
                        let _ = cache.remove_source(source_id).await;
                    }
                    let _ = crate::db_async::forget_browsed(Arc::clone(&inner.db), source_id).await;
                }
                if let Some((server, _)) = &server {
                    server.save_session(&inner.session_store(source_id)).await;
                }
                if password_replaced {
                    inner.session_store(source_id).forget_rejection().await;
                }
                inner
                    .edit_problems
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&source_id);
                inner.invalidate_runtime(&runtime_clone, false).await;
                let _ =
                    crate::db_async::set_source_available(Arc::clone(&inner.db), source_id, true)
                        .await;
                let mut refreshed = updated;
                refreshed.available = true;
                inner.record_saved_online(refreshed.clone()).await;
                CommitOutcome::Done(Ok(refreshed))
            });
            let outcome = match task.await {
                Ok(outcome) => outcome,
                Err(_) => return Err(SourceError::Other),
            };
            match outcome {
                CommitOutcome::Done(result) => return result,
                CommitOutcome::Conflict => {
                    if revalidations >= MAX_REVALIDATIONS {
                        return Err(SourceError::Other);
                    }
                    revalidations += 1;
                }
            }
        }
    }
}
