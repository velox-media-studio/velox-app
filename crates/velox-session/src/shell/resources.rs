//! Shell-owned resources: resolved media, proxy registrations, descriptors,
//! subtitle cache protection, and temporary subtitle inputs.

use super::descriptors::Descriptors;
use crate::core::types::{
    DescriptorId, FileId, MediaId, RegistrationId, SubtitleFile, SubtitleSourceId,
};
use crate::core::{Health, Resource, ScannedSubtitle};
use crate::progress::ProgressStore;
use crate::session::{ResolvedMedia, SessionError, SubtitleLocation};
use crate::subtitles::ReadPace;
use crate::subtitles::{
    prepare_local_subtitle_protected, prepare_subtitle_bytes_with_hint_protected,
    scan_companion_subtitles_unless, write_subtitle_pair_protected, MAX_BITMAP_SUBTITLE_BYTES,
    MAX_TEXT_SUBTITLE_BYTES,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use velox_protocol::{LocalRangeProxy, MediaSource};

pub(crate) struct Registration {
    pub token: String,
    pub cancel: CancellationToken,
}

pub(crate) enum StoredSubtitleSource {
    LocalPath(PathBuf),
    #[cfg(unix)]
    Fd {
        file: std::fs::File,
        filename: Option<String>,
    },
    #[cfg(not(unix))]
    Fd {
        fd: i32,
        filename: Option<String>,
    },
    Source {
        source: Arc<dyn MediaSource>,
        filename: String,
    },
}

impl StoredSubtitleSource {
    pub fn from_location(location: SubtitleLocation) -> Result<Self, SessionError> {
        match location {
            SubtitleLocation::LocalPath(path) => Ok(Self::LocalPath(path)),
            SubtitleLocation::Fd { fd, filename } => {
                #[cfg(unix)]
                {
                    Ok(Self::Fd {
                        file: std::fs::File::from(super::descriptors::adopt(fd)?),
                        filename,
                    })
                }
                #[cfg(not(unix))]
                {
                    let _ = (fd, filename);
                    Err(SessionError::Unsupported {
                        feature: "subtitle descriptors".into(),
                    })
                }
            }
            SubtitleLocation::Source { source, filename } => Ok(Self::Source { source, filename }),
        }
    }
}

struct SubtitleCache {
    active: HashMap<FileId, Vec<PathBuf>>,
    next: u64,
}

impl SubtitleCache {
    fn new() -> Self {
        Self {
            active: HashMap::new(),
            next: 0,
        }
    }

    fn next_id(&mut self) -> FileId {
        self.next += 1;
        FileId(self.next)
    }

    fn protected(&self) -> Vec<PathBuf> {
        self.active.values().flatten().cloned().collect()
    }

    fn paths_for(path: &Path) -> Vec<PathBuf> {
        let is_bitmap = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("idx") || ext.eq_ignore_ascii_case("sub"));
        if is_bitmap {
            let ext = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                .unwrap_or_default();
            let sibling_ext = if ext == "idx" { "sub" } else { "idx" };
            let sibling = path.with_extension(sibling_ext);
            if sibling.exists() {
                return vec![path.to_path_buf(), sibling];
            }
        }
        vec![path.to_path_buf()]
    }

    fn register(&mut self, path: PathBuf) -> FileId {
        let id = self.next_id();
        self.active.insert(id, Self::paths_for(&path));
        id
    }
}

pub(crate) struct Resources {
    pub media: Mutex<HashMap<MediaId, Arc<ResolvedMedia>>>,
    pub registrations: Mutex<HashMap<RegistrationId, Registration>>,
    pub descriptors: Mutex<Descriptors>,
    subtitles: Mutex<SubtitleCache>,
    /// Descriptors of added audio files.
    #[cfg(unix)]
    audio_files:
        std::sync::Mutex<std::collections::HashMap<SubtitleSourceId, std::os::fd::OwnedFd>>,
    pub subtitle_sources: Mutex<HashMap<SubtitleSourceId, StoredSubtitleSource>>,
    pub pending_health: Mutex<
        HashMap<
            RegistrationId,
            (
                tokio::sync::watch::Receiver<velox_protocol::SourceHealth>,
                CancellationToken,
            ),
        >,
    >,
    pub proxy: Mutex<Option<Arc<LocalRangeProxy>>>,
    pub http: Mutex<Option<Arc<velox_protocol::HttpClient>>>,
    next_media: AtomicU64,
    next_registration: AtomicU64,
    next_subtitle_source: AtomicU64,
}

impl Resources {
    pub fn new() -> Self {
        Self {
            media: Mutex::new(HashMap::new()),
            registrations: Mutex::new(HashMap::new()),
            descriptors: Mutex::new(Descriptors::default()),
            subtitles: Mutex::new(SubtitleCache::new()),
            #[cfg(unix)]
            audio_files: Default::default(),
            subtitle_sources: Mutex::new(HashMap::new()),
            pending_health: Mutex::new(HashMap::new()),
            proxy: Mutex::new(None),
            http: Mutex::new(None),
            next_media: AtomicU64::new(0),
            next_registration: AtomicU64::new(0),
            next_subtitle_source: AtomicU64::new(0),
        }
    }

    pub fn next_media_id(&self) -> MediaId {
        MediaId(self.next_media.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn next_registration_id(&self) -> RegistrationId {
        RegistrationId(self.next_registration.fetch_add(1, Ordering::Relaxed) + 1)
    }

    /// Holds the descriptor an added audio file is read from.
    #[cfg(unix)]
    pub fn keep_audio_file(&self, id: SubtitleSourceId, file: std::os::fd::OwnedFd) {
        self.audio_files
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, file);
    }

    pub fn next_subtitle_source_id(&self) -> SubtitleSourceId {
        SubtitleSourceId(self.next_subtitle_source.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn media(&self, id: MediaId) -> Option<Arc<ResolvedMedia>> {
        self.media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&id)
            .cloned()
    }

    pub fn insert_media(&self, id: MediaId, media: Arc<ResolvedMedia>) {
        self.media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, media);
    }

    pub fn release_media(&self, id: MediaId) {
        let media = self
            .media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id);
        drop(media);
    }

    pub fn registration_token(&self, id: RegistrationId) -> Option<String> {
        self.registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&id)
            .map(|registration| registration.token.clone())
    }

    pub fn insert_registration(&self, id: RegistrationId, registration: Registration) {
        self.registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, registration);
    }

    pub fn release_registration(&self, id: RegistrationId) -> Option<Registration> {
        self.registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id)
    }

    pub fn release_descriptor(&self, id: DescriptorId) -> bool {
        self.descriptors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .release(id)
    }

    pub fn duplicate_descriptor(
        &self,
        media: &ResolvedMedia,
    ) -> Result<(DescriptorId, String), String> {
        self.descriptors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .duplicate(media)
    }

    pub fn descriptor_for_url(&self, url: &str) -> Option<DescriptorId> {
        let descriptors = self
            .descriptors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        url.strip_prefix("fd://")
            .and_then(|rest| rest.parse::<i32>().ok())
            .and_then(|raw| descriptors.id_for_raw(raw))
    }

    pub fn pass_to_player(&self, descriptor: DescriptorId) {
        self.descriptors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pass_to_player(descriptor);
    }

    pub fn release_subtitle(&self, id: FileId) {
        self.subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .active
            .remove(&id);
    }

    pub fn prepare_local_subtitle(
        &self,
        path: &Path,
        cache_dir: &Path,
        cache_limit: u64,
    ) -> Result<SubtitleFile, SessionError> {
        let mut cache = self
            .subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let protected = cache.protected();
        let mpv_path = prepare_local_subtitle_protected(path, cache_dir, cache_limit, &protected)?;
        let id = cache.register(mpv_path.clone());
        Ok(SubtitleFile {
            file: id,
            path: mpv_path.to_string_lossy().into_owned(),
            bytes: std::fs::metadata(&mpv_path).map(|m| m.len()).unwrap_or(0),
        })
    }

    pub fn prepare_subtitle_bytes(
        &self,
        bytes: &[u8],
        ext: &str,
        filename_hint: Option<&str>,
        cache_dir: &Path,
        cache_limit: u64,
    ) -> Result<SubtitleFile, SessionError> {
        let mut cache = self
            .subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let protected = cache.protected();
        let mpv_path = prepare_subtitle_bytes_with_hint_protected(
            bytes,
            ext,
            filename_hint,
            cache_dir,
            cache_limit,
            &protected,
        )?;
        let id = cache.register(mpv_path.clone());
        Ok(SubtitleFile {
            file: id,
            path: mpv_path.to_string_lossy().into_owned(),
            bytes: std::fs::metadata(&mpv_path)
                .map(|m| m.len())
                .unwrap_or(bytes.len() as u64),
        })
    }

    pub fn prepare_subtitle_pair(
        &self,
        idx_bytes: &[u8],
        sub_bytes: &[u8],
        cache_dir: &Path,
        cache_limit: u64,
    ) -> Result<SubtitleFile, SessionError> {
        let mut cache = self
            .subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let protected = cache.protected();
        let idx_path = write_subtitle_pair_protected(
            cache_dir,
            idx_bytes,
            sub_bytes,
            cache_limit,
            &protected,
        )?;
        let id = cache.next_id();
        let sub_path = idx_path.with_extension("sub");
        cache
            .active
            .insert(id, vec![idx_path.clone(), sub_path.clone()]);
        let bytes = idx_bytes.len() as u64 + sub_bytes.len() as u64;
        Ok(SubtitleFile {
            file: id,
            path: idx_path.to_string_lossy().into_owned(),
            bytes,
        })
    }

    pub fn scan_local(
        &self,
        video: &Path,
        cache_dir: &Path,
        cache_limit: u64,
        stop: &dyn Fn() -> bool,
    ) -> JobScan {
        let Some(candidates) = scan_companion_subtitles_unless(video, usize::MAX, stop) else {
            return JobScan::Cancelled;
        };
        let mut cache = self
            .subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut prepared = Vec::new();
        let mut created = Vec::new();
        for candidate in candidates {
            if stop() {
                for id in created {
                    cache.active.remove(&id);
                }
                return JobScan::Cancelled;
            }
            let protected = cache.protected();
            match prepare_local_subtitle_protected(
                &candidate.path,
                cache_dir,
                cache_limit,
                &protected,
            ) {
                Ok(mpv_path) => {
                    let name = candidate
                        .path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let id = cache.register(mpv_path.clone());
                    created.push(id);
                    prepared.push(ScannedSubtitle {
                        file: SubtitleFile {
                            file: id,
                            path: mpv_path.to_string_lossy().into_owned(),
                            bytes: std::fs::metadata(&mpv_path).map(|m| m.len()).unwrap_or(0),
                        },
                        name,
                        tags: candidate.tags,
                    });
                }
                Err(error) => tracing::warn!(
                    category = ?error.open_error_category(),
                    "skipping companion subtitle"
                ),
            }
        }
        JobScan::Found(prepared)
    }

    pub fn close_leftover_descriptors(&self) {
        let mut descriptors = self
            .descriptors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        descriptors.close_unpassed();
    }

    pub fn clear(&self) {
        let media: Vec<_> = self
            .media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, media)| media)
            .collect();
        drop(media);
        let registrations: Vec<_> = self
            .registrations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, registration)| registration)
            .collect();
        for registration in registrations {
            registration.cancel.cancel();
        }
        let sources: Vec<_> = self
            .subtitle_sources
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .drain()
            .map(|(_, source)| source)
            .collect();
        drop(sources);
        self.subtitles
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .active
            .clear();
    }

    pub fn release(&self, resource: Resource) {
        match resource {
            Resource::Media(id) => self.release_media(id),
            Resource::Registration(id) => {
                let registration = self.release_registration(id);
                if let Some(registration) = registration {
                    registration.cancel.cancel();
                }
            }
            Resource::Descriptor(id) => {
                self.release_descriptor(id);
            }
            Resource::Subtitle(id) => self.release_subtitle(id),
            Resource::Audio(id) => {
                #[cfg(unix)]
                self.audio_files
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .remove(&id);
                #[cfg(not(unix))]
                let _ = id;
            }
        }
    }
}

pub(crate) enum JobScan {
    Found(Vec<ScannedSubtitle>),
    Cancelled,
}

pub(crate) fn map_health(health: &velox_protocol::SourceHealth) -> Health {
    match health {
        velox_protocol::SourceHealth::Healthy => Health::Healthy,
        velox_protocol::SourceHealth::Reconnecting { attempts, .. } => Health::Reconnecting {
            attempts: *attempts,
        },
        velox_protocol::SourceHealth::Failed { category, message } => Health::Failed {
            category: map_category(*category),
            message: message.clone(),
        },
    }
}

fn map_category(category: velox_protocol::ErrorCategory) -> velox_player::ConnectionLostKind {
    use velox_player::ConnectionLostKind;
    match category {
        velox_protocol::ErrorCategory::Io => ConnectionLostKind::Io,
        velox_protocol::ErrorCategory::Unauthorized => ConnectionLostKind::Unauthorized,
        velox_protocol::ErrorCategory::PermissionDenied => ConnectionLostKind::PermissionDenied,
        velox_protocol::ErrorCategory::NotFound => ConnectionLostKind::NotFound,
        velox_protocol::ErrorCategory::Unreachable => ConnectionLostKind::Unreachable,
        velox_protocol::ErrorCategory::Timeout => ConnectionLostKind::Timeout,
        velox_protocol::ErrorCategory::Interrupted => ConnectionLostKind::Interrupted,
        velox_protocol::ErrorCategory::SourceChanged => ConnectionLostKind::SourceChanged,
        velox_protocol::ErrorCategory::Unsupported => ConnectionLostKind::Unsupported,
        velox_protocol::ErrorCategory::InvalidResponse => ConnectionLostKind::InvalidResponse,
        velox_protocol::ErrorCategory::InvalidRange => ConnectionLostKind::InvalidRange,
        velox_protocol::ErrorCategory::Transient => ConnectionLostKind::Transient,
        velox_protocol::ErrorCategory::CertificateUntrusted => {
            ConnectionLostKind::CertificateUntrusted
        }
        velox_protocol::ErrorCategory::TooLarge => ConnectionLostKind::TooLarge,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn read_provider_bytes(
    provider: &Arc<dyn crate::subtitles::CompanionProvider>,
    path: &str,
    max_bytes: u64,
    timeout: std::time::Duration,
    cancel: &CancellationToken,
    runtime: &tokio::runtime::Handle,
    pace: ReadPace,
    report: &(dyn Fn(u64) + Send + Sync),
) -> Result<Vec<u8>, SessionError> {
    runtime.block_on(read_watched(
        provider, path, max_bytes, timeout, cancel, pace, report,
    ))
}

/// Reads a companion file, giving up when nothing arrives for `timeout`. Time
/// spent standing aside for playback does not count.
async fn read_watched(
    provider: &Arc<dyn crate::subtitles::CompanionProvider>,
    path: &str,
    max_bytes: u64,
    timeout: std::time::Duration,
    cancel: &CancellationToken,
    pace: ReadPace,
    report: &(dyn Fn(u64) + Send + Sync),
) -> Result<Vec<u8>, SessionError> {
    use velox_protocol::ProtocolError;
    let last_progress = Arc::new(Mutex::new(tokio::time::Instant::now()));
    let progress_last = Arc::clone(&last_progress);
    let read = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&read);
    let progress: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |bytes| {
        counted.store(bytes, Ordering::Relaxed);
        *progress_last
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = tokio::time::Instant::now();
    });
    let future = provider.read_file_paced(path, max_bytes, progress, pace.clone());
    tokio::pin!(future);
    let stall_timeout = if max_bytes > 20 * 1024 * 1024 {
        let sized = std::time::Duration::from_secs_f64(max_bytes as f64 / (1024.0 * 1024.0));
        timeout.max(sized)
    } else {
        timeout
    };
    let mut since_report = tokio::time::interval(std::time::Duration::from_millis(200));
    let mut stall = std::pin::pin!(tokio::time::sleep(stall_timeout));
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(SessionError::Cancelled),
            result = &mut future => return result,
            _ = since_report.tick() => {
                report(read.load(Ordering::Relaxed));
                if pace.is_held() {
                    *last_progress
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                        tokio::time::Instant::now();
                }
            }
            _ = &mut stall => {
                stall.as_mut().reset(tokio::time::Instant::now() + stall_timeout);
                // Standing aside for playback is not a stall.
                if pace.is_held() {
                    continue;
                }
                let elapsed = last_progress
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .elapsed();
                if elapsed >= stall_timeout {
                    return Err(SessionError::Protocol(ProtocolError::Timeout(stall_timeout)));
                }
            }
        }
    }
}

pub(crate) fn subtitle_read_limit(ext: &str) -> u64 {
    let lower = ext.trim_start_matches('.').to_ascii_lowercase();
    if matches!(lower.as_str(), "sup" | "idx") {
        MAX_BITMAP_SUBTITLE_BYTES
    } else {
        MAX_TEXT_SUBTITLE_BYTES
    }
}

pub(crate) fn read_source_all(
    source: Arc<dyn MediaSource>,
    limit: u64,
    cancel: &CancellationToken,
    runtime: &tokio::runtime::Handle,
) -> Result<Vec<u8>, SessionError> {
    runtime.block_on(async move {
        let read = async {
            let total = source.content_length();
            if total > limit {
                return Err(SessionError::SubtitleTooLarge { limit });
            }
            let mut bytes = Vec::with_capacity(total as usize);
            let mut offset = 0u64;
            while offset < total {
                let want = ((total - offset) as usize).min(256 * 1024);
                let chunk = source
                    .read_at(offset, want)
                    .await
                    .map_err(SessionError::Protocol)?;
                if chunk.is_empty() {
                    break;
                }
                offset = offset.saturating_add(chunk.len() as u64);
                if bytes.len() as u64 + chunk.len() as u64 > limit {
                    return Err(SessionError::SubtitleTooLarge { limit });
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(SessionError::Cancelled),
            result = read => result,
        }
    })
}

pub(crate) fn store_resume(
    store: &Arc<dyn ProgressStore>,
    resume: Option<u64>,
) -> Option<(u64, Option<u64>)> {
    let file_id = resume?;
    store.resume_details(file_id)
}

pub(crate) fn prepare_subtitle_from_source(
    resources: &Resources,
    source: StoredSubtitleSource,
    cache_dir: &Path,
    cache_limit: u64,
    cancel: &CancellationToken,
    runtime: &tokio::runtime::Handle,
) -> Result<SubtitleFile, SessionError> {
    match source {
        StoredSubtitleSource::LocalPath(path) => {
            resources.prepare_local_subtitle(&path, cache_dir, cache_limit)
        }
        #[cfg(unix)]
        StoredSubtitleSource::Fd { mut file, filename } => {
            use std::io::Read;
            let display = filename
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("subtitle.srt");
            let ext = Path::new(display)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_string())
                .unwrap_or_else(|| "srt".into());
            let limit = subtitle_read_limit(&ext);
            let mut bytes = Vec::new();
            file.by_ref()
                .take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| SessionError::Io(format!("read subtitle fd: {e}")))?;
            if bytes.len() as u64 > limit {
                return Err(SessionError::SubtitleTooLarge { limit });
            }
            resources.prepare_subtitle_bytes(&bytes, &ext, Some(display), cache_dir, cache_limit)
        }
        #[cfg(not(unix))]
        StoredSubtitleSource::Fd { .. } => Err(SessionError::Unsupported {
            feature: "subtitle descriptors".into(),
        }),
        StoredSubtitleSource::Source { source, filename } => {
            let ext = Path::new(&filename)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("srt")
                .to_string();
            let limit = subtitle_read_limit(&ext);
            let bytes = read_source_all(source, limit, cancel, runtime)?;
            resources.prepare_subtitle_bytes(&bytes, &ext, Some(&filename), cache_dir, cache_limit)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::subtitles::{CompanionEntry, CompanionProvider};
    use crate::BoxFuture;

    const TIMEOUT: Duration = Duration::from_secs(10);
    /// Several timeouts long, ending between two of the checks.
    const HELD: Duration = Duration::from_secs(35);

    /// Waits for playback, then sends its one piece after `delay`, or never.
    struct Slow {
        delay: Option<Duration>,
    }

    impl CompanionProvider for Slow {
        fn list_names<'a>(
            &'a self,
            _dir: &'a str,
        ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn read_file<'a>(
            &'a self,
            _path: &'a str,
            _max_bytes: u64,
        ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
            Box::pin(async { Err(SessionError::Cancelled) })
        }

        fn read_file_paced<'a>(
            &'a self,
            _path: &'a str,
            _max_bytes: u64,
            progress: Arc<dyn Fn(u64) + Send + Sync>,
            pace: ReadPace,
        ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
            Box::pin(async move {
                pace.wait().await;
                match self.delay {
                    Some(delay) => tokio::time::sleep(delay).await,
                    None => std::future::pending().await,
                }
                progress(1);
                Ok(vec![0])
            })
        }
    }

    /// Reads while playback holds the source for `HELD`, and returns how long
    /// after the release it ended.
    async fn read_after_a_hold(
        delay: Option<Duration>,
    ) -> (Result<Vec<u8>, SessionError>, Duration) {
        let provider: Arc<dyn CompanionProvider> = Arc::new(Slow { delay });
        let (held, watched) = tokio::sync::watch::channel(true);
        let start = tokio::time::Instant::now();
        let release = async {
            tokio::time::sleep(HELD).await;
            held.send(false).unwrap();
            std::future::pending::<()>().await
        };
        let cancel = CancellationToken::new();
        let read = read_watched(
            &provider,
            "a.srt",
            1024,
            TIMEOUT,
            &cancel,
            ReadPace::new(watched),
            &|_| {},
        );
        let result = tokio::select! {
            result = read => result,
            () = release => unreachable!(),
        };
        (result, start.elapsed().saturating_sub(HELD))
    }

    #[tokio::test(start_paused = true)]
    async fn standing_aside_for_playback_is_not_a_stall() {
        // The first piece is slow to come, and a check falls before it.
        let (result, _) = read_after_a_hold(Some(TIMEOUT * 8 / 10)).await;
        assert_eq!(result.unwrap(), [0]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_source_silent_after_the_hold_still_times_out() {
        let (result, after) = read_after_a_hold(None).await;
        assert!(matches!(
            result,
            Err(SessionError::Protocol(
                velox_protocol::ProtocolError::Timeout(_)
            ))
        ));
        assert!(after >= TIMEOUT / 2 && after <= TIMEOUT * 2, "{after:?}");
    }
}
