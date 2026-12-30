use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use crate::error::SourceError;

use super::runtime::{ManagerInner, SourceRuntime};
use super::SourceState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryKind {
    Auth,
    Offline,
    NotFound,
}

pub(crate) async fn scheduler_loop(weak: std::sync::Weak<ManagerInner>) {
    loop {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let notify = Arc::clone(&inner.scheduler_notify);
        if !inner.foreground.load(Ordering::SeqCst) {
            drop(inner);
            notify.notified().await;
            continue;
        }
        let now = inner.now_mono();
        let runtime_list = inner.all_runtime_list();
        let mut due: Vec<(Arc<SourceRuntime>, RetryKind)> = Vec::new();
        let mut next_deadline: Option<Duration> = None;
        for runtime in runtime_list {
            if runtime.removed.load(Ordering::SeqCst) {
                continue;
            }
            let state = runtime
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let (due_at, kind) = if state.blocked {
                (state.next_auth_retry_mono, RetryKind::Auth)
            } else {
                match state.status {
                    SourceState::Offline => (state.next_offline_retry_mono, RetryKind::Offline),
                    SourceState::NotFound => (state.next_not_found_retry_mono, RetryKind::NotFound),
                    _ => (None, RetryKind::Offline),
                }
            };
            if let Some(due_at) = due_at {
                if due_at <= now {
                    due.push((Arc::clone(&runtime), kind));
                } else {
                    next_deadline =
                        Some(next_deadline.map_or(due_at, |current| current.min(due_at)));
                }
            }
        }
        if due.is_empty() {
            let clock = Arc::clone(&inner.clock);
            drop(inner);
            if let Some(deadline) = next_deadline {
                tokio::select! {
                    _ = clock.sleep_until(deadline) => {}
                    _ = notify.notified() => {}
                }
            } else {
                notify.notified().await;
            }
            continue;
        }
        for chunk in due.chunks(4) {
            let mut handles = Vec::new();
            for (runtime, kind) in chunk {
                let inner_clone = Arc::clone(&inner);
                let runtime = Arc::clone(runtime);
                let kind = *kind;
                handles.push(inner.handle.spawn(async move {
                    auto_retry(&inner_clone, &runtime, kind).await;
                }));
            }
            for handle in handles {
                let _ = handle.await;
            }
        }
        drop(inner);
        tokio::task::yield_now().await;
    }
}

fn advance_retry_after_attempt(
    inner: &Arc<ManagerInner>,
    runtime: &Arc<SourceRuntime>,
    kind: RetryKind,
) {
    let now = inner.now_mono();
    let mut state = runtime
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match kind {
        RetryKind::Auth => {
            if state.blocked && state.next_auth_retry_mono.is_some_and(|due| due <= now) {
                if state.auto_stage >= 2 {
                    state.next_auth_retry_mono = None;
                } else {
                    let delay = if state.auto_stage == 0 { 600 } else { 3600 };
                    state.next_auth_retry_mono = Some(now + Duration::from_secs(delay));
                }
            }
        }
        RetryKind::Offline => {
            if state.status == SourceState::Offline
                && state.next_offline_retry_mono.is_none_or(|due| due <= now)
            {
                state.offline_retry_index = state.offline_retry_index.saturating_add(1);
                let delay = match state.offline_retry_index {
                    0 => 5,
                    1 => 15,
                    2 => 30,
                    _ => 60,
                };
                state.next_offline_retry_mono = Some(now + Duration::from_secs(delay));
            }
        }
        RetryKind::NotFound => {
            if state.status == SourceState::NotFound
                && state.next_not_found_retry_mono.is_none_or(|due| due <= now)
            {
                state.next_not_found_retry_mono = Some(now + Duration::from_secs(60));
            }
        }
    }
}

async fn auto_retry(inner: &Arc<ManagerInner>, runtime: &Arc<SourceRuntime>, kind: RetryKind) {
    if !inner.foreground.load(Ordering::SeqCst) || runtime.removed.load(Ordering::SeqCst) {
        return;
    }
    let shared = inner.build_or_get_shared(runtime).await.ok();
    if let Some(shared) = shared {
        if runtime.generation() != shared.generation {
            advance_retry_after_attempt(inner, runtime, kind);
            return;
        }
        match kind {
            RetryKind::Auth => {
                {
                    let mut state = runtime
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if !state.blocked {
                        return;
                    }
                    state.allow_once = true;
                }
                let result = inner
                    .coalesce_check(runtime, &shared, false, false, false)
                    .await;
                if matches!(result, Err(SourceError::WrongPassword)) {
                    let mut state = runtime
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if state.blocked {
                        if state.auto_stage == 0 {
                            state.auto_stage = 1;
                            state.next_auth_retry_mono = state
                                .blocked_at_mono
                                .map(|blocked| blocked + Duration::from_secs(3600));
                        } else {
                            state.auto_stage = 2;
                            state.next_auth_retry_mono = None;
                        }
                    }
                    drop(state);
                    inner.scheduler_notify.notify_one();
                }
            }
            RetryKind::Offline | RetryKind::NotFound => {
                let _ = inner
                    .coalesce_check(runtime, &shared, false, false, false)
                    .await;
            }
        }
    }
    advance_retry_after_attempt(inner, runtime, kind);
}
