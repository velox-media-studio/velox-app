use super::support::*;
use super::*;

pub(super) struct TestResolver {
    pub(super) path: PathBuf,
    pub(super) filename: String,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) fail: Arc<AtomicBool>,
    pub(super) provider: Option<Arc<dyn CompanionProvider>>,
    pub(super) memory: Option<Arc<dyn crate::TrackMemory>>,
}

impl TestResolver {
    pub(super) fn local(path: PathBuf, filename: &str) -> Self {
        Self {
            path,
            filename: filename.to_string(),
            calls: Arc::new(AtomicUsize::new(0)),
            fail: Arc::new(AtomicBool::new(false)),
            provider: None,
            memory: None,
        }
    }
    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MediaResolver for TestResolver {
    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let calls = Arc::clone(&self.calls);
        let fail = Arc::clone(&self.fail);
        let path = self.path.clone();
        let filename = self.filename.clone();
        let provider = self.provider.clone();
        let memory = self.memory.clone();
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            if cancel.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            if fail.load(Ordering::SeqCst) {
                return Err(SessionError::Protocol(ProtocolError::Unauthorized));
            }
            let mut resolved = ResolvedMedia::new(MediaLocation::LocalPath(path), filename);
            resolved.subtitle_provider = provider;
            if let Some(memory) = memory {
                resolved = resolved.with_track_memory(memory);
            }
            Ok(resolved)
        })
    }
}

pub(super) struct GatedResolver {
    pub(super) path: PathBuf,
    pub(super) filename: String,
    pub(super) started: Arc<AtomicBool>,
    pub(super) release: Arc<tokio::sync::Notify>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) fail: Arc<AtomicBool>,
}

impl GatedResolver {
    pub(super) fn new(path: PathBuf, filename: &str) -> Self {
        Self {
            path,
            filename: filename.to_string(),
            started: Arc::new(AtomicBool::new(false)),
            release: Arc::new(tokio::sync::Notify::new()),
            cancelled: Arc::new(AtomicBool::new(false)),
            fail: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl MediaResolver for GatedResolver {
    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let filename = self.filename.clone();
        let started = Arc::clone(&self.started);
        let release = Arc::clone(&self.release);
        let cancelled = Arc::clone(&self.cancelled);
        let fail = Arc::clone(&self.fail);
        Box::pin(async move {
            struct DropMark(Arc<AtomicBool>);
            impl Drop for DropMark {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::SeqCst);
                }
            }
            let _mark = DropMark(cancelled);
            started.store(true, Ordering::SeqCst);
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(SessionError::Cancelled),
                _ = release.notified() => {
                    if fail.load(Ordering::SeqCst) {
                        Err(SessionError::Protocol(ProtocolError::Unauthorized))
                    } else {
                        Ok(ResolvedMedia::new(MediaLocation::LocalPath(path), filename))
                    }
                }
            }
        })
    }
}

pub(super) struct FailingThenOkResolver {
    pub(super) path: PathBuf,
    pub(super) fail: AtomicBool,
    pub(super) calls: Arc<AtomicUsize>,
}

impl MediaResolver for FailingThenOkResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let result = if self.fail.swap(false, Ordering::SeqCst) {
            Err(SessionError::Protocol(ProtocolError::NotFound("x".into())))
        } else {
            Ok(ResolvedMedia::new(
                MediaLocation::LocalPath(path),
                "retry.mkv",
            ))
        };
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { result })
    }
}

pub(super) fn spill_queue_item(
    dir: &TempDir,
    key: &str,
    file_id: u64,
) -> (QueueItem, Arc<TestResolver>) {
    let path = dir.path().join(format!("{key}.mkv"));
    let _ = fs::write(&path, b"video");
    let resolver = Arc::new(TestResolver::local(path, &format!("{key}.mkv")));
    (
        QueueItem {
            key: key.to_string(),
            title: format!("Title {key}"),
            subtitle: Some(format!("Sub {key}")),
            file_id: Some(file_id),
            resolver: resolver.clone(),
        },
        resolver,
    )
}

pub(super) fn finish_open(env: &TestEnv, key_ends_with: &str) {
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge
                .last_load()
                .get(1)
                .is_some_and(|url| url.ends_with(key_ends_with))
        }),
        "latest load did not reach {key_ends_with}: {:?}",
        env.bridge.last_load()
    );
    let entry = env.bridge.last_entry_id();
    let _ = env
        .session
        .on_event(PlayerEvent::StartFile { entry_id: entry });
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
    let _ = env.session.on_event(PlayerEvent::PlaybackRestart);
    env.session.test_wait_player_quiet();
}

pub(super) fn end_current(env: &TestEnv) {
    let entry = env.bridge.last_entry_id();
    let _ = env
        .session
        .on_event(PlayerEvent::StartFile { entry_id: entry });
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
    let _ = env.session.on_event(PlayerEvent::PlaybackRestart);
    record_property(&env.bridge, "time-pos", &PropertyValue::Double(1_000_000.0));
    record_property(&env.bridge, "eof-reached", &PropertyValue::Flag(true));
    env.session
        .on_property_changed("time-pos", PropertyValue::Double(1_000_000.0))
        .unwrap();
    env.session
        .on_property_changed("eof-reached", PropertyValue::Flag(true))
        .unwrap();
    env.session.test_wait_player_quiet();
    // Clear the keep-open end flag for the next file.
    record_property(&env.bridge, "eof-reached", &PropertyValue::Flag(false));
    env.session
        .on_property_changed("eof-reached", PropertyValue::Flag(false))
        .unwrap();
}

#[derive(Clone)]
pub(super) struct FakeProvider {
    pub(super) entries: Arc<Mutex<Vec<CompanionEntry>>>,
    pub(super) files: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    pub(super) delays_ms: Arc<Mutex<std::collections::HashMap<String, u64>>>,
    pub(super) reads: Arc<Mutex<Vec<String>>>,
    pub(super) limits: Arc<Mutex<Vec<(String, u64)>>>,
    pub(super) active: Arc<AtomicUsize>,
    pub(super) max_active: Arc<AtomicUsize>,
    pub(super) hang: Arc<AtomicBool>,
    pub(super) fail_paths: Arc<Mutex<Vec<String>>>,
    pub(super) dropped: Arc<AtomicUsize>,
    pub(super) list_delay_ms: Arc<AtomicU64>,
    pub(super) lists: Arc<AtomicUsize>,
    pub(super) chunked_delays: Arc<Mutex<std::collections::HashMap<String, (u64, u64)>>>,
}

impl FakeProvider {
    pub(super) fn new(entries: Vec<CompanionEntry>) -> Self {
        Self {
            entries: Arc::new(Mutex::new(entries)),
            files: Arc::new(Mutex::new(std::collections::HashMap::new())),
            delays_ms: Arc::new(Mutex::new(std::collections::HashMap::new())),
            reads: Arc::new(Mutex::new(Vec::new())),
            limits: Arc::new(Mutex::new(Vec::new())),
            active: Arc::new(AtomicUsize::new(0)),
            max_active: Arc::new(AtomicUsize::new(0)),
            hang: Arc::new(AtomicBool::new(false)),
            fail_paths: Arc::new(Mutex::new(Vec::new())),
            dropped: Arc::new(AtomicUsize::new(0)),
            list_delay_ms: Arc::new(AtomicU64::new(0)),
            lists: Arc::new(AtomicUsize::new(0)),
            chunked_delays: Arc::new(Mutex::new(std::collections::HashMap::new())),
        }
    }
    pub(super) fn with_list_delay(self, ms: u64) -> Self {
        self.list_delay_ms.store(ms, Ordering::SeqCst);
        self
    }
    pub(super) fn with_file(self, path: &str, bytes: &[u8]) -> Self {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_string(), bytes.to_vec());
        self
    }
    pub(super) fn with_delay(self, path: &str, ms: u64) -> Self {
        self.delays_ms.lock().unwrap().insert(path.to_string(), ms);
        self
    }
    pub(super) fn with_chunked_delay(self, path: &str, total_ms: u64, chunks: u64) -> Self {
        self.chunked_delays
            .lock()
            .unwrap()
            .insert(path.to_string(), (total_ms, chunks));
        self
    }
    pub(super) fn list_calls(&self) -> usize {
        self.lists.load(Ordering::SeqCst)
    }
    pub(super) fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }
}

impl CompanionProvider for FakeProvider {
    fn list_names<'a>(
        &'a self,
        dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
        let entries = self.entries.clone();
        let list_delay_ms = self.list_delay_ms.load(Ordering::SeqCst);
        let lists = self.lists.clone();
        lists.fetch_add(1, Ordering::SeqCst);
        let dir = dir.to_string();
        Box::pin(async move {
            if list_delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(list_delay_ms)).await;
            }
            let entries = entries.lock().unwrap().clone();
            let result = entries
                .into_iter()
                .filter(|entry| {
                    let (parent, _) = match entry.path.rsplit_once('/') {
                        Some((p, n)) => (p, n),
                        None => ("", entry.path.as_str()),
                    };
                    parent == dir
                })
                .collect();
            Ok(result)
        })
    }

    fn read_file_with_progress<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        let chunked = self.chunked_delays.lock().unwrap().get(path).copied();
        if let Some((total_ms, chunks)) = chunked {
            let files = self.files.clone();
            let reads = self.reads.clone();
            let limits = self.limits.clone();
            let path = path.to_string();
            return Box::pin(async move {
                reads.lock().unwrap().push(path.clone());
                limits.lock().unwrap().push((path.clone(), max_bytes));
                let bytes =
                    files.lock().unwrap().get(&path).cloned().ok_or_else(|| {
                        SessionError::Protocol(ProtocolError::NotFound("x".into()))
                    })?;
                let chunks = chunks.max(1);
                let per_chunk = total_ms / chunks;
                let per_progress = (bytes.len() as u64 / chunks).max(1);
                for index in 0..chunks {
                    tokio::time::sleep(Duration::from_millis(per_chunk)).await;
                    progress((index + 1) * per_progress);
                }
                if bytes.len() as u64 > max_bytes {
                    return Err(SessionError::Protocol(ProtocolError::TooLarge(
                        "too large".into(),
                    )));
                }
                Ok(bytes)
            });
        }
        self.read_file(path, max_bytes)
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        let files = self.files.clone();
        let delays = self.delays_ms.clone();
        let reads = self.reads.clone();
        let limits = self.limits.clone();
        let active = self.active.clone();
        let max_active = self.max_active.clone();
        let hang = self.hang.clone();
        let fail_paths = self.fail_paths.clone();
        let dropped = self.dropped.clone();
        let path = path.to_string();
        Box::pin(async move {
            struct Guard(Arc<AtomicUsize>, Arc<AtomicUsize>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::SeqCst);
                    self.1.fetch_add(1, Ordering::SeqCst);
                }
            }
            reads.lock().unwrap().push(path.clone());
            limits.lock().unwrap().push((path.clone(), max_bytes));
            let now = active.fetch_add(1, Ordering::SeqCst) + 1;
            max_active.fetch_max(now, Ordering::SeqCst);
            let _guard = Guard(active.clone(), dropped.clone());
            if fail_paths.lock().unwrap().iter().any(|p| p == &path) {
                return Err(SessionError::Protocol(ProtocolError::NotFound("x".into())));
            }
            if hang.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
            let delay = delays.lock().unwrap().get(&path).copied().unwrap_or(0);
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let bytes = files
                .lock()
                .unwrap()
                .get(&path)
                .cloned()
                .ok_or_else(|| SessionError::Protocol(ProtocolError::NotFound("x".into())))?;
            if bytes.len() as u64 > max_bytes {
                return Err(SessionError::Protocol(ProtocolError::TooLarge(
                    "too large".into(),
                )));
            }
            Ok(bytes)
        })
    }
}

pub(super) struct SwitchableSourceResolver {
    pub(super) source: Arc<FakeSource>,
    pub(super) filename: String,
    pub(super) calls: Arc<AtomicUsize>,
}

impl SwitchableSourceResolver {
    pub(super) fn new(source: Arc<FakeSource>, filename: &str) -> Self {
        Self {
            source,
            filename: filename.to_string(),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }
    pub(super) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl MediaResolver for SwitchableSourceResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let source: Arc<dyn MediaSource> = self.source.clone();
        let location = MediaLocation::Source {
            source,
            filename: self.filename.clone(),
        };
        Box::pin(async move { Ok(ResolvedMedia::new(location, self.filename.clone())) })
    }
}

#[derive(Default)]
pub(super) struct CapturingListener {
    pub(super) states: Mutex<Vec<PlayerState>>,
}

impl PlayerListener for CapturingListener {
    fn on_state_changed(&self, state: &PlayerState) {
        self.states.lock().unwrap().push(state.clone());
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

pub(super) fn provider_resolver(
    dir: &TempDir,
    filename: &str,
    provider: Arc<FakeProvider>,
) -> Arc<TestResolver> {
    let path = dir.path().join(filename);
    let _ = fs::write(&path, b"video");
    let provider: Arc<dyn CompanionProvider> = provider;
    Arc::new(TestResolver {
        path,
        filename: filename.to_string(),
        calls: Arc::new(AtomicUsize::new(0)),
        fail: Arc::new(AtomicBool::new(false)),
        provider: Some(provider),
        memory: None,
    })
}

pub(super) struct FuzzRng(pub(super) u64);

pub(super) fn queue_with_resolvers(
    entries: Vec<(&str, u64, Arc<dyn MediaResolver>)>,
) -> Vec<QueueItem> {
    entries
        .into_iter()
        .map(|(key, file_id, resolver)| QueueItem {
            key: key.to_string(),
            title: format!("Title {key}"),
            subtitle: None,
            file_id: Some(file_id),
            resolver,
        })
        .collect()
}

pub(super) fn local_item_resolver(dir: &TempDir, name: &str) -> Arc<TestResolver> {
    Arc::new(TestResolver::local(dir.path().join(name), name))
}

#[derive(Clone)]
pub(super) struct SourceProviderResolver {
    pub(super) source: Arc<FakeSource>,
    pub(super) filename: String,
    pub(super) provider: Arc<dyn CompanionProvider>,
}

impl MediaResolver for SourceProviderResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let source: Arc<dyn MediaSource> = self.source.clone();
        let location = MediaLocation::Source {
            source,
            filename: self.filename.clone(),
        };
        let mut resolved = ResolvedMedia::new(location, self.filename.clone());
        resolved.subtitle_provider = Some(self.provider.clone());
        Box::pin(async move { Ok(resolved) })
    }
}

#[cfg(unix)]
pub(super) struct OwnedFdResolver {
    pub(super) path: PathBuf,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) last_fd: Arc<std::sync::atomic::AtomicI32>,
}

#[cfg(unix)]
impl MediaResolver for OwnedFdResolver {
    fn resolve<'a>(
        &'a self,
        _cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let calls = Arc::clone(&self.calls);
        let last_fd = Arc::clone(&self.last_fd);
        Box::pin(async move {
            calls.fetch_add(1, Ordering::SeqCst);
            let file = File::open(&path).map_err(|error| SessionError::Io(error.to_string()))?;
            use std::os::unix::io::{AsRawFd, OwnedFd};
            let owned: OwnedFd = file.into();
            last_fd.store(owned.as_raw_fd(), Ordering::SeqCst);
            Ok(ResolvedMedia::new(
                MediaLocation::Fd {
                    fd: owned,
                    filename: None,
                },
                "fd-media.mkv",
            ))
        })
    }
}

#[cfg(unix)]
pub(super) struct GatedFdResolver {
    pub(super) path: PathBuf,
    pub(super) started: Arc<AtomicBool>,
    pub(super) release: Arc<tokio::sync::Notify>,
}

#[cfg(unix)]
impl MediaResolver for GatedFdResolver {
    fn resolve<'a>(
        &'a self,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<ResolvedMedia, SessionError>> {
        let path = self.path.clone();
        let started = Arc::clone(&self.started);
        let release = Arc::clone(&self.release);
        Box::pin(async move {
            let file = File::open(&path).map_err(|error| SessionError::Io(error.to_string()))?;
            use std::os::unix::io::OwnedFd;
            let owned: OwnedFd = file.into();
            started.store(true, Ordering::SeqCst);
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    drop(owned);
                    Err(SessionError::Cancelled)
                }
                _ = release.notified() => Ok(ResolvedMedia::new(
                    MediaLocation::Fd {
                        fd: owned,
                        filename: None,
                    },
                    "fd-media.mkv",
                )),
            }
        })
    }
}
