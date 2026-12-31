//! Work that resolves and prepares media, and disposing of results nobody
//! waits for.

use super::resources::{store_resume, Registration};
use super::Handle;
use crate::core::types::{
    CompanionKind, EndEvidence, JobResult, Prepared, RegistrationId, Resolved, Route, Work,
};
use crate::core::Resource;
use crate::session::{MediaLocation, SessionError};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use velox_player::{OpenErrorCategory, OpenErrorInfo};

/// How long a load waits for track choices still being written.
const RECALL_PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) fn failed(
    error: impl std::fmt::Display,
    category: velox_player::OpenErrorCategory,
) -> JobResult {
    JobResult::Failed(OpenErrorInfo {
        category,
        message: error.to_string(),
    })
}

pub(super) fn session_error(error: SessionError) -> JobResult {
    match error {
        SessionError::Cancelled => JobResult::Cancelled,
        other => {
            let category = other.open_error_category();
            JobResult::Failed(OpenErrorInfo {
                category,
                message: other.to_string(),
            })
        }
    }
}

impl super::Inner {
    pub(crate) fn discard_result(&self, result: JobResult) {
        match result {
            JobResult::Resolved(resolved) => {
                self.resources.release_media(resolved.media);
            }
            JobResult::Prepared(prepared) => match prepared.route {
                Route::Descriptor(id) => {
                    self.resources.release_descriptor(id);
                }
                Route::Proxy(id) => {
                    self.release_resource(Resource::Registration(id));
                }
                Route::Direct => {}
            },
            JobResult::Scanned(found) => {
                for item in found {
                    self.resources.release_subtitle(item.file.file);
                }
            }
            JobResult::Subtitle(file) => {
                self.resources.release_subtitle(file.file);
            }
            _ => {}
        }
    }

    /// Drops the input of work that will never run.
    pub(crate) fn cleanup_work(&self, work: Work<Handle>) {
        if let Work::PrepareSubtitle { source } = work {
            drop(self.take_subtitle_source(source));
        }
    }

    pub(crate) fn execute_work(&self, work: Work<Handle>, cancel: &CancellationToken) -> JobResult {
        match work {
            Work::Resolve { source, again } => self.work_resolve(source, again, cancel),
            Work::Prepare {
                media,
                registration,
                resume,
            } => self.work_prepare(media, registration, resume, cancel),
            Work::CheckEnd { registration } => self.work_check_end(registration, cancel),
            Work::MeasureFile { media } => self.work_measure(media),
            Work::ProbeProxy { registration } => self.work_probe(registration, cancel),
            Work::ScanLocalSubtitles { media } => self.work_scan(media, cancel),
            Work::ListCompanions { media, dir } => self.work_list(media, &dir, cancel),
            Work::DownloadCompanion {
                media,
                path,
                pair,
                byte_cap,
            } => self.work_download(media, &path, pair.as_deref(), byte_cap, cancel),
            Work::PrepareSubtitle { source } => self.work_prepare_subtitle(source, cancel),
        }
    }

    fn work_resolve(&self, source: Handle, again: bool, cancel: &CancellationToken) -> JobResult {
        let future = if again {
            source.resolve_again(cancel.clone())
        } else {
            source.resolve(cancel.clone())
        };
        let result = self.runtime_handle.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                result = future => result,
            }
        });
        match result {
            Ok(resolved) => {
                let mut resolved = resolved;
                if resolved.filename.trim().is_empty() {
                    resolved.filename = location_filename(&resolved.location);
                }
                if let MediaLocation::LocalPath(path) = &resolved.location {
                    if !path.is_absolute() {
                        return JobResult::Failed(OpenErrorInfo {
                            category: OpenErrorCategory::Other,
                            message: "invalid argument for path: local path must be absolute"
                                .into(),
                        });
                    }
                }
                let companions = if resolved.subtitle_provider.is_some() {
                    CompanionKind::Remote
                } else if matches!(resolved.location, MediaLocation::LocalPath(_)) {
                    CompanionKind::Local
                } else {
                    CompanionKind::None
                };
                let media = self.resources.next_media_id();
                let filename = resolved.filename.clone();
                let file_id = resolved.file_id;
                self.resources.insert_media(media, Arc::new(resolved));
                JobResult::Resolved(Resolved {
                    media,
                    filename,
                    companions,
                    file_id,
                })
            }
            Err(error) => session_error(error),
        }
    }

    fn work_prepare(
        &self,
        media_id: crate::core::types::MediaId,
        registration: Option<RegistrationId>,
        resume: Option<u64>,
        cancel: &CancellationToken,
    ) -> JobResult {
        if cancel.is_cancelled() {
            return JobResult::Cancelled;
        }
        let resume_saved = store_resume(&self.progress_store, resume);
        let Some(media) = self.resources.media(media_id) else {
            return JobResult::Failed(OpenErrorInfo {
                category: OpenErrorCategory::Interrupted,
                message: "media is no longer available".into(),
            });
        };
        // Read here, right before the load, so that a choice just made in the
        // item before counts, also for a prefetched one.
        let recalled = media.track_memory().map(|memory| {
            self.track_writer.flush(RECALL_PATIENCE);
            Box::new(memory.recall())
        });
        let bars = self.known_bars(&media).map(Box::new);
        match &media.location {
            MediaLocation::LocalPath(path) => JobResult::Prepared(Prepared {
                url: path.to_string_lossy().into_owned(),
                route: Route::Direct,
                resume: resume_saved,
                recalled,
                bars,
            }),
            MediaLocation::Fd { .. } => {
                if cancel.is_cancelled() {
                    return JobResult::Cancelled;
                }
                match self.resources.duplicate_descriptor(&media) {
                    Ok((descriptor, url)) => {
                        if cancel.is_cancelled() {
                            self.resources.release_descriptor(descriptor);
                            return JobResult::Cancelled;
                        }
                        JobResult::Prepared(Prepared {
                            url,
                            route: Route::Descriptor(descriptor),
                            resume: resume_saved,
                            recalled,
                            bars,
                        })
                    }
                    Err(message) => failed(message, OpenErrorCategory::Other),
                }
            }
            MediaLocation::Source { source, filename } => {
                let proxy = match self.ensure_proxy() {
                    Ok(proxy) => proxy,
                    Err(error) => return session_error(error),
                };
                // The listener may have been taken away while the app was
                // suspended; an URL on it would not open.
                if let Err(result) = self.check_listener(&proxy, cancel) {
                    return result;
                }
                if let Some(registration) = registration {
                    let Some(token) = self.resources.registration_token(registration) else {
                        return failed(
                            "proxy registration is missing",
                            OpenErrorCategory::Interrupted,
                        );
                    };
                    let Some(url) = proxy.url_for(&token) else {
                        return failed(
                            "proxy registration is missing",
                            OpenErrorCategory::Interrupted,
                        );
                    };
                    return JobResult::Prepared(Prepared {
                        url,
                        route: Route::Proxy(registration),
                        resume: resume_saved,
                        recalled,
                        bars,
                    });
                }
                if cancel.is_cancelled() {
                    return JobResult::Cancelled;
                }
                let read_ahead = self.options.read_ahead;
                let registered = self.runtime_handle.block_on(async {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(()),
                        result = proxy.register_source_with_filename(
                            Arc::clone(source),
                            read_ahead,
                            filename,
                        ) => Ok(result),
                    }
                });
                let Ok((token, url)) = registered else {
                    return JobResult::Cancelled;
                };
                if cancel.is_cancelled() {
                    self.runtime_handle
                        .block_on(proxy.unregister_source(&token));
                    return JobResult::Cancelled;
                }
                let Some(rx) = proxy.subscribe_health(&token) else {
                    self.runtime_handle
                        .block_on(proxy.unregister_source(&token));
                    return failed(
                        "proxy registration was released",
                        OpenErrorCategory::Interrupted,
                    );
                };
                #[cfg(test)]
                self.run_open_after_subscribe_hook(&url);
                let id = self.resources.next_registration_id();
                let health_cancel = CancellationToken::new();
                self.resources.insert_registration(
                    id,
                    Registration {
                        token,
                        cancel: health_cancel.clone(),
                    },
                );
                self.resources
                    .pending_health
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(id, (rx, health_cancel));
                JobResult::Prepared(Prepared {
                    url,
                    route: Route::Proxy(id),
                    resume: resume_saved,
                    recalled,
                    bars,
                })
            }
        }
    }

    /// Makes sure the proxy is listening, rebuilding the listener if not.
    fn check_listener(
        &self,
        proxy: &velox_protocol::LocalRangeProxy,
        cancel: &CancellationToken,
    ) -> Result<(), JobResult> {
        let result = self.runtime_handle.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                result = proxy.ensure_alive() => result.map_err(SessionError::Proxy),
            }
        });
        match result {
            Ok(_) => Ok(()),
            Err(SessionError::Cancelled) => Err(JobResult::Cancelled),
            Err(error) => Err(failed(error.to_string(), OpenErrorCategory::Interrupted)),
        }
    }

    fn work_check_end(
        &self,
        registration: RegistrationId,
        cancel: &CancellationToken,
    ) -> JobResult {
        let Some(proxy) = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return JobResult::End(EndEvidence {
                healthy: false,
                delivered_to_end: false,
            });
        };
        let Some(token) = self.resources.registration_token(registration) else {
            return JobResult::End(EndEvidence {
                healthy: false,
                delivered_to_end: false,
            });
        };
        // A connection that went with the listener looks like the end of the
        // file to the player.
        if let Err(JobResult::Cancelled) = self.check_listener(&proxy, cancel) {
            return JobResult::Cancelled;
        }
        let end = proxy.check_end(&token);
        let delivered = end.is_some_and(|end| end.healthy && end.delivered_to_end);
        if !delivered && proxy.url_is_stale(&token) {
            return JobResult::Probed { rebound: true };
        }
        JobResult::End(EndEvidence {
            healthy: end.is_some_and(|end| end.healthy),
            delivered_to_end: end.is_some_and(|end| end.delivered_to_end),
        })
    }

    fn work_measure(&self, media: crate::core::MediaId) -> JobResult {
        let bytes = self.resources.media(media).and_then(|media| {
            let metadata = match &media.location {
                MediaLocation::LocalPath(path) => std::fs::metadata(path),
                #[cfg(unix)]
                MediaLocation::Fd { fd, .. } => fd
                    .try_clone()
                    .and_then(|fd| std::fs::File::from(fd).metadata()),
                _ => return None,
            };
            // A file that cannot be read any more says nothing about its length.
            metadata.ok().map(|metadata| metadata.len())
        });
        JobResult::Measured(bytes)
    }

    fn work_probe(
        &self,
        registration: Option<RegistrationId>,
        cancel: &CancellationToken,
    ) -> JobResult {
        let Some(proxy) = self
            .resources
            .proxy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        else {
            return JobResult::Probed { rebound: false };
        };
        if let Err(result) = self.check_listener(&proxy, cancel) {
            return match result {
                JobResult::Cancelled => result,
                _ => JobResult::Probed { rebound: false },
            };
        }
        let rebound = registration
            .and_then(|registration| self.resources.registration_token(registration))
            .is_some_and(|token| proxy.url_is_stale(&token));
        JobResult::Probed { rebound }
    }
}

fn location_filename(location: &MediaLocation) -> String {
    match location {
        MediaLocation::LocalPath(path) => path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("media")
            .to_string(),
        MediaLocation::Fd { filename, .. } => {
            filename.clone().unwrap_or_else(|| "media".to_string())
        }
        MediaLocation::Source { filename, .. } => filename.clone(),
    }
}
