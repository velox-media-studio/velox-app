use crate::media::{
    attachment_kind, epoch_sec_from_modified, extension_lower, is_aria2_name, is_bdmv_folder,
    is_bdmv_stream_folder, is_hidden_or_system_folder, is_incomplete_extension, is_iso_name,
    is_video_entry, is_video_ts_folder, sanitize_error,
};
use crate::progress::{ProgressEmitter, ProgressSink};
use crate::types::{
    normalize_scope, ScanError, ScanFailureInfo, ScanFailureKind, ScanOptions, ScanOutcome,
    ScanProgress, ScanReport, ScanStage, UnreadableFolder, UnsupportedEntry, UnsupportedKind,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::pending;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinSet};
use tokio_util::sync::CancellationToken;
use velox_model::library::{
    ConfirmedMove, FolderAttachment, FolderKind, LibraryFolderRule, ScannedFile, SourceKind,
};
use velox_protocol::{DirEntry, EntryKind, FileSystem, ProtocolError};
use velox_storage::{
    DiscardResult, FastHashMap, FastHashSet, FinishScanOptions, ScanSnapshot, SnapshotMatch,
    StorageError, VeloxDatabase,
};

enum FolderEvent {
    Batch {
        folder: String,
        entries: Vec<DirEntry>,
    },
    Complete {
        folder: String,
    },
    Failed {
        folder: String,
        error: ProtocolError,
    },
    Panicked {
        folder: String,
    },
}

enum Control {
    Continue,
    UserCancelled,
    SourceRemoved,
    StopOffline(String),
    StopFailed(ScanFailureInfo),
    FinishDeletedScope,
}

enum RootCheck {
    Ok,
    Empty,
    Cancelled,
    Auth,
    Error,
}

enum FileStatOutcome {
    NotFound,
    Found,
    Unauthorized,
    Error,
    Cancelled,
}

#[derive(Default)]
struct FolderState {
    emitted_paths: FastHashSet<String>,
    seen_dirs: FastHashSet<String>,
    attachments: Vec<FolderAttachment>,
    aria2_bases: FastHashSet<String>,
    bdmv_candidates: Vec<ScannedFile>,
}

impl FolderState {
    fn clear(&mut self) {
        self.emitted_paths.clear();
        self.seen_dirs.clear();
        self.attachments.clear();
        self.aria2_bases.clear();
        self.bdmv_candidates.clear();
    }
}

type FolderCallback = std::sync::Mutex<Box<dyn FnMut(String) + Send>>;

struct Scanner {
    fs: Arc<dyn FileSystem>,
    db: Arc<VeloxDatabase>,
    source_id: u64,
    scope: String,
    options: ScanOptions,
    folder_events: Option<FolderCallback>,
    pending_folder_events: Vec<String>,
    cancel: CancellationToken,
    job_token: CancellationToken,
    scan_id: Option<u64>,
    rules: Vec<LibraryFolderRule>,
    use_snapshot: bool,
    existing: ScanSnapshot,
    scratch_state: FolderState,
    emitter: ProgressEmitter,
    started: Instant,
    initial_folder: String,
    initial_pending: bool,
    pending_folders: VecDeque<String>,
    deferred_symlinks: BTreeSet<String>,
    active_folders: Vec<String>,
    active_handles: FastHashMap<String, AbortHandle>,
    active_states: FastHashMap<String, FolderState>,
    visited_identity: FastHashSet<String>,
    queued_paths: FastHashSet<String>,
    pending_files: Vec<ScannedFile>,
    pending_since: Option<Instant>,
    late_suppressed: Vec<String>,
    totals_new: u64,
    totals_changed: u64,
    totals_unchanged: u64,
    videos_found: u64,
    skipped: u64,
    folders_scanned: u64,
    listed_folders: FastHashSet<String>,
    listed_children: FastHashMap<String, FastHashSet<String>>,
    scanned_folders: Vec<String>,
    unreadable: Vec<UnreadableFolder>,
    unsupported: Vec<UnsupportedEntry>,
    consecutive_network_failures: u32,
    saw_not_found: bool,
    confirmed_deleted: bool,
    confirmed_deleted_scope: bool,
    source_was_ready: bool,
    attachments_changed: bool,
    unchanged_attachment_folders: u64,
    files_moved: u64,
    files_marked_missing: u64,
    empty_scan_skipped: bool,
}

fn folder_of_locator(locator: &str) -> &str {
    match locator.rfind('/') {
        Some(index) => &locator[..index],
        None => "",
    }
}

fn effective_rule(rules: &[LibraryFolderRule], folder: &str) -> LibraryFolderRule {
    let mut best: Option<&LibraryFolderRule> = None;
    for rule in rules {
        let matches = if rule.path.is_empty() {
            true
        } else {
            folder == rule.path
                || folder
                    .strip_prefix(&rule.path)
                    .is_some_and(|rest| rest.starts_with('/'))
        };
        if matches && best.is_none_or(|current| rule.path.len() > current.path.len()) {
            best = Some(rule);
        }
    }
    best.cloned().unwrap_or(LibraryFolderRule {
        path: String::new(),
        included: true,
        kind: FolderKind::Auto,
    })
}

fn has_included_descendant(rules: &[LibraryFolderRule], folder: &str) -> bool {
    rules.iter().any(|rule| {
        rule.included
            && !rule.path.is_empty()
            && rule.path.len() > folder.len()
            && rule
                .path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn is_not_found(error: &ProtocolError) -> bool {
    matches!(error, ProtocolError::NotFound(_))
        || matches!(
            error,
            ProtocolError::Io(io) if io.kind() == std::io::ErrorKind::NotFound
        )
}

fn is_unauthorized(error: &ProtocolError) -> bool {
    matches!(error, ProtocolError::Unauthorized)
}

fn parent_of_folder(folder: &str) -> &str {
    match folder.rfind('/') {
        Some(index) => &folder[..index],
        None => "",
    }
}

fn immediate_child_path<'a>(parent: &str, descendant: &'a str) -> Option<&'a str> {
    if descendant == parent {
        return None;
    }
    if parent.is_empty() {
        return descendant.split('/').next();
    }
    descendant
        .strip_prefix(parent)
        .and_then(|rest| rest.strip_prefix('/'))
        .and_then(|rest| rest.split('/').next())
}

fn relative_depth(path: &str, scope: &str) -> u32 {
    if scope.is_empty() {
        if path.is_empty() {
            0
        } else {
            path.split('/').count() as u32
        }
    } else if path == scope {
        0
    } else {
        path.strip_prefix(scope)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| rest.split('/').count() as u32)
            .unwrap_or(0)
    }
}

async fn wait_optional_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => {
            let tokio_deadline = tokio::time::Instant::from_std(deadline);
            tokio::time::sleep_until(tokio_deadline).await;
        }
        None => pending::<()>().await,
    }
}

async fn send_event(
    tx: &mpsc::Sender<FolderEvent>,
    token: &CancellationToken,
    event: FolderEvent,
) -> bool {
    tokio::select! {
        _ = token.cancelled() => false,
        result = tx.send(event) => result.is_ok(),
    }
}

async fn run_folder_task(
    fs: Arc<dyn FileSystem>,
    folder: String,
    options: ScanOptions,
    token: CancellationToken,
    tx: mpsc::Sender<FolderEvent>,
) {
    let max_attempts = options.max_retries.saturating_add(1).max(1);
    let mut attempt = 0_u32;
    loop {
        if token.is_cancelled() {
            return;
        }
        let list_future = fs.list(&folder);
        let listed = tokio::select! {
            _ = token.cancelled() => return,
            result = list_future => result,
        };
        let listing_error = match listed {
            Ok(mut entries) => {
                let error = loop {
                    let next = tokio::select! {
                        _ = token.cancelled() => return,
                        next = entries.next_batch() => next,
                    };
                    match next {
                        Some(Ok(batch)) => {
                            if batch.is_empty() {
                                continue;
                            }
                            if !send_event(
                                &tx,
                                &token,
                                FolderEvent::Batch {
                                    folder: folder.clone(),
                                    entries: batch,
                                },
                            )
                            .await
                            {
                                return;
                            }
                        }
                        Some(Err(err)) => break err,
                        None => {
                            let _ = send_event(
                                &tx,
                                &token,
                                FolderEvent::Complete { folder },
                            )
                            .await;
                            return;
                        }
                    }
                };
                error
            }
            Err(err) => err,
        };
        if !listing_error.is_transient() || attempt + 1 >= max_attempts {
            let _ = send_event(
                &tx,
                &token,
                FolderEvent::Failed {
                    folder,
                    error: listing_error,
                },
            )
            .await;
            return;
        }
        let multiplier = 1_u32 << attempt.min(8);
        let delay = options
            .retry_base_delay
            .saturating_mul(multiplier)
            .min(options.retry_max_delay);
        attempt += 1;
        if !delay.is_zero() {
            tokio::select! {
                _ = token.cancelled() => return,
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn scan_source_impl(
    fs: Arc<dyn FileSystem>,
    db: Arc<VeloxDatabase>,
    source_id: u64,
    scope: String,
    options: ScanOptions,
    cancel: CancellationToken,
    progress: impl FnMut(ScanProgress) + Send + 'static,
    folder_events: Option<Box<dyn FnMut(String) + Send>>,
) -> Result<ScanReport, ScanError> {
    let started = Instant::now();
    let scope = normalize_scope(&scope)?;
    let db_for_load = Arc::clone(&db);
    let source = tokio::task::spawn_blocking(move || db_for_load.get_source(source_id))
        .await
        .map_err(|err| ScanError::TaskFailed(err.to_string()))?
        .map_err(|err| ScanError::Storage(err.to_string()))?;
    let Some(source) = source else {
        return Err(ScanError::SourceNotFound { id: source_id });
    };
    match source.kind {
        SourceKind::Local | SourceKind::Webdav | SourceKind::Smb => {}
        SourceKind::Jellyfin | SourceKind::Emby | SourceKind::Plex => {
            return Err(ScanError::UnsupportedSourceKind {
                kind: format!("{:?}", source.kind),
            });
        }
    }

    let source_was_ready = source.available
        && source.last_scan_status == Some(velox_model::library::ScanStatus::Completed);

    let db_for_rules = Arc::clone(&db);
    let rules = tokio::task::spawn_blocking(move || db_for_rules.list_library_folders(source_id))
        .await
        .map_err(|err| ScanError::TaskFailed(err.to_string()))?
        .map_err(|err| ScanError::Storage(err.to_string()))?;

    let use_snapshot = scope.is_empty();
    let existing = if use_snapshot {
        let db_for_snapshot = Arc::clone(&db);
        tokio::task::spawn_blocking(move || db_for_snapshot.load_scan_snapshot(source_id, ""))
            .await
            .map_err(|err| ScanError::TaskFailed(err.to_string()))?
            .map_err(|err| ScanError::Storage(err.to_string()))?
    } else {
        ScanSnapshot::default()
    };

    let sink = ProgressSink::new(Box::new(progress));
    let emitter = ProgressEmitter::new(sink);
    let job_token = cancel.child_token();
    let initial_folder = scope.clone();
    let mut scanner = Scanner {
        fs,
        db,
        source_id,
        scope,
        options,
        folder_events: folder_events.map(std::sync::Mutex::new),
        pending_folder_events: Vec::new(),
        cancel,
        job_token,
        scan_id: None,
        rules,
        use_snapshot,
        existing,
        scratch_state: FolderState::default(),
        emitter,
        started,
        initial_folder: initial_folder.clone(),
        initial_pending: true,
        pending_folders: VecDeque::from([initial_folder]),
        deferred_symlinks: BTreeSet::new(),
        active_folders: Vec::new(),
        active_handles: FastHashMap::default(),
        active_states: FastHashMap::default(),
        visited_identity: FastHashSet::default(),
        queued_paths: FastHashSet::default(),
        pending_files: Vec::new(),
        pending_since: None,
        late_suppressed: Vec::new(),
        totals_new: 0,
        totals_changed: 0,
        totals_unchanged: 0,
        videos_found: 0,
        skipped: 0,
        folders_scanned: 0,
        listed_folders: FastHashSet::default(),
        listed_children: FastHashMap::default(),
        scanned_folders: Vec::new(),
        unreadable: Vec::new(),
        unsupported: Vec::new(),
        consecutive_network_failures: 0,
        saw_not_found: false,
        confirmed_deleted: false,
        confirmed_deleted_scope: false,
        source_was_ready,
        attachments_changed: false,
        unchanged_attachment_folders: 0,
        files_moved: 0,
        files_marked_missing: 0,
        empty_scan_skipped: false,
    };
    scanner.run().await
}

impl Scanner {
    fn emit(&mut self, stage: ScanStage, force: bool) {
        if !force && !self.emitter.time_until_next_slot().is_zero() {
            return;
        }
        let progress = ScanProgress {
            stage,
            folders_scanned: self.folders_scanned,
            folders_pending: (self.pending_folders.len() + self.deferred_symlinks.len()) as u64,
            video_files_found: self.videos_found,
            files_new: self.totals_new,
            files_changed: self.totals_changed,
            current_folder: self.active_folders.last().cloned(),
        };
        self.emitter.emit(progress, force);
    }

    async fn run(&mut self) -> Result<ScanReport, ScanError> {
        let result = self.run_inner().await;
        if let Err(err) = &result {
            self.cancel_tasks();
            let _ = self
                .fail_scan("scan failed while updating the library")
                .await;
            return Err(err.clone());
        }
        result
    }

    fn cancel_tasks(&mut self) {
        self.job_token.cancel();
        let handles: Vec<AbortHandle> = self.active_handles.drain().map(|(_, h)| h).collect();
        for handle in handles {
            handle.abort();
        }
        self.active_folders.clear();
        self.active_states.clear();
    }

    async fn stop_report(&mut self, control: Control) -> ScanReport {
        self.cancel_tasks();
        match control {
            Control::UserCancelled => {
                self.stop_cancel().await;
                self.build_report(ScanOutcome::Cancelled, None, ScanStage::Cancelled)
            }
            Control::SourceRemoved => {
                self.build_report(ScanOutcome::Cancelled, None, ScanStage::Cancelled)
            }
            Control::StopOffline(message) => {
                let source_removed = self.abort_scan().await;
                if source_removed {
                    self.build_report(ScanOutcome::Cancelled, None, ScanStage::Cancelled)
                } else {
                    self.build_report(
                        ScanOutcome::Offline,
                        Some(ScanFailureInfo {
                            kind: ScanFailureKind::Network,
                            message,
                        }),
                        ScanStage::Offline,
                    )
                }
            }
            Control::StopFailed(failure) => {
                let source_removed = self.fail_scan(&failure.message).await;
                if source_removed {
                    self.build_report(ScanOutcome::Cancelled, None, ScanStage::Cancelled)
                } else {
                    self.build_report(ScanOutcome::Failed, Some(failure), ScanStage::Failed)
                }
            }
            Control::Continue | Control::FinishDeletedScope => {
                self.build_report(ScanOutcome::Completed, None, ScanStage::Completed)
            }
        }
    }

    async fn emit_finishing(&mut self) -> Control {
        let wait = self.emitter.time_until_next_slot();
        if !wait.is_zero() {
            tokio::select! {
                _ = self.cancel.cancelled() => return Control::UserCancelled,
                _ = tokio::time::sleep(wait) => {}
            }
        }
        if self.cancel.is_cancelled() {
            return Control::UserCancelled;
        }
        self.emit(ScanStage::Finishing, false);
        Control::Continue
    }

    async fn run_inner(&mut self) -> Result<ScanReport, ScanError> {
        self.emit(ScanStage::Preparing, true);
        let initial = self.initial_folder.clone();
        if let Some(identity) = self.fs.directory_identity(&initial).await {
            self.visited_identity.insert(identity);
        }
        self.queued_paths.insert(initial);
        self.emit(ScanStage::Scanning, false);

        let (tx, mut rx) = mpsc::channel::<FolderEvent>(
            self.options.max_concurrent_folders.saturating_mul(8) + 16,
        );
        let mut control = Control::Continue;

        'outer: loop {
            if self.pending_folders.is_empty()
                && self.active_folders.is_empty()
                && self.deferred_symlinks.is_empty()
            {
                break;
            }
            self.spawn_pending(&tx).await;
            if self.pending_folders.is_empty()
                && self.active_folders.is_empty()
                && self.deferred_symlinks.is_empty()
            {
                break;
            }
            self.emit(ScanStage::Scanning, false);

            let deadline = if self.pending_files.is_empty() {
                None
            } else {
                self.pending_since
                    .map(|since| since + self.options.batch_max_delay)
            };
            tokio::select! {
                _ = self.cancel.cancelled() => {
                    control = Control::UserCancelled;
                    break 'outer;
                }
                event = rx.recv() => {
                    let Some(event) = event else {
                        continue;
                    };
                    control = self.handle_event(event).await?;
                    if !matches!(control, Control::Continue) {
                        break 'outer;
                    }
                    if self.pending_files.len() >= self.options.batch_max_files {
                        match self.flush_files().await? {
                            Control::Continue => {}
                            other => {
                                control = other;
                                break 'outer;
                            }
                        }
                    }
                }
                _ = wait_optional_deadline(deadline) => {
                    if !self.pending_files.is_empty() {
                        match self.flush_files().await? {
                            Control::Continue => {}
                            other => {
                                control = other;
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }

        match control {
            Control::UserCancelled
            | Control::SourceRemoved
            | Control::StopOffline(_)
            | Control::StopFailed(_) => {
                let report = self.stop_report(control).await;
                Ok(report)
            }
            Control::FinishDeletedScope | Control::Continue => {
                if self.saw_not_found {
                    let invalid = match self.check_root_non_empty().await {
                        RootCheck::Ok => None,
                        RootCheck::Empty => Some(Control::StopOffline(
                            "source root is empty after a folder disappeared".to_string(),
                        )),
                        RootCheck::Cancelled => Some(Control::UserCancelled),
                        RootCheck::Auth => Some(Control::StopFailed(ScanFailureInfo {
                            kind: ScanFailureKind::Unauthorized,
                            message: "authentication failed at the source root".to_string(),
                        })),
                        RootCheck::Error => Some(Control::StopOffline(
                            "source root is not available".to_string(),
                        )),
                    };
                    if let Some(invalid) = invalid {
                        let report = self.stop_report(invalid).await;
                        return Ok(report);
                    }
                }
                match self.emit_finishing().await {
                    Control::Continue => {}
                    other => {
                        let report = self.stop_report(other).await;
                        return Ok(report);
                    }
                }
                match self.finish_completed().await? {
                    Control::Continue => {
                        self.cancel_tasks();
                        Ok(self.build_report(ScanOutcome::Completed, None, ScanStage::Completed))
                    }
                    other => {
                        let report = self.stop_report(other).await;
                        Ok(report)
                    }
                }
            }
        }
    }

    async fn spawn_pending(&mut self, tx: &mpsc::Sender<FolderEvent>) {
        let limit = self.options.max_concurrent_folders.max(1);
        loop {
            if self.active_folders.len() >= limit {
                break;
            }
            let folder = if let Some(folder) = self.pending_folders.pop_front() {
                folder
            } else if self.active_folders.is_empty() && self.pending_folders.is_empty() {
                let Some(folder) = self.deferred_symlinks.pop_first() else {
                    break;
                };
                let identity = tokio::select! {
                    _ = self.job_token.cancelled() => return,
                    id = self.fs.directory_identity(&folder) => id,
                };
                if let Some(identity) = identity {
                    if !self.visited_identity.insert(identity) {
                        self.queued_paths.remove(&folder);
                        self.skipped += 1;
                        continue;
                    }
                }
                folder
            } else {
                break;
            };
            self.active_folders.push(folder.clone());
            let fs = Arc::clone(&self.fs);
            let task_folder = folder.clone();
            let options = self.options.clone();
            let token = self.job_token.clone();
            let tx_task = tx.clone();
            let handle = tokio::spawn(async move {
                struct PanicGuard {
                    folder: Option<String>,
                    token: CancellationToken,
                    tx: mpsc::Sender<FolderEvent>,
                }
                impl Drop for PanicGuard {
                    fn drop(&mut self) {
                        if std::thread::panicking() && !self.token.is_cancelled() {
                            if let Some(folder) = self.folder.take() {
                                let _ = self.tx.try_send(FolderEvent::Panicked { folder });
                            }
                        }
                    }
                }
                let mut guard = PanicGuard {
                    folder: Some(task_folder.clone()),
                    token: token.clone(),
                    tx: tx_task.clone(),
                };
                run_folder_task(fs, task_folder, options, token, tx_task).await;
                guard.folder = None;
            });
            self.active_handles.insert(folder, handle.abort_handle());
            drop(handle);
        }
    }

    async fn handle_event(&mut self, event: FolderEvent) -> Result<Control, ScanError> {
        match event {
            FolderEvent::Batch { folder, entries } => self.handle_batch(&folder, entries).await,
            FolderEvent::Complete { folder } => self.handle_complete(folder).await,
            FolderEvent::Failed { folder, error } => self.handle_failed(folder, error).await,
            FolderEvent::Panicked { folder } => {
                self.remove_active(&folder);
                self.active_states.remove(&folder);
                Err(ScanError::TaskFailed(
                    "folder listing task panicked".to_string(),
                ))
            }
        }
    }

    async fn handle_batch(
        &mut self,
        folder: &str,
        entries: Vec<DirEntry>,
    ) -> Result<Control, ScanError> {
        let mut state = match self.active_states.remove(folder) {
            Some(existing_state) => existing_state,
            None => {
                let mut reused = std::mem::take(&mut self.scratch_state);
                reused.clear();
                reused
            }
        };
        let outcome = self.process_batch(folder, entries, &mut state).await?;
        self.active_states.insert(folder.to_string(), state);
        Ok(outcome)
    }

    async fn process_batch(
        &mut self,
        folder: &str,
        entries: Vec<DirEntry>,
        state: &mut FolderState,
    ) -> Result<Control, ScanError> {
        let current_included = effective_rule(&self.rules, folder).included;
        let bdmv_folder = is_bdmv_folder(folder);
        let bdmv_stream = is_bdmv_stream_folder(folder);
        let mut outcome = Control::Continue;
        for entry in entries {
            if !state.emitted_paths.is_empty() && state.emitted_paths.contains(&entry.path) {
                continue;
            }
            match entry.kind {
                EntryKind::Directory => {
                    state.emitted_paths.insert(entry.path.clone());
                    state.seen_dirs.insert(entry.path.clone());
                    if bdmv_stream {
                        self.skipped += 1;
                        continue;
                    }
                    self.handle_directory_entry(folder, &entry, bdmv_folder)
                        .await?;
                }
                EntryKind::File => {
                    if entry.name.starts_with('.') {
                        state.emitted_paths.insert(entry.path);
                        self.skipped += 1;
                        continue;
                    }
                    if !current_included && !bdmv_stream {
                        state.emitted_paths.insert(entry.path);
                        self.skipped += 1;
                        continue;
                    }
                    if bdmv_folder {
                        state.emitted_paths.insert(entry.path);
                        self.skipped += 1;
                        continue;
                    }
                    if bdmv_stream {
                        state.emitted_paths.insert(entry.path.clone());
                        self.handle_bdmv_stream_file(state, &entry);
                    } else {
                        match self
                            .handle_file_entry(state, entry, current_included)
                            .await?
                        {
                            Control::Continue => {}
                            other => {
                                outcome = other;
                                break;
                            }
                        }
                    }
                }
                EntryKind::Other => {
                    state.emitted_paths.insert(entry.path);
                    self.skipped += 1;
                }
            }
            if self.pending_files.len() >= self.options.batch_max_files {
                match self.flush_files().await? {
                    Control::Continue => {}
                    other => {
                        outcome = other;
                        break;
                    }
                }
            }
        }
        Ok(outcome)
    }

    async fn handle_directory_entry(
        &mut self,
        _folder: &str,
        entry: &DirEntry,
        in_bdmv: bool,
    ) -> Result<(), ScanError> {
        if is_hidden_or_system_folder(entry) {
            self.skipped += 1;
            return Ok(());
        }
        if is_video_ts_folder(&entry.path) {
            self.unsupported.push(UnsupportedEntry {
                path: entry.path.clone(),
                kind: UnsupportedKind::VideoTs,
            });
            self.skipped += 1;
            return Ok(());
        }
        if in_bdmv && !entry.name.eq_ignore_ascii_case("STREAM") {
            self.skipped += 1;
            return Ok(());
        }
        if !in_bdmv {
            let rule = effective_rule(&self.rules, &entry.path);
            if !rule.included && !has_included_descendant(&self.rules, &entry.path) {
                self.skipped += 1;
                return Ok(());
            }
        }
        if relative_depth(&entry.path, &self.scope) > self.options.max_depth {
            self.skipped += 1;
            return Ok(());
        }
        if !self.queued_paths.insert(entry.path.clone()) {
            self.skipped += 1;
            return Ok(());
        }
        if entry.symlink {
            self.deferred_symlinks.insert(entry.path.clone());
            return Ok(());
        }
        let identity = tokio::select! {
            _ = self.job_token.cancelled() => {
                self.queued_paths.remove(&entry.path);
                return Ok(());
            }
            id = self.fs.directory_identity(&entry.path) => id,
        };
        if let Some(identity) = identity {
            if !self.visited_identity.insert(identity) {
                self.queued_paths.remove(&entry.path);
                self.skipped += 1;
                return Ok(());
            }
        }
        self.pending_folders.push_back(entry.path.clone());
        Ok(())
    }

    fn handle_bdmv_stream_file(&mut self, state: &mut FolderState, entry: &DirEntry) {
        if is_aria2_name(&entry.name) {
            let base = strip_aria2(&entry.path);
            state.aria2_bases.insert(base);
            self.skipped += 1;
            return;
        }
        if extension_lower(&entry.name).as_deref() != Some("m2ts") {
            self.skipped += 1;
            return;
        }
        let Some(size) = entry.size else {
            self.skipped += 1;
            return;
        };
        if size == 0 || size < self.options.min_video_bytes {
            self.skipped += 1;
            return;
        }
        let scanned = ScannedFile {
            locator: entry.path.clone(),
            size_bytes: size,
            modified_at_epoch_sec: epoch_sec_from_modified(entry.modified),
            etag: entry.etag.clone(),
        };
        state.bdmv_candidates.push(scanned);
    }

    async fn handle_file_entry(
        &mut self,
        state: &mut FolderState,
        entry: DirEntry,
        included: bool,
    ) -> Result<Control, ScanError> {
        if is_iso_name(&entry.name) {
            self.unsupported.push(UnsupportedEntry {
                path: entry.path.clone(),
                kind: UnsupportedKind::Iso,
            });
            state.emitted_paths.insert(entry.path);
            self.skipped += 1;
            return Ok(Control::Continue);
        }
        if is_incomplete_extension(&entry.name) {
            state.emitted_paths.insert(entry.path);
            self.skipped += 1;
            return Ok(Control::Continue);
        }
        if is_aria2_name(&entry.name) {
            let base = strip_aria2(&entry.path);
            state.emitted_paths.insert(entry.path);
            state.aria2_bases.insert(base.clone());
            if self.use_snapshot && self.existing.unmatch_unchanged(&base) {
                self.totals_unchanged = self.totals_unchanged.saturating_sub(1);
                self.videos_found = self.videos_found.saturating_sub(1);
            } else if let Some(index) = self
                .pending_files
                .iter()
                .position(|item| item.locator == base)
            {
                self.pending_files.remove(index);
                self.videos_found = self.videos_found.saturating_sub(1);
            } else {
                self.late_suppressed.push(base);
            }
            self.skipped += 1;
            return Ok(Control::Continue);
        }
        if is_video_entry(&entry) {
            let Some(size) = entry.size else {
                state.emitted_paths.insert(entry.path);
                self.skipped += 1;
                return Ok(Control::Continue);
            };
            if size == 0 || size < self.options.min_video_bytes {
                state.emitted_paths.insert(entry.path);
                self.skipped += 1;
                return Ok(Control::Continue);
            }
            if !state.aria2_bases.is_empty() && state.aria2_bases.contains(&entry.path) {
                state.emitted_paths.insert(entry.path);
                self.skipped += 1;
                return Ok(Control::Continue);
            }
            let modified = epoch_sec_from_modified(entry.modified);
            if self.use_snapshot {
                match self.existing.match_file(
                    &entry.path,
                    size,
                    modified,
                    entry.etag.as_deref(),
                    included,
                ) {
                    SnapshotMatch::Duplicate => return Ok(Control::Continue),
                    SnapshotMatch::Unchanged => {
                        self.totals_unchanged += 1;
                        self.videos_found += 1;
                        return Ok(Control::Continue);
                    }
                    SnapshotMatch::NeedsWrite => {}
                }
            }
            state.emitted_paths.insert(entry.path.clone());
            self.pending_files.push(ScannedFile {
                locator: entry.path,
                size_bytes: size,
                modified_at_epoch_sec: modified,
                etag: entry.etag,
            });
            if self.pending_since.is_none() {
                self.pending_since = Some(Instant::now());
            }
            self.videos_found += 1;
            return Ok(Control::Continue);
        }
        if let Some(kind) = attachment_kind(&entry.name) {
            let Some(size) = entry.size else {
                state.emitted_paths.insert(entry.path);
                self.skipped += 1;
                return Ok(Control::Continue);
            };
            if size == 0 {
                state.emitted_paths.insert(entry.path);
                self.skipped += 1;
                return Ok(Control::Continue);
            }
            state.emitted_paths.insert(entry.path);
            state.attachments.push(FolderAttachment {
                name: entry.name,
                kind,
                size_bytes: size,
                modified_at_epoch_sec: epoch_sec_from_modified(entry.modified),
                etag: entry.etag,
            });
            return Ok(Control::Continue);
        }
        state.emitted_paths.insert(entry.path);
        self.skipped += 1;
        Ok(Control::Continue)
    }

    fn emit_pending_folder_events(&mut self) {
        if self.pending_folder_events.is_empty() {
            return;
        }
        let folders = std::mem::take(&mut self.pending_folder_events);
        if let Some(callback) = self.folder_events.as_ref() {
            if let Ok(mut callback) = callback.lock() {
                for folder in folders {
                    (*callback)(folder);
                }
            }
        }
    }

    async fn flush_files(&mut self) -> Result<Control, ScanError> {
        if self.pending_files.is_empty() {
            self.pending_since = None;
            self.emit_pending_folder_events();
            return Ok(Control::Continue);
        }
        let batch = std::mem::take(&mut self.pending_files);
        self.pending_since = None;
        let Some(scan_id) = self.ensure_scan().await? else {
            return Ok(Control::SourceRemoved);
        };
        let db = Arc::clone(&self.db);
        let result = tokio::task::spawn_blocking(move || db.write_scan_batch(scan_id, &batch))
            .await
            .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
        match result {
            Ok(result) => {
                self.totals_new += result.new_file_ids.len() as u64;
                self.totals_changed += result.changed_file_ids.len() as u64;
                self.totals_unchanged += result.unchanged_file_ids.len() as u64;
                self.skipped += result.skipped.len() as u64;
                self.emit_pending_folder_events();
                self.emit(ScanStage::Scanning, false);
                Ok(Control::Continue)
            }
            Err(err @ (StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                if self.source_is_removed().await {
                    Ok(Control::SourceRemoved)
                } else {
                    Err(ScanError::Storage(err.to_string()))
                }
            }
            Err(err) => Err(ScanError::Storage(err.to_string())),
        }
    }

    async fn handle_complete(&mut self, folder: String) -> Result<Control, ScanError> {
        let mut state = self.active_states.remove(&folder).unwrap_or_default();
        let result = self.finish_folder_complete(folder, &mut state).await;
        self.scratch_state = state;
        result
    }

    async fn finish_folder_complete(
        &mut self,
        folder: String,
        state: &mut FolderState,
    ) -> Result<Control, ScanError> {
        self.remove_active(&folder);
        self.consecutive_network_failures = 0;
        if folder == self.initial_folder && self.initial_pending {
            self.initial_pending = false;
        }
        if is_bdmv_stream_folder(&folder) {
            let mut best: Option<ScannedFile> = None;
            for candidate in state.bdmv_candidates.drain(..) {
                if state.aria2_bases.contains(&candidate.locator) {
                    self.skipped += 1;
                    continue;
                }
                let replace = match &best {
                    None => true,
                    Some(current) => {
                        candidate.size_bytes > current.size_bytes
                            || (candidate.size_bytes == current.size_bytes
                                && candidate.locator < current.locator)
                    }
                };
                if replace {
                    if best.is_some() {
                        self.skipped += 1;
                    }
                    best = Some(candidate);
                } else {
                    self.skipped += 1;
                }
            }
            if let Some(best) = best {
                let included = effective_rule(&self.rules, folder_of_locator(&best.locator)).included;
                let matched = if self.use_snapshot {
                    self.existing.match_file(
                        &best.locator,
                        best.size_bytes,
                        best.modified_at_epoch_sec,
                        best.etag.as_deref(),
                        included,
                    )
                } else {
                    SnapshotMatch::NeedsWrite
                };
                match matched {
                    SnapshotMatch::Duplicate => {}
                    SnapshotMatch::Unchanged => {
                        self.totals_unchanged += 1;
                        self.videos_found += 1;
                    }
                    SnapshotMatch::NeedsWrite => {
                        self.pending_files.push(best);
                        if self.pending_since.is_none() {
                            self.pending_since = Some(Instant::now());
                        }
                        self.videos_found += 1;
                    }
                }
            }
        }
        if self.pending_files.len() >= self.options.batch_max_files {
            match self.flush_files().await? {
                Control::Continue => {}
                other => return Ok(other),
            }
        }
        if !state.seen_dirs.is_empty() {
            self.listed_children
                .insert(folder.clone(), std::mem::take(&mut state.seen_dirs));
        }
        self.listed_folders.insert(folder.clone());
        if !state.attachments.is_empty() {
            let db = Arc::clone(&self.db);
            let source_id = self.source_id;
            let folder_for_write = folder.clone();
            let attachments = std::mem::take(&mut state.attachments);
            let write = tokio::task::spawn_blocking(move || {
                db.replace_folder_attachments(source_id, &folder_for_write, &attachments)
            })
            .await
            .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
            match write {
                Ok(changed) => {
                    if changed {
                        self.attachments_changed = true;
                    } else {
                        self.unchanged_attachment_folders += 1;
                    }
                }
                Err(StorageError::NotFound { .. }) => {
                    return Ok(Control::SourceRemoved);
                }
                Err(err) => return Err(ScanError::Storage(err.to_string())),
            }
            self.scanned_folders.push(folder.clone());
        }
        self.folders_scanned += 1;
        if self.folder_events.is_some() {
            if self.pending_files.is_empty() {
                if let Some(callback) = self.folder_events.as_ref() {
                    if let Ok(mut callback) = callback.lock() {
                        (*callback)(folder);
                    }
                }
            } else {
                self.pending_folder_events.push(folder);
            }
        }
        self.emit(ScanStage::Scanning, false);
        Ok(Control::Continue)
    }

    async fn handle_failed(
        &mut self,
        folder: String,
        error: ProtocolError,
    ) -> Result<Control, ScanError> {
        self.remove_active(&folder);
        self.active_states.remove(&folder);
        if is_unauthorized(&error) {
            return Ok(Control::StopFailed(ScanFailureInfo {
                kind: ScanFailureKind::Unauthorized,
                message: "authentication failed".to_string(),
            }));
        }
        if folder == self.initial_folder && self.initial_pending {
            self.initial_pending = false;
            return self.handle_initial_failure(error).await;
        }
        if is_not_found(&error) {
            self.saw_not_found = true;
            self.confirmed_deleted = true;
            self.folders_scanned += 1;
            self.consecutive_network_failures = 0;
            self.emit(ScanStage::Scanning, false);
            return Ok(Control::Continue);
        }
        let reason = sanitize_error(&error);
        self.unreadable.push(UnreadableFolder {
            path: folder,
            reason,
        });
        if error.is_transient() {
            self.consecutive_network_failures += 1;
            if self.consecutive_network_failures >= 3 {
                return Ok(Control::StopOffline(
                    "three consecutive folders failed because of network errors".to_string(),
                ));
            }
        } else {
            self.consecutive_network_failures = 0;
        }
        self.emit(ScanStage::Scanning, false);
        Ok(Control::Continue)
    }

    async fn handle_initial_failure(&mut self, error: ProtocolError) -> Result<Control, ScanError> {
        if is_unauthorized(&error) {
            return Ok(Control::StopFailed(ScanFailureInfo {
                kind: ScanFailureKind::Unauthorized,
                message: "authentication failed".to_string(),
            }));
        }
        if is_not_found(&error) {
            if self.scope.is_empty() {
                return Ok(Control::StopOffline(
                    "source root is not available".to_string(),
                ));
            }
            self.saw_not_found = true;
            self.confirmed_deleted_scope = true;
            self.confirmed_deleted = true;
            return Ok(Control::FinishDeletedScope);
        }
        if matches!(error, ProtocolError::PermissionDenied(_)) {
            if self.scope.is_empty() {
                return Ok(Control::StopFailed(ScanFailureInfo {
                    kind: ScanFailureKind::Other,
                    message: "permission denied at the source root".to_string(),
                }));
            }
            let reason = sanitize_error(&error);
            self.unreadable.push(UnreadableFolder {
                path: self.scope.clone(),
                reason,
            });
            self.emit(ScanStage::Scanning, false);
            return Ok(Control::Continue);
        }
        if error.is_transient() {
            return Ok(Control::StopOffline(
                "source root could not be reached".to_string(),
            ));
        }
        Ok(Control::StopFailed(ScanFailureInfo {
            kind: ScanFailureKind::Other,
            message: sanitize_error(&error),
        }))
    }

    async fn check_root_non_empty(&self) -> RootCheck {
        let max_attempts = self.options.max_retries.saturating_add(1).max(1);
        let mut attempt = 0_u32;
        loop {
            if self.job_token.is_cancelled() {
                return RootCheck::Cancelled;
            }
            let list = tokio::select! {
                _ = self.job_token.cancelled() => return RootCheck::Cancelled,
                result = self.fs.list("") => result,
            };
            let error = match list {
                Ok(mut entries) => {
                    let mut saw_entry = false;
                    let failure = loop {
                        let next = tokio::select! {
                            _ = self.job_token.cancelled() => return RootCheck::Cancelled,
                            next = entries.next_batch() => next,
                        };
                        match next {
                            Some(Ok(batch)) => {
                                if !batch.is_empty() {
                                    saw_entry = true;
                                }
                            }
                            Some(Err(err)) => break err,
                            None => {
                                return if saw_entry {
                                    RootCheck::Ok
                                } else {
                                    RootCheck::Empty
                                };
                            }
                        }
                    };
                    failure
                }
                Err(err) => err,
            };
            if is_unauthorized(&error) {
                return RootCheck::Auth;
            }
            if !error.is_transient() || attempt + 1 >= max_attempts {
                return RootCheck::Error;
            }
            let multiplier = 1_u32 << attempt.min(8);
            let delay = self
                .options
                .retry_base_delay
                .saturating_mul(multiplier)
                .min(self.options.retry_max_delay);
            attempt += 1;
            if !delay.is_zero() {
                tokio::select! {
                    _ = self.job_token.cancelled() => return RootCheck::Cancelled,
                    _ = tokio::time::sleep(delay) => {}
                }
            }
        }
    }

    fn remove_active(&mut self, folder: &str) {
        self.active_handles.remove(folder);
        if let Some(index) = self.active_folders.iter().position(|f| f == folder) {
            self.active_folders.remove(index);
        }
    }

    async fn source_is_removed(&self) -> bool {
        let db = Arc::clone(&self.db);
        let source_id = self.source_id;
        matches!(
            tokio::task::spawn_blocking(move || db.get_source(source_id)).await,
            Ok(Ok(None))
        )
    }

    async fn ensure_scan(&mut self) -> Result<Option<u64>, ScanError> {
        if let Some(id) = self.scan_id {
            return Ok(Some(id));
        }
        let db = Arc::clone(&self.db);
        let source_id = self.source_id;
        let scope = self.scope.clone();
        let result = tokio::task::spawn_blocking(move || db.begin_scan_in_scope(source_id, &scope))
            .await
            .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
        match result {
            Ok(session) => {
                self.scan_id = Some(session.id);
                Ok(Some(session.id))
            }
            Err(StorageError::NotFound { .. }) => Ok(None),
            Err(err) => Err(ScanError::Storage(err.to_string())),
        }
    }

    async fn ensure_scan_for_stop(&mut self) -> Option<u64> {
        match self.ensure_scan().await {
            Ok(id) => id,
            Err(_) => self.scan_id,
        }
    }

    async fn process_late_suppressed(&mut self) -> Result<Control, ScanError> {
        let suppressed = std::mem::take(&mut self.late_suppressed);
        if suppressed.is_empty() {
            return Ok(Control::Continue);
        }
        let Some(scan_id) = self.ensure_scan().await? else {
            return Ok(Control::SourceRemoved);
        };
        for locator in suppressed {
            let db = Arc::clone(&self.db);
            let result =
                tokio::task::spawn_blocking(move || db.discard_scanned_file(scan_id, &locator))
                    .await
                    .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
            match result {
                Ok(DiscardResult::RemovedNew) => {
                    self.totals_new = self.totals_new.saturating_sub(1);
                    self.videos_found = self.videos_found.saturating_sub(1);
                    self.skipped += 1;
                }
                Ok(DiscardResult::MarkedUnseen) => {
                    if self.totals_unchanged > 0 {
                        self.totals_unchanged -= 1;
                    } else if self.totals_changed > 0 {
                        self.totals_changed -= 1;
                    }
                    self.videos_found = self.videos_found.saturating_sub(1);
                    self.skipped += 1;
                }
                Ok(DiscardResult::NotScanned) => {}
                Err(err @ (StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                    if self.source_is_removed().await {
                        return Ok(Control::SourceRemoved);
                    }
                    return Err(ScanError::Storage(err.to_string()));
                }
                Err(err) => return Err(ScanError::Storage(err.to_string())),
            }
        }
        Ok(Control::Continue)
    }

    fn old_folder_absent_without_stat(&self, old_folder: &str) -> bool {
        if self.listed_folders.contains(old_folder) {
            return true;
        }
        if old_folder.is_empty() {
            return false;
        }
        let mut parent = parent_of_folder(old_folder);
        loop {
            if self.listed_folders.contains(parent) {
                let Some(child) = immediate_child_path(parent, old_folder) else {
                    return false;
                };
                return self
                    .listed_children
                    .get(parent)
                    .is_none_or(|children| !children.contains(child));
            }
            if parent.is_empty() {
                return false;
            }
            parent = parent_of_folder(parent);
        }
    }

    async fn finish_completed(&mut self) -> Result<Control, ScanError> {
        match self.flush_files().await? {
            Control::Continue => {}
            other => return Ok(other),
        }
        match self.process_late_suppressed().await? {
            Control::Continue => {}
            other => return Ok(other),
        }
        if self.cancel.is_cancelled() {
            return Ok(Control::UserCancelled);
        }
        let (unseen_all_ids, unseen_present_ids) = if self.use_snapshot {
            self.existing.collect_unseen()
        } else {
            (Vec::new(), Vec::new())
        };
        if self.scan_id.is_none() {
            let db = Arc::clone(&self.db);
            let source_id = self.source_id;
            let scope = self.scope.clone();
            let info = tokio::task::spawn_blocking(move || db.scan_guard_info(source_id, &scope))
                .await
                .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
            let info = match info {
                Ok(Some(info)) => info,
                Ok(None) => return Ok(Control::SourceRemoved),
                Err(err) => return Err(ScanError::Storage(err.to_string())),
            };
            let no_missing_or_unseen = if self.use_snapshot {
                unseen_present_ids.is_empty() && (self.totals_unchanged > 0 || !info.has_files_in_scope)
            } else {
                !info.has_files_in_scope
            };
            let noop = self.source_was_ready
                && !self.attachments_changed
                && info.source_ready
                && no_missing_or_unseen
                && info.attachment_folders == self.unchanged_attachment_folders
                && !info.has_in_progress_scan
                && self.unreadable.is_empty()
                && !self.saw_not_found
                && !self.confirmed_deleted;
            if noop {
                let db = Arc::clone(&self.db);
                let source_id = self.source_id;
                let _ =
                    tokio::task::spawn_blocking(move || db.touch_source_scan_time(source_id)).await;
                return Ok(Control::Continue);
            }
            if self.ensure_scan().await?.is_none() {
                return Ok(Control::SourceRemoved);
            }
        }
        let scan_id = self.scan_id.expect("scan session started");
        let candidates = if self.totals_new == 0 || (self.use_snapshot && unseen_all_ids.is_empty()) {
            Vec::new()
        } else {
            let db = Arc::clone(&self.db);
            let use_snapshot = self.use_snapshot;
            let candidates = tokio::task::spawn_blocking(move || {
                if use_snapshot {
                    db.find_move_candidates_for_unseen(scan_id, &unseen_all_ids)
                } else {
                    db.find_move_candidates(scan_id)
                }
            })
            .await
            .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
            match candidates {
                Ok(list) => list,
                Err(err @ (StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                    if self.source_is_removed().await {
                        return Ok(Control::SourceRemoved);
                    }
                    return Err(ScanError::Storage(err.to_string()));
                }
                Err(err) => return Err(ScanError::Storage(err.to_string())),
            }
        };
        let mut confirmed: Vec<ConfirmedMove> = Vec::new();
        let mut requests: BTreeMap<String, Vec<velox_model::library::MoveCandidate>> =
            BTreeMap::new();
        for candidate in candidates {
            let old_folder = folder_of_locator(&candidate.old_locator);
            if self.old_folder_absent_without_stat(old_folder) {
                confirmed.push(ConfirmedMove {
                    old_file_id: candidate.old_file_id,
                    new_file_id: candidate.new_file_id,
                });
            } else {
                requests
                    .entry(old_folder.to_string())
                    .or_default()
                    .push(candidate);
            }
        }
        let mut pending_file_checks = Vec::new();
        for (folder, group) in requests {
            let stat = tokio::select! {
                _ = self.cancel.cancelled() => return Ok(Control::UserCancelled),
                result = self.fs.stat(&folder) => result,
            };
            match stat {
                Ok(_) => pending_file_checks.extend(group),
                Err(error) if is_not_found(&error) => {
                    for candidate in group {
                        confirmed.push(ConfirmedMove {
                            old_file_id: candidate.old_file_id,
                            new_file_id: candidate.new_file_id,
                        });
                    }
                }
                Err(error) if is_unauthorized(&error) => {
                    return Ok(Control::StopFailed(ScanFailureInfo {
                        kind: ScanFailureKind::Unauthorized,
                        message: "authentication failed".to_string(),
                    }));
                }
                Err(_) => {}
            }
        }
        if !pending_file_checks.is_empty() {
            let mut set: JoinSet<(velox_model::library::MoveCandidate, FileStatOutcome)> =
                JoinSet::new();
            let mut iter = pending_file_checks.into_iter();
            for _ in 0..4 {
                if let Some(candidate) = iter.next() {
                    spawn_stat_task(&mut set, &self.fs, &self.cancel, candidate);
                }
            }
            while let Some(joined) = set.join_next().await {
                let (candidate, outcome) =
                    joined.map_err(|err| ScanError::TaskFailed(err.to_string()))?;
                match outcome {
                    FileStatOutcome::NotFound => confirmed.push(ConfirmedMove {
                        old_file_id: candidate.old_file_id,
                        new_file_id: candidate.new_file_id,
                    }),
                    FileStatOutcome::Found | FileStatOutcome::Error => {}
                    FileStatOutcome::Unauthorized => {
                        set.abort_all();
                        return Ok(Control::StopFailed(ScanFailureInfo {
                            kind: ScanFailureKind::Unauthorized,
                            message: "authentication failed".to_string(),
                        }));
                    }
                    FileStatOutcome::Cancelled => {
                        set.abort_all();
                        return Ok(Control::UserCancelled);
                    }
                }
                if let Some(candidate) = iter.next() {
                    spawn_stat_task(&mut set, &self.fs, &self.cancel, candidate);
                }
            }
        }
        if self.cancel.is_cancelled() {
            return Ok(Control::UserCancelled);
        }
        let allow_empty = self.confirmed_deleted;
        let unreadable: Vec<String> = self
            .unreadable
            .iter()
            .map(|item| item.path.clone())
            .collect();
        let scanned_folders = self.scanned_folders.clone();
        let use_snapshot = self.use_snapshot;
        let total_seen = self.totals_new + self.totals_changed + self.totals_unchanged;
        let db = Arc::clone(&self.db);
        let finish = tokio::task::spawn_blocking(move || {
            let options = FinishScanOptions {
                allow_empty,
                unreadable_folders: unreadable,
                moves: confirmed,
                scanned_folders: Some(scanned_folders),
            };
            if use_snapshot {
                db.finish_scan_with_unseen(scan_id, &options, &unseen_present_ids, total_seen)
            } else {
                db.finish_scan_with_options(scan_id, &options)
            }
        })
        .await
        .map_err(|err| ScanError::TaskFailed(err.to_string()))?;
        match finish {
            Ok(finish) => {
                self.files_moved = finish.files_moved;
                self.files_marked_missing = finish.files_marked_missing;
                self.empty_scan_skipped = finish.empty_scan_skipped;
                Ok(Control::Continue)
            }
            Err(err @ (StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                if self.source_is_removed().await {
                    return Ok(Control::SourceRemoved);
                }
                Err(ScanError::Storage(err.to_string()))
            }
            Err(err) => Err(ScanError::Storage(err.to_string())),
        }
    }

    async fn stop_cancel(&mut self) {
        let Some(scan_id) = self.ensure_scan_for_stop().await else {
            return;
        };
        let db = Arc::clone(&self.db);
        let _ = tokio::task::spawn_blocking(move || db.cancel_scan(scan_id)).await;
    }

    async fn abort_scan(&mut self) -> bool {
        let Some(scan_id) = self.ensure_scan_for_stop().await else {
            return self.source_is_removed().await;
        };
        let db = Arc::clone(&self.db);
        match tokio::task::spawn_blocking(move || db.abort_scan(scan_id)).await {
            Ok(Ok(_)) => false,
            Ok(Err(StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                self.source_is_removed().await
            }
            _ => false,
        }
    }

    async fn fail_scan(&mut self, message: &str) -> bool {
        let Some(scan_id) = self.ensure_scan_for_stop().await else {
            return self.source_is_removed().await;
        };
        let db = Arc::clone(&self.db);
        let message = message.to_string();
        match tokio::task::spawn_blocking(move || db.fail_scan(scan_id, &message)).await {
            Ok(Ok(_)) => false,
            Ok(Err(StorageError::InvalidState(_) | StorageError::NotFound { .. })) => {
                self.source_is_removed().await
            }
            _ => false,
        }
    }

    fn build_report(
        &mut self,
        outcome: ScanOutcome,
        failure: Option<ScanFailureInfo>,
        stage: ScanStage,
    ) -> ScanReport {
        let files_new = self.totals_new.saturating_sub(self.files_moved);
        let files_scanned =
            files_new + self.totals_changed + self.totals_unchanged + self.files_moved;
        let progress = ScanProgress {
            stage,
            folders_scanned: self.folders_scanned,
            folders_pending: 0,
            video_files_found: self.videos_found,
            files_new,
            files_changed: self.totals_changed,
            current_folder: None,
        };
        self.emitter.finish(progress);
        ScanReport {
            elapsed: self.started.elapsed(),
            folders_scanned: self.folders_scanned,
            files_scanned,
            files_new,
            files_changed: self.totals_changed,
            files_unchanged: self.totals_unchanged,
            files_moved: self.files_moved,
            files_marked_missing: self.files_marked_missing,
            unreadable_folders: std::mem::take(&mut self.unreadable),
            unsupported: std::mem::take(&mut self.unsupported),
            skipped: self.skipped,
            outcome,
            failure,
            empty_scan_skipped: self.empty_scan_skipped,
            attachments_changed: self.attachments_changed,
        }
    }
}

fn spawn_stat_task(
    set: &mut JoinSet<(velox_model::library::MoveCandidate, FileStatOutcome)>,
    fs: &Arc<dyn FileSystem>,
    cancel: &CancellationToken,
    candidate: velox_model::library::MoveCandidate,
) {
    let fs = Arc::clone(fs);
    let cancel = cancel.clone();
    set.spawn(async move {
        let result = tokio::select! {
            _ = cancel.cancelled() => return (candidate, FileStatOutcome::Cancelled),
            result = fs.stat(&candidate.old_locator) => result,
        };
        let outcome = match result {
            Ok(_) => FileStatOutcome::Found,
            Err(error) if is_not_found(&error) => FileStatOutcome::NotFound,
            Err(error) if is_unauthorized(&error) => FileStatOutcome::Unauthorized,
            Err(_) => FileStatOutcome::Error,
        };
        (candidate, outcome)
    });
}

fn strip_aria2(path: &str) -> String {
    if path.len() >= 6 {
        let suffix = &path[path.len() - 6..];
        if suffix.eq_ignore_ascii_case(".aria2") {
            return path[..path.len() - 6].to_string();
        }
    }
    path.to_string()
}
