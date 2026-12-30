use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;
use tokio_util::sync::CancellationToken;
use velox_model::library::AttachmentKind;
use velox_protocol::{EntryKind, FileSystem};

use crate::clock::Clock;
use crate::connect::map_protocol_error;
use crate::error::SourceError;

const SUMMARY_TTL_SEC: i64 = 600;
const SUMMARY_COUNT_LIMIT: u64 = 2000;

/// Per-folder counts used for the small caption under a folder name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSummary {
    pub path: String,
    pub folder_count: u64,
    pub video_count: u64,
    pub photo_count: u64,
    pub subtitle_count: u64,
    pub other_count: u64,
    /// True when the account cannot read this folder.
    pub locked: bool,
    pub locked_account: Option<String>,
    /// True when more than 2000 entries existed; UI shows the "2000+" marker.
    pub over_2000: bool,
    /// True when this folder could not be read; other folders still complete.
    pub unreadable: bool,
}

impl FolderSummary {
    fn empty(path: &str) -> Self {
        Self {
            path: path.to_string(),
            folder_count: 0,
            video_count: 0,
            photo_count: 0,
            subtitle_count: 0,
            other_count: 0,
            locked: false,
            locked_account: None,
            over_2000: false,
            unreadable: false,
        }
    }

    fn locked(path: &str, account: Option<String>) -> Self {
        Self {
            path: path.to_string(),
            folder_count: 0,
            video_count: 0,
            photo_count: 0,
            subtitle_count: 0,
            other_count: 0,
            locked: true,
            locked_account: account,
            over_2000: false,
            unreadable: false,
        }
    }

    fn unreadable(path: &str) -> Self {
        Self {
            path: path.to_string(),
            folder_count: 0,
            video_count: 0,
            photo_count: 0,
            subtitle_count: 0,
            other_count: 0,
            locked: false,
            locked_account: None,
            over_2000: false,
            unreadable: true,
        }
    }
}

/// In-memory summary cache with a ten minute TTL.
pub struct SummaryCache {
    entries: Mutex<std::collections::HashMap<String, (i64, FolderSummary)>>,
}

impl SummaryCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn get(&self, key: &str, now: i64) -> Option<FolderSummary> {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match map.get(key) {
            Some((stored_at, summary)) => {
                if now.saturating_sub(*stored_at) <= SUMMARY_TTL_SEC {
                    Some(summary.clone())
                } else {
                    map.remove(key);
                    None
                }
            }
            None => None,
        }
    }

    fn put(&self, key: String, now: i64, summary: FolderSummary) {
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.retain(|_, (stored_at, _)| now.saturating_sub(*stored_at) <= SUMMARY_TTL_SEC);
        if map.len() > 20_000 {
            let oldest = map
                .iter()
                .min_by_key(|(_, (stored_at, _))| *stored_at)
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                map.remove(&oldest);
            }
        }
        map.insert(key, (now, summary));
    }
}

impl Default for SummaryCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Streaming result of summarizing a batch of folders, in input order.
pub struct FolderSummarizer {
    rx: mpsc::Receiver<Result<FolderSummary, SourceError>>,
    cancel: CancellationToken,
    abort: Option<AbortHandle>,
    done: bool,
}

impl FolderSummarizer {
    pub async fn next(&mut self) -> Option<Result<FolderSummary, SourceError>> {
        if self.done {
            return None;
        }
        match self.rx.recv().await {
            Some(item) => {
                if item.is_err() {
                    self.done = true;
                }
                Some(item)
            }
            None => {
                self.done = true;
                None
            }
        }
    }
}

impl Drop for FolderSummarizer {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

fn classify(name: &str) -> crate::browse::FileCategory {
    if velox_scan::media::is_video_name(name) {
        crate::browse::FileCategory::Video
    } else {
        match velox_scan::media::attachment_kind(name) {
            Some(AttachmentKind::Image) => crate::browse::FileCategory::Photo,
            Some(AttachmentKind::Subtitle) => crate::browse::FileCategory::Subtitle,
            _ => crate::browse::FileCategory::Other,
        }
    }
}

type SourceOfflineCheck = Option<Arc<dyn Fn() -> bool + Send + Sync>>;

fn summary_from_error(
    mapped: SourceError,
    path: &str,
    account: Option<&str>,
    unauthorized_is_locked: bool,
    is_source_offline: Option<&Arc<dyn Fn() -> bool + Send + Sync>>,
) -> (Result<FolderSummary, SourceError>, bool) {
    match mapped {
        SourceError::PermissionDenied { account } => {
            (Ok(FolderSummary::locked(path, account)), false)
        }
        SourceError::WrongPassword if unauthorized_is_locked => (
            Ok(FolderSummary::locked(path, account.map(str::to_string))),
            false,
        ),
        SourceError::WrongPassword => (Err(SourceError::WrongPassword), true),
        SourceError::Offline => {
            if is_source_offline.is_some_and(|is_offline| is_offline()) {
                (Err(SourceError::Offline), true)
            } else {
                (Ok(FolderSummary::unreadable(path)), true)
            }
        }
        SourceError::TemporarilyUnavailable => {
            if is_source_offline.is_some_and(|is_offline| is_offline()) {
                (Err(SourceError::Offline), true)
            } else {
                (Ok(FolderSummary::unreadable(path)), true)
            }
        }
        SourceError::SourceRemoved
        | SourceError::Cancelled
        | SourceError::KeychainLocked
        | SourceError::KeychainUnavailable => (Err(mapped), true),
        _ => (Ok(FolderSummary::unreadable(path)), false),
    }
}

#[allow(clippy::too_many_arguments)]
async fn compute_summary(
    fs: &Arc<dyn FileSystem>,
    path: &str,
    account: Option<&str>,
    trusted_fingerprints: &[String],
    cancel: &CancellationToken,
    clock: &Arc<dyn Clock>,
    timeout: Duration,
    unauthorized_is_locked: bool,
    is_source_offline: Option<&Arc<dyn Fn() -> bool + Send + Sync>>,
) -> (Result<FolderSummary, SourceError>, bool) {
    let deadline = clock.now_monotonic() + timeout;
    let listing = tokio::select! {
        _ = cancel.cancelled() => return (Err(SourceError::Cancelled), true),
        _ = clock.sleep_until(deadline) => {
            return summary_from_error(
                SourceError::Offline,
                path,
                account,
                unauthorized_is_locked,
                is_source_offline,
            );
        }
        result = fs.list(path) => result,
    };
    let mut listing = match listing {
        Ok(listing) => listing,
        Err(error) => {
            let mapped = map_protocol_error(error, trusted_fingerprints, account);
            return summary_from_error(
                mapped,
                path,
                account,
                unauthorized_is_locked,
                is_source_offline,
            );
        }
    };
    let mut summary = FolderSummary::empty(path);
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return (Err(SourceError::Cancelled), true),
            _ = clock.sleep_until(deadline) => {
                return summary_from_error(
                    SourceError::Offline,
                    path,
                    account,
                    unauthorized_is_locked,
                    is_source_offline,
                );
            }
            next = listing.next_batch() => next,
        };
        match next {
            Some(Ok(batch)) => {
                for entry in batch {
                    if entry.name == "." || entry.name == ".." {
                        continue;
                    }
                    if entry.kind == EntryKind::Directory {
                        if velox_scan::media::is_hidden_or_system_folder(&entry) {
                            continue;
                        }
                        summary.folder_count += 1;
                    } else {
                        if !velox_scan::media::is_regular_named_entry(&entry) {
                            continue;
                        }
                        match classify(&entry.name) {
                            crate::browse::FileCategory::Video => summary.video_count += 1,
                            crate::browse::FileCategory::Photo => summary.photo_count += 1,
                            crate::browse::FileCategory::Subtitle => summary.subtitle_count += 1,
                            crate::browse::FileCategory::Other => summary.other_count += 1,
                        }
                    }
                    let total = summary.folder_count
                        + summary.video_count
                        + summary.photo_count
                        + summary.subtitle_count
                        + summary.other_count;
                    if total > SUMMARY_COUNT_LIMIT {
                        summary.over_2000 = true;
                        return (Ok(summary), false);
                    }
                }
            }
            Some(Err(error)) => {
                let mapped = map_protocol_error(error, trusted_fingerprints, account);
                return summary_from_error(
                    mapped,
                    path,
                    account,
                    unauthorized_is_locked,
                    is_source_offline,
                );
            }
            None => break,
        }
    }
    (Ok(summary), false)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_summarizer(
    fs: Arc<dyn FileSystem>,
    clock: Arc<dyn Clock>,
    source_key: String,
    account: Option<String>,
    trusted_fingerprints: Vec<String>,
    cache: Option<Arc<SummaryCache>>,
    paths: Vec<String>,
    unauthorized_is_locked: bool,
    timeout: Duration,
    is_source_offline: SourceOfflineCheck,
) -> FolderSummarizer {
    let (out_tx, out_rx) = mpsc::channel::<Result<FolderSummary, SourceError>>(16);
    let cancel = CancellationToken::new();
    let controller_cancel = cancel.clone();
    let is_draft = is_source_offline.is_none();
    let controller = tokio::spawn(async move {
        if paths.is_empty() {
            return;
        }
        let total = paths.len();
        let paths = Arc::new(paths);
        let next_index = Arc::new(AtomicUsize::new(0));
        let (res_tx, mut res_rx) =
            mpsc::channel::<(usize, (Result<FolderSummary, SourceError>, bool))>(32);
        for _ in 0..2 {
            let worker_cancel = controller_cancel.clone();
            let paths = Arc::clone(&paths);
            let next_index = Arc::clone(&next_index);
            let res_tx = res_tx.clone();
            let fs = Arc::clone(&fs);
            let clock = Arc::clone(&clock);
            let source_key = source_key.clone();
            let account = account.clone();
            let trusted_fingerprints = trusted_fingerprints.clone();
            let cache = cache.clone();
            let is_source_offline = is_source_offline.clone();
            tokio::spawn(async move {
                loop {
                    if worker_cancel.is_cancelled() {
                        return;
                    }
                    let index = next_index.fetch_add(1, Ordering::SeqCst);
                    if index >= paths.len() {
                        return;
                    }
                    let path = paths[index].clone();
                    let cache_key =
                        format!("{source_key}\0{}\0{path}", account.as_deref().unwrap_or(""));
                    let result = if let Some(cache) = &cache {
                        cache.get(&cache_key, clock.now_epoch_sec())
                    } else {
                        None
                    };
                    let result = match result {
                        Some(summary) => (Ok(summary), false),
                        None => {
                            let computed = compute_summary(
                                &fs,
                                &path,
                                account.as_deref(),
                                &trusted_fingerprints,
                                &worker_cancel,
                                &clock,
                                timeout,
                                unauthorized_is_locked,
                                is_source_offline.as_ref(),
                            )
                            .await;
                            if let (Ok(summary), Some(cache)) = (&computed.0, &cache) {
                                if !summary.unreadable {
                                    cache.put(cache_key, clock.now_epoch_sec(), summary.clone());
                                }
                            }
                            computed
                        }
                    };
                    if res_tx.send((index, result)).await.is_err() {
                        return;
                    }
                }
            });
        }
        drop(res_tx);
        let mut pending: BTreeMap<usize, (Result<FolderSummary, SourceError>, bool)> =
            BTreeMap::new();
        let mut next_emit = 0usize;
        let mut consecutive_network_failures = 0usize;
        while next_emit < total {
            let received = tokio::select! {
                _ = controller_cancel.cancelled() => return,
                item = res_rx.recv() => item,
            };
            let Some((index, result)) = received else {
                break;
            };
            pending.insert(index, result);
            while let Some((item, network_failure)) = pending.remove(&next_emit) {
                let is_error = item.is_err();
                if !is_error {
                    let unreadable = item.as_ref().is_ok_and(|summary| summary.unreadable);
                    if unreadable && network_failure {
                        consecutive_network_failures += 1;
                    } else {
                        consecutive_network_failures = 0;
                    }
                    if is_draft && consecutive_network_failures >= 2 {
                        let _ = out_tx.send(Err(SourceError::Offline)).await;
                        return;
                    }
                }
                if out_tx.send(item).await.is_err() {
                    return;
                }
                next_emit += 1;
                if is_error {
                    return;
                }
            }
        }
    });
    let abort = controller.abort_handle();
    FolderSummarizer {
        rx: out_rx,
        cancel,
        abort: Some(abort),
        done: false,
    }
}
