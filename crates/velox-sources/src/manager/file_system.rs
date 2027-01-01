use crate::media_server::ServerProblem;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use bytes::Bytes;
use velox_model::library::SourceKind;
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, FileSystem, MediaSource, ProtocolError};

use crate::connect::map_protocol_error;
use crate::error::SourceError;

use super::runtime::{ManagerInner, SharedSource, SourceRuntime};
use super::SourceManager;

pub(crate) fn source_to_protocol(error: SourceError) -> ProtocolError {
    match error {
        SourceError::WrongPassword => ProtocolError::Unauthorized,
        SourceError::PermissionDenied { .. } => {
            ProtocolError::PermissionDenied("permission denied".into())
        }
        SourceError::NotFound => ProtocolError::NotFound("not found".into()),
        SourceError::Offline => ProtocolError::Unreachable("source is offline".into()),
        SourceError::TemporarilyUnavailable => {
            ProtocolError::Transient("server temporarily unavailable".into())
        }
        SourceError::CertificateUntrusted(info) => ProtocolError::CertificateUntrusted(info),
        SourceError::CertificateChanged { presented, .. } => {
            ProtocolError::CertificateUntrusted(presented)
        }
        SourceError::ShareListingDenied => ProtocolError::ShareListingDenied,
        SourceError::NotAServer => ProtocolError::NotSupportedServer("not a server".into()),
        SourceError::Unsupported => ProtocolError::Unsupported("unsupported".into()),
        SourceError::Cancelled => ProtocolError::Interrupted("cancelled".into()),
        SourceError::Server(ServerProblem::TimedOut) => {
            ProtocolError::Timeout(std::time::Duration::from_secs(20))
        }
        SourceError::Server(ServerProblem::AccountDisabled) => ProtocolError::Unauthorized,
        SourceError::Server(_) => ProtocolError::Unsupported("server".into()),
        SourceError::SourceRemoved => ProtocolError::Interrupted("source removed".into()),
        SourceError::KeychainLocked => ProtocolError::KeychainLocked,
        SourceError::KeychainUnavailable => ProtocolError::KeychainUnavailable,
        SourceError::InvalidAddress { .. } => ProtocolError::InvalidUrl("invalid address".into()),
        SourceError::AlreadyExists { .. } => {
            ProtocolError::InvalidResponse("duplicate source".into())
        }
        SourceError::Storage(_) | SourceError::Other => {
            ProtocolError::Unreachable("source error".into())
        }
    }
}

pub(crate) struct ManagedFileSystem {
    pub inner: Arc<ManagerInner>,
    pub source_id: u64,
}

impl ManagedFileSystem {
    async fn resolve(&self) -> Result<(Arc<SourceRuntime>, Arc<SharedSource>), ProtocolError> {
        self.inner
            .acquire_fs(self.source_id)
            .await
            .map_err(source_to_protocol)
    }

    async fn handle_error(
        &self,
        runtime: &Arc<SourceRuntime>,
        shared: &Arc<SharedSource>,
        path_is_root: bool,
        error: ProtocolError,
    ) -> ProtocolError {
        if runtime.removed.load(Ordering::SeqCst) {
            return source_to_protocol(SourceError::SourceRemoved);
        }
        self.inner
            .handle_operation_protocol_error(runtime, shared, path_is_root, error)
            .await
    }
}

impl FileSystem for ManagedFileSystem {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        Box::pin(async move {
            let (runtime, shared) = self.resolve().await?;
            match shared.fs.list(path).await {
                Ok(listing) => {
                    self.inner.mark_online(&runtime, shared.generation).await;
                    Ok(listing)
                }
                Err(error) => Err(self
                    .handle_error(&runtime, &shared, path.is_empty(), error)
                    .await),
            }
        })
    }

    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        Box::pin(async move {
            let (runtime, shared) = self.resolve().await?;
            match shared.fs.stat(path).await {
                Ok(entry) => {
                    self.inner.mark_online(&runtime, shared.generation).await;
                    Ok(entry)
                }
                Err(error) => Err(self
                    .handle_error(&runtime, &shared, path.is_empty(), error)
                    .await),
            }
        })
    }

    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let (runtime, shared) = self.resolve().await?;
            match shared.fs.open(path).await {
                Ok(source) => {
                    self.inner.mark_online(&runtime, shared.generation).await;
                    Ok(Arc::new(ManagedMediaSource {
                        inner: Arc::clone(&self.inner),
                        runtime,
                        shared,
                        source,
                    }) as Arc<dyn MediaSource>)
                }
                Err(error) => Err(self.handle_error(&runtime, &shared, false, error).await),
            }
        })
    }

    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            let (runtime, shared) = self.resolve().await?;
            match shared.fs.read_small(path, max_bytes).await {
                Ok(bytes) => {
                    self.inner.mark_online(&runtime, shared.generation).await;
                    Ok(bytes)
                }
                Err(error) => Err(self
                    .handle_error(&runtime, &shared, path.is_empty(), error)
                    .await),
            }
        })
    }

    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        Box::pin(async move {
            self.inner
                .check_source(self.source_id, false)
                .await
                .map(|_| ())
                .map_err(source_to_protocol)
        })
    }

    fn directory_identity<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Option<String>> {
        Box::pin(async move {
            let Ok((_runtime, shared)) = self.resolve().await else {
                return None;
            };
            shared.fs.directory_identity(path).await
        })
    }
}

pub(crate) struct ManagedMediaSource {
    inner: Arc<ManagerInner>,
    runtime: Arc<SourceRuntime>,
    shared: Arc<SharedSource>,
    source: Arc<dyn MediaSource>,
}

impl MediaSource for ManagedMediaSource {
    fn max_parallel_reads(&self) -> usize {
        self.source.max_parallel_reads()
    }

    fn is_unreachable(&self) -> bool {
        self.source.is_unreachable()
    }

    fn network_changed(&self) {
        self.source.network_changed()
    }

    fn reconnects(&self) -> (u64, std::time::Duration) {
        self.source.reconnects()
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        self.source.silence_limit()
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        self.source.parallel_link()
    }

    fn content_length(&self) -> u64 {
        self.source.content_length()
    }

    fn content_type(&self) -> &str {
        self.source.content_type()
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        Box::pin(async move {
            if self.runtime.removed.load(Ordering::SeqCst) {
                return Err(source_to_protocol(SourceError::SourceRemoved));
            }
            if self.runtime.generation() == self.shared.generation
                && self.inner.runtime_blocked(&self.runtime)
                && self.shared.kind != SourceKind::Smb
            {
                return Err(ProtocolError::Unauthorized);
            }
            match self.source.read_at(offset, len).await {
                Ok(bytes) => {
                    self.inner
                        .mark_online(&self.runtime, self.shared.generation)
                        .await;
                    Ok(bytes)
                }
                Err(error) => {
                    if self.runtime.removed.load(Ordering::SeqCst) {
                        return Err(source_to_protocol(SourceError::SourceRemoved));
                    }
                    if self.runtime.generation() == self.shared.generation {
                        let mapped = map_protocol_error(
                            error.duplicate(),
                            &self.shared.trusted,
                            self.shared.account.as_deref(),
                        );
                        match mapped {
                            SourceError::WrongPassword => {
                                self.inner
                                    .set_wrong_secret(&self.runtime, self.shared.generation)
                                    .await;
                                return Err(error);
                            }
                            SourceError::CertificateUntrusted(_)
                            | SourceError::CertificateChanged { .. } => {
                                self.inner
                                    .set_certificate_error(
                                        &self.runtime,
                                        self.shared.generation,
                                        mapped,
                                    )
                                    .await;
                                return Err(error);
                            }
                            SourceError::PermissionDenied { .. } => {
                                self.inner
                                    .mark_online(&self.runtime, self.shared.generation)
                                    .await;
                                return Err(error);
                            }
                            _ => {
                                let inner = Arc::clone(&self.inner);
                                let runtime = Arc::clone(&self.runtime);
                                let shared = Arc::clone(&self.shared);
                                let check_error = error.duplicate();
                                self.inner.handle.spawn(async move {
                                    let _ = inner
                                        .handle_operation_protocol_error(
                                            &runtime,
                                            &shared,
                                            false,
                                            check_error,
                                        )
                                        .await;
                                });
                            }
                        }
                    }
                    Err(error)
                }
            }
        })
    }
}

impl SourceManager {
    /// Returns a long-lived gated filesystem for `source_id`.
    pub fn file_system(&self, source_id: u64) -> Arc<dyn FileSystem> {
        Arc::new(ManagedFileSystem {
            inner: Arc::clone(&self.inner),
            source_id,
        })
    }
}
