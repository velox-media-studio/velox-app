//! The shared proxy, the HTTP client, and source health.

use super::resources::map_health;
use crate::core::props::Prop;
use crate::core::refill::CacheSample;
use crate::core::types::{Input, RegistrationId};
use crate::core::Resource;
use crate::session::SessionError;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Counts one while it lives.
#[cfg(test)]
struct Counted(Arc<std::sync::atomic::AtomicUsize>);

#[cfg(test)]
impl Counted {
    fn new(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

#[cfg(test)]
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl super::Inner {
    pub(crate) fn spawn_health_task(
        &self,
        registration: RegistrationId,
        mut rx: tokio::sync::watch::Receiver<velox_protocol::SourceHealth>,
        cancel: CancellationToken,
    ) {
        let weak = self.self_weak();
        #[cfg(test)]
        let counted = Counted::new(&self.health_subscriptions);
        self.runtime_handle.spawn(async move {
            #[cfg(test)]
            let _counted = counted;
            loop {
                let health = rx.borrow_and_update().clone();
                let Some(inner) = weak.upgrade() else {
                    return;
                };
                #[cfg(test)]
                inner.run_health_before_connection_hook();
                let mapped = map_health(&health);
                inner.feed_input(Input::SourceHealth {
                    registration,
                    health: mapped,
                });
                drop(inner);
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }

    /// Puts what the player has buffered together with what its source
    /// measured, and tells the source how badly more is wanted. Nothing for a
    /// local file.
    pub(crate) fn cache_sample(&self, text: &str) -> Option<Prop> {
        let mut sample = CacheSample::parse(text)?;
        let registration = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .core
            .current_registration()?;
        let token = self.resources.registration_token(registration)?;
        let proxy = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()?;
        let (speed, length) = proxy.speed(&token)?;
        proxy.set_demand(&token, sample.demand());
        sample.speed = (speed > 0).then_some(speed);
        sample.length = Some(length);
        Some(Prop::Cache(sample))
    }

    pub(crate) fn ensure_proxy(
        &self,
    ) -> Result<Arc<velox_protocol::LocalRangeProxy>, SessionError> {
        if let Some(proxy) = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return Ok(proxy);
        }
        let mut guard = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(proxy) = guard.clone() {
            return Ok(proxy);
        }
        let proxy = Arc::new(
            self.runtime_handle
                .block_on(velox_protocol::LocalRangeProxy::start())
                .map_err(SessionError::Proxy)?,
        );
        *guard = Some(Arc::clone(&proxy));
        Ok(proxy)
    }

    pub(crate) fn http_client(&self) -> Result<Arc<velox_protocol::HttpClient>, SessionError> {
        if let Some(client) = self
            .resources
            .http
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return Ok(client);
        }
        let client = velox_protocol::HttpClient::new(velox_protocol::HttpConfig::default())?;
        *self
            .resources
            .http
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::clone(&client));
        Ok(client)
    }

    pub(crate) fn release_resource(&self, resource: Resource) {
        match resource {
            Resource::Registration(id) => {
                let registration = self.resources.release_registration(id);
                if let Some(registration) = registration {
                    registration.cancel.cancel();
                    if let Some(proxy) = self
                        .resources
                        .proxy
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone()
                    {
                        self.runtime_handle
                            .block_on(proxy.unregister_source(&registration.token));
                    }
                }
            }
            other => self.resources.release(other),
        }
    }

    pub(crate) fn retry_source(&self, registration: RegistrationId) {
        let Some(token) = self.resources.registration_token(registration) else {
            return;
        };
        if let Some(proxy) = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            proxy.retry_now(&token);
        }
    }
}
