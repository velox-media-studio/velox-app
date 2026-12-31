//! Work that lists, downloads, and converts subtitles.

use super::jobs::{failed, session_error};
use super::resources::{
    prepare_subtitle_from_source, read_provider_bytes, subtitle_read_limit, JobScan,
    StoredSubtitleSource,
};
use crate::core::types::{JobResult, MediaId, SubtitleFile, SubtitleSourceId};
use crate::session::{MediaLocation, SessionError};
use crate::subtitles::{split_relative_path, ReadPace, MAX_SUBTITLE_PAIR_BYTES};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;
use velox_player::OpenErrorCategory;

type Progress = Mutex<HashMap<(MediaId, String), u64>>;

/// Drops the progress of a download once it is over.
struct Finished<'a>(&'a Progress, &'a (MediaId, String));

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(self.1);
    }
}

impl super::Inner {
    pub(super) fn take_subtitle_source(
        &self,
        id: SubtitleSourceId,
    ) -> Option<StoredSubtitleSource> {
        self.resources
            .subtitle_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id)
    }

    pub(super) fn work_scan(&self, media_id: MediaId, cancel: &CancellationToken) -> JobResult {
        self.run_scan_hook();
        let Some(media) = self.resources.media(media_id) else {
            return JobResult::Scanned(Vec::new());
        };
        let MediaLocation::LocalPath(video) = &media.location else {
            return JobResult::Scanned(Vec::new());
        };
        let stop = || {
            self.run_scan_entry_hook();
            cancel.is_cancelled()
        };
        match self.resources.scan_local(
            video,
            &self.options.cache_dir,
            self.options.cache_limit_bytes,
            &stop,
        ) {
            JobScan::Found(found) => JobResult::Scanned(found),
            JobScan::Cancelled => JobResult::Cancelled,
        }
    }

    fn provider_call<T>(
        &self,
        cancel: &CancellationToken,
        future: impl std::future::Future<Output = Result<T, SessionError>>,
    ) -> Result<T, SessionError> {
        let timeout = self.options.companion_read_timeout;
        self.runtime_handle.block_on(async {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                result = tokio::time::timeout(timeout, future) => match result {
                    Ok(result) => result,
                    Err(_) => Err(SessionError::Protocol(
                        velox_protocol::ProtocolError::Timeout(timeout),
                    )),
                },
            }
        })
    }

    pub(super) fn work_list(
        &self,
        media_id: MediaId,
        dir: &str,
        cancel: &CancellationToken,
    ) -> JobResult {
        let Some(media) = self.resources.media(media_id) else {
            return JobResult::Listed(Vec::new());
        };
        let Some(provider) = media.subtitle_provider.clone() else {
            return JobResult::Listed(Vec::new());
        };
        let dir_owned = dir.to_string();
        match self.provider_call(cancel, provider.list_names(&dir_owned)) {
            Ok(entries) => JobResult::Listed(entries),
            Err(error) => session_error(error),
        }
    }

    pub(super) fn work_download(
        &self,
        media_id: MediaId,
        path: &str,
        pair: Option<&str>,
        byte_cap: Option<u64>,
        cancel: &CancellationToken,
    ) -> JobResult {
        let Some(media) = self.resources.media(media_id) else {
            return failed(
                "media is no longer available",
                OpenErrorCategory::Interrupted,
            );
        };
        let Some(provider) = media.subtitle_provider.clone() else {
            return failed(
                "current media has no remote companion provider",
                OpenErrorCategory::Unsupported,
            );
        };
        let (_, basename) = split_relative_path(path);
        let Some(ext) = Path::new(basename)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
        else {
            return failed("subtitle has no extension", OpenErrorCategory::Unsupported);
        };
        let timeout = self.options.companion_read_timeout;
        let pace = ReadPace::new(self.subtitle_hold.subscribe());
        let key = (media_id, path.to_string());
        let progress = |bytes: u64| {
            self.download_progress
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(key.clone(), bytes);
        };
        let _finished = Finished(&self.download_progress, &key);
        let result: Result<SubtitleFile, SessionError> = if ext == "idx" {
            let Some(pair) = pair else {
                return failed(
                    "subtitle index has no bitmap companion",
                    OpenErrorCategory::Unsupported,
                );
            };
            let max_pair = byte_cap
                .map(|cap| cap.min(MAX_SUBTITLE_PAIR_BYTES))
                .unwrap_or(MAX_SUBTITLE_PAIR_BYTES);
            if max_pair == 0 {
                return failed("subtitle pair limit reached", OpenErrorCategory::TooLarge);
            }
            let read_idx = read_provider_bytes(
                &provider,
                path,
                max_pair,
                timeout,
                cancel,
                &self.runtime_handle,
                pace.clone(),
                &progress,
            );
            let idx_bytes = match read_idx {
                Ok(bytes) => bytes,
                Err(error) => return session_error(error),
            };
            if idx_bytes.len() as u64 > max_pair {
                return failed("subtitle pair is too large", OpenErrorCategory::TooLarge);
            }
            let remaining = max_pair - idx_bytes.len() as u64;
            let read_sub = read_provider_bytes(
                &provider,
                pair,
                remaining,
                timeout,
                cancel,
                &self.runtime_handle,
                pace.clone(),
                &|bytes| progress(idx_bytes.len() as u64 + bytes),
            );
            let sub_bytes = match read_sub {
                Ok(bytes) => bytes,
                Err(error) => return session_error(error),
            };
            if idx_bytes.len() as u64 + sub_bytes.len() as u64 > max_pair {
                return failed("subtitle pair is too large", OpenErrorCategory::TooLarge);
            }
            if cancel.is_cancelled() {
                return JobResult::Cancelled;
            }
            self.resources.prepare_subtitle_pair(
                &idx_bytes,
                &sub_bytes,
                &self.options.cache_dir,
                self.options.cache_limit_bytes,
            )
        } else {
            let limit = byte_cap
                .map(|cap| cap.min(subtitle_read_limit(&ext)))
                .unwrap_or_else(|| subtitle_read_limit(&ext));
            if limit == 0 {
                return failed("subtitle limit reached", OpenErrorCategory::TooLarge);
            }
            let bytes = match read_provider_bytes(
                &provider,
                path,
                limit,
                timeout,
                cancel,
                &self.runtime_handle,
                pace,
                &progress,
            ) {
                Ok(bytes) => bytes,
                Err(error) => return session_error(error),
            };
            if cancel.is_cancelled() {
                return JobResult::Cancelled;
            }
            self.resources.prepare_subtitle_bytes(
                &bytes,
                &ext,
                Some(basename),
                &self.options.cache_dir,
                self.options.cache_limit_bytes,
            )
        };
        match result {
            Ok(file) => JobResult::Subtitle(file),
            Err(error) => session_error(error),
        }
    }

    pub(super) fn work_prepare_subtitle(
        &self,
        source_id: SubtitleSourceId,
        cancel: &CancellationToken,
    ) -> JobResult {
        self.run_add_subtitle_check_hook();
        if cancel.is_cancelled() {
            self.take_subtitle_source(source_id);
            return JobResult::Cancelled;
        }
        let Some(source) = self.take_subtitle_source(source_id) else {
            return failed("subtitle source is missing", OpenErrorCategory::Interrupted);
        };
        match prepare_subtitle_from_source(
            &self.resources,
            source,
            &self.options.cache_dir,
            self.options.cache_limit_bytes,
            cancel,
            &self.runtime_handle,
        ) {
            Ok(file) => JobResult::Subtitle(file),
            Err(error) => session_error(error),
        }
    }
}
