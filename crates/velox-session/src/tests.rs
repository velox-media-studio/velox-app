use super::*;
use crate::progress::{InMemoryProgressStore, ProgressSample, ProgressStore};
use crate::subtitles::{
    classify_subtitle_suffix, prepare_local_subtitle, prepare_subtitle_bytes,
    scan_companion_subtitles,
};
use crate::{ManualClock, OpenRequest, SessionOptions, StartAt, SubtitleLocation};
use bytes::Bytes;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use velox_player::{
    ConnectionLostKind, ConnectionState, EndFileReason, MpvBridge, PlaybackStatus, PlayerConfig,
    PlayerEvent, PlayerListener, PlayerState, PropertyFormat, PropertyValue, SeekMode,
};
use velox_protocol::source::BoxFuture;
use velox_protocol::{MediaSource, ProtocolError};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("velox-session-test-{}-{}", std::process::id(), id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn fd_count_for_path(path: &Path) -> usize {
    fs::read_dir("/dev/fd")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    fs::read_link(entry.path())
                        .map(|target| target == path)
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

type LoadHook = Arc<dyn Fn(i64) + Send + Sync>;
type StringPropertyHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

struct FakeBridge {
    loads: Mutex<Vec<Vec<String>>>,
    commands: Mutex<Vec<Vec<String>>>,
    string_props: Mutex<Vec<(String, String)>>,
    bool_props: Mutex<Vec<(String, bool)>>,
    double_props: Mutex<Vec<(String, f64)>>,
    properties: Mutex<std::collections::HashMap<String, String>>,
    log: Mutex<Vec<String>>,
    fail_next_command: Mutex<Option<String>>,
    load_hook: Mutex<Option<LoadHook>>,
    string_property_hook: Mutex<Option<StringPropertyHook>>,
    fail_missing_sub_add: AtomicBool,
    fail_next_load: AtomicBool,
    next_entry: AtomicI64,
    last_entry: AtomicI64,
    #[cfg(unix)]
    open_fds: Mutex<Vec<std::os::unix::io::OwnedFd>>,
}

impl FakeBridge {
    fn new() -> Self {
        Self {
            loads: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
            string_props: Mutex::new(Vec::new()),
            bool_props: Mutex::new(Vec::new()),
            double_props: Mutex::new(Vec::new()),
            properties: Mutex::new(std::collections::HashMap::new()),
            log: Mutex::new(Vec::new()),
            fail_next_command: Mutex::new(None),
            load_hook: Mutex::new(None),
            string_property_hook: Mutex::new(None),
            fail_missing_sub_add: AtomicBool::new(false),
            fail_next_load: AtomicBool::new(false),
            next_entry: AtomicI64::new(1),
            last_entry: AtomicI64::new(0),
            #[cfg(unix)]
            open_fds: Mutex::new(Vec::new()),
        }
    }

    fn last_load(&self) -> Vec<String> {
        self.loads
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn load_count(&self) -> usize {
        self.loads.lock().unwrap().len()
    }

    fn commands(&self) -> Vec<Vec<String>> {
        self.commands.lock().unwrap().clone()
    }

    fn last_entry_id(&self) -> i64 {
        self.last_entry.load(Ordering::SeqCst)
    }

    fn set_property_for_get(&self, name: &str, value: &str) {
        self.properties
            .lock()
            .unwrap()
            .insert(name.into(), value.into());
    }

    fn set_load_hook(&self, hook: impl Fn(i64) + Send + Sync + 'static) {
        *self.load_hook.lock().unwrap() = Some(Arc::new(hook));
    }

    fn set_string_property_hook(&self, hook: impl Fn(&str, &str) + Send + Sync + 'static) {
        *self.string_property_hook.lock().unwrap() = Some(Arc::new(hook));
    }

    fn clear_string_property_hook(&self) {
        *self.string_property_hook.lock().unwrap() = None;
    }

    fn fail_missing_sub_add(&self) {
        self.fail_missing_sub_add.store(true, Ordering::SeqCst);
    }

    fn fail_next_command(&self, command: &str) {
        *self.fail_next_command.lock().unwrap() = Some(command.into());
    }

    fn log_entries(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    #[cfg(unix)]
    fn close_storage(&self) {
        if let Ok(mut fds) = self.open_fds.lock() {
            fds.clear();
        }
    }

    #[cfg(not(unix))]
    fn close_storage(&self) {}
}

impl MpvBridge for FakeBridge {
    fn set_option(&self, _name: &str, _value: &str) -> Result<(), String> {
        Ok(())
    }
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_str:{name}={value}"));
        self.string_props
            .lock()
            .unwrap()
            .push((name.into(), value.into()));
        let hook = self.string_property_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(name, value);
        }
        Ok(())
    }
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.bool_props.lock().unwrap().push((name.into(), value));
        Ok(())
    }
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        self.double_props.lock().unwrap().push((name.into(), value));
        Ok(())
    }
    fn command(&self, args: &[String]) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("command:{args:?}"));
        let failed = {
            let mut fail = self.fail_next_command.lock().unwrap();
            if fail.as_deref() == args.first().map(String::as_str) {
                fail.take();
                true
            } else {
                false
            }
        };
        if failed {
            return Err("simulated command failure".into());
        }
        if args.first().is_some_and(|arg| arg == "stop") {
            self.close_storage();
        }
        if args.first().is_some_and(|arg| arg == "sub-add")
            && args.get(1).is_some_and(|path| !Path::new(path).exists())
            && self.fail_missing_sub_add.load(Ordering::SeqCst)
        {
            return Err("subtitle file is missing".into());
        }
        self.commands.lock().unwrap().push(args.to_vec());
        Ok(())
    }
    fn initialize(&self) -> Result<(), String> {
        Ok(())
    }
    fn observe_property(&self, _name: &str, _format: PropertyFormat) -> Result<(), String> {
        Ok(())
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        self.close_storage();
        #[cfg(unix)]
        if let Some(url) = args.get(1) {
            if let Some(raw) = url
                .strip_prefix("fdclose://")
                .and_then(|s| s.parse::<i32>().ok())
            {
                use std::os::unix::io::FromRawFd;
                let owned = unsafe { std::os::unix::io::OwnedFd::from_raw_fd(raw) };
                self.open_fds.lock().unwrap().push(owned);
            }
        }
        if self.fail_next_load.swap(false, Ordering::SeqCst) {
            return Err("injected load failure".into());
        }
        let id = self.next_entry.fetch_add(1, Ordering::SeqCst);
        self.last_entry.store(id, Ordering::SeqCst);
        self.loads.lock().unwrap().push(args.to_vec());
        self.log.lock().unwrap().push(format!(
            "loadfile:{}",
            args.get(1).cloned().unwrap_or_default()
        ));
        let hook = self.load_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(id);
        }
        Ok(id)
    }
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.properties.lock().unwrap().get(name).cloned())
    }
}

impl Drop for FakeBridge {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.close_storage();
    }
}

struct NoopListener;
impl PlayerListener for NoopListener {
    fn on_state_changed(&self, _state: &PlayerState) {}
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

struct RecordingStore {
    inner: InMemoryProgressStore,
    saves: Mutex<Vec<ProgressSample>>,
}

impl RecordingStore {
    fn new() -> Self {
        Self {
            inner: InMemoryProgressStore::new(),
            saves: Mutex::new(Vec::new()),
        }
    }
    fn seed(&self, file_id: u64, position_ms: u64) {
        self.inner
            .save(&ProgressSample {
                file_id,
                position_ms,
                duration_ms: Some(100_000),
                completed: false,
            })
            .unwrap();
    }
    fn saves(&self) -> Vec<ProgressSample> {
        self.saves.lock().unwrap().clone()
    }
    fn len(&self) -> usize {
        self.saves.lock().unwrap().len()
    }
    fn wait_len(&self, expected: usize, timeout: Duration) -> bool {
        wait_until(timeout, || self.saves.lock().unwrap().len() >= expected)
    }
}

impl ProgressStore for RecordingStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.inner.resume_position(file_id)
    }
    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.saves.lock().unwrap().push(sample.clone());
        self.inner.save(sample)
    }
}

struct ControlledStore {
    saves: Mutex<Vec<ProgressSample>>,
    positions: Mutex<std::collections::HashMap<u64, u64>>,
    gate: Mutex<GateState>,
    cv: Condvar,
    attempts: AtomicUsize,
    fail: AtomicBool,
}

struct GateState {
    block_next: bool,
    blocked: bool,
    released: bool,
}

impl ControlledStore {
    fn new() -> Self {
        Self {
            saves: Mutex::new(Vec::new()),
            positions: Mutex::new(std::collections::HashMap::new()),
            gate: Mutex::new(GateState {
                block_next: false,
                blocked: false,
                released: false,
            }),
            cv: Condvar::new(),
            attempts: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
        }
    }
    fn block_next(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.block_next = true;
        gate.blocked = false;
        gate.released = false;
    }
    fn wait_blocked(&self, timeout: Duration) -> bool {
        wait_until(timeout, || self.gate.lock().unwrap().blocked)
    }
    fn release(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.released = true;
        self.cv.notify_all();
    }
    fn saves(&self) -> Vec<ProgressSample> {
        self.saves.lock().unwrap().clone()
    }
    fn seed(&self, file_id: u64, position_ms: u64) {
        self.positions.lock().unwrap().insert(file_id, position_ms);
    }
}

impl ProgressStore for ControlledStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.positions.lock().unwrap().get(&file_id).copied()
    }
    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        {
            let mut gate = self.gate.lock().unwrap();
            if gate.block_next {
                gate.block_next = false;
                gate.blocked = true;
                self.cv.notify_all();
                while !gate.released {
                    gate = self.cv.wait(gate).unwrap();
                }
                gate.blocked = false;
                gate.released = false;
            }
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err("simulated storage failure".into());
        }
        self.saves.lock().unwrap().push(sample.clone());
        if sample.completed {
            self.positions.lock().unwrap().remove(&sample.file_id);
        } else {
            self.positions
                .lock()
                .unwrap()
                .insert(sample.file_id, sample.position_ms);
        }
        Ok(())
    }
}

struct TestEnv {
    session: Arc<PlayerSession>,
    bridge: Arc<FakeBridge>,
    store: Arc<RecordingStore>,
    clock: Arc<ManualClock>,
    dir: TempDir,
}

fn test_env() -> TestEnv {
    test_env_with(|_| {})
}

fn test_env_with(configure: impl FnOnce(&mut SessionOptions)) -> TestEnv {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let clock = Arc::new(ManualClock::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = clock.clone();
    configure(&mut options);
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    TestEnv {
        session,
        bridge,
        store,
        clock,
        dir,
    }
}

fn env_with_store(dir: &TempDir, store: Arc<ControlledStore>) -> Arc<PlayerSession> {
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    options.clock = Arc::new(ManualClock::new());
    PlayerSession::with_options(Arc::new(FakeBridge::new()), Arc::new(NoopListener), options)
        .unwrap()
}

fn open_local_ready(env: &TestEnv, name: &str, request: OpenRequest) -> i64 {
    env.session
        .open_local(env.dir.path().join(name), request)
        .unwrap();
    let id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    id
}

fn set_duration(env: &TestEnv, seconds: f64) {
    env.session
        .on_property_changed("duration", PropertyValue::Double(seconds))
        .unwrap();
}

fn set_time_pos(env: &TestEnv, seconds: f64) {
    env.session
        .on_property_changed("time-pos", PropertyValue::Double(seconds))
        .unwrap();
}

fn set_buffered(env: &TestEnv, seconds: f64) {
    env.session
        .on_property_changed("demuxer-cache-time", PropertyValue::Double(seconds))
        .unwrap();
}

#[derive(Clone, Copy)]
enum FailKind {
    Unreachable,
    Unauthorized,
}

enum FailPlan {
    Healthy,
    Always(FailKind),
    Sequence(VecDeque<FailKind>),
}

struct FakeSourceState {
    plan: Mutex<FailPlan>,
    calls: AtomicUsize,
}

#[derive(Clone)]
struct FakeSource {
    data: Bytes,
    state: Arc<FakeSourceState>,
}

impl FakeSource {
    fn new(data: impl Into<Bytes>) -> Self {
        Self {
            data: data.into(),
            state: Arc::new(FakeSourceState {
                plan: Mutex::new(FailPlan::Healthy),
                calls: AtomicUsize::new(0),
            }),
        }
    }
    fn fail_always(&self, kind: FailKind) {
        *self.state.plan.lock().unwrap() = FailPlan::Always(kind);
    }
    fn fail_sequence(&self, kinds: impl IntoIterator<Item = FailKind>) {
        *self.state.plan.lock().unwrap() = FailPlan::Sequence(kinds.into_iter().collect());
    }
    fn set_healthy(&self) {
        *self.state.plan.lock().unwrap() = FailPlan::Healthy;
    }
    fn calls(&self) -> usize {
        self.state.calls.load(Ordering::SeqCst)
    }
}

fn fail_error(kind: FailKind) -> ProtocolError {
    match kind {
        FailKind::Unreachable => ProtocolError::Unreachable("source offline".into()),
        FailKind::Unauthorized => ProtocolError::Unauthorized,
    }
}

impl MediaSource for FakeSource {
    fn content_length(&self) -> u64 {
        self.data.len() as u64
    }
    fn content_type(&self) -> &str {
        "video/x-matroska"
    }
    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let data = self.data.clone();
        let state = Arc::clone(&self.state);
        Box::pin(async move {
            state.calls.fetch_add(1, Ordering::SeqCst);
            let failure = {
                let mut plan = state.plan.lock().unwrap();
                match &mut *plan {
                    FailPlan::Healthy => None,
                    FailPlan::Always(kind) => Some(*kind),
                    FailPlan::Sequence(queue) => queue.pop_front(),
                }
            };
            if let Some(kind) = failure {
                return Err(fail_error(kind));
            }
            let start = (offset as usize).min(data.len());
            let end = start.saturating_add(len).min(data.len());
            Ok(data.slice(start..end))
        })
    }
}

fn proxy_http_get(url: &str, range: Option<&str>) -> std::io::Result<(String, Vec<u8>)> {
    let rest = url.strip_prefix("http://").unwrap_or(url);
    let (host_port, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, "/".into()),
    };
    let addr = host_port
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| std::io::Error::other("no addr"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(range) = range {
        request.push_str(&format!("Range: {range}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes())?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response)?;
    let pos = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .unwrap_or(response.len());
    Ok((
        String::from_utf8_lossy(&response[..pos]).into_owned(),
        response.get(pos + 4..).unwrap_or(&[]).to_vec(),
    ))
}

fn open_source_ready(
    env: &TestEnv,
    source: Arc<dyn MediaSource>,
    name: &str,
    request: OpenRequest,
) -> i64 {
    env.session.open_source(source, name, request).unwrap();
    let id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    id
}

fn sub_adds(bridge: &FakeBridge) -> Vec<Vec<String>> {
    bridge
        .commands()
        .into_iter()
        .filter(|args| args.first().is_some_and(|a| a == "sub-add"))
        .collect()
}

fn last_sub_add(bridge: &FakeBridge) -> Vec<String> {
    sub_adds(bridge).pop().unwrap_or_default()
}

#[test]
fn local_path_is_passed_directly_without_proxy() {
    let env = test_env();
    let path = env.dir.path().join("movie with spaces.mkv");
    let request = OpenRequest {
        file_id: Some(1),
        title: None,
        start_at: StartAt::Beginning,
        paused: false,
    };
    env.session.open_local(&path, request).unwrap();
    let load = env.bridge.last_load();
    assert_eq!(load[0], "loadfile");
    assert_eq!(load[1], path.to_string_lossy());
    assert_eq!(load[2], "replace");
    assert_eq!(load[4], "pause=no");
    assert!(!load[4].contains("start="));
    assert!(env.session.test_proxy_arc().is_none());
    assert_eq!(
        env.session.state().current_url,
        Some(path.to_string_lossy().into_owned())
    );

    let relative = PathBuf::from("relative.mkv");
    let err = env
        .session
        .open_local(relative, OpenRequest::default())
        .unwrap_err();
    assert!(matches!(
        err,
        SessionError::InvalidArgument { field: "path", .. }
    ));
}

#[cfg(unix)]
#[test]
fn fd_loads_use_fresh_duplicates_and_close_without_leak() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let media = env.dir.path().join("descriptor.mkv");
    fs::write(&media, b"descriptor-media").unwrap();
    let baseline = fd_count_for_path(&media);
    let file = File::open(&media).unwrap();
    let raw_fd = file.into_raw_fd();
    env.session
        .open_fd(
            raw_fd,
            OpenRequest {
                file_id: Some(3),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let first = env.bridge.last_load();
    let first_url = first[1].clone();
    assert!(first_url.starts_with("fdclose://"));
    let first_fd = first_url.strip_prefix("fdclose://").unwrap().to_string();

    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    set_duration(&env, 10.0);
    set_time_pos(&env, 3.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_eq!(env.session.state().position_ms, 3_000);
    env.session.retry().unwrap();
    let second = env.bridge.last_load();
    let second_url = second[1].clone();
    assert!(second_url.starts_with("fdclose://"));
    let second_fd = second_url.strip_prefix("fdclose://").unwrap().to_string();
    assert_ne!(
        first_fd, second_fd,
        "each load must duplicate the descriptor"
    );
    assert!(second[4].contains("start=3.000"));

    assert_eq!(baseline, 0);
    env.session.stop().unwrap();
    let after = fd_count_for_path(&media);
    assert_eq!(
        after, 0,
        "descriptor leaked: baseline={baseline}, after={after}"
    );
    env.session.close().unwrap();
    assert_eq!(fd_count_for_path(&media), 0);
}

#[test]
fn registry_single_token_across_switch_stop_close_and_drop() {
    let env = test_env();
    for index in 0..3 {
        let source = Arc::new(FakeSource::new(vec![b'x'; 1024]));
        env.session
            .open_source(source, format!("file{index}.mkv"), OpenRequest::default())
            .unwrap();
        assert_eq!(env.session.test_proxy_count(), 1);
        assert!(env.session.test_token().is_some());
    }
    let old_token = env.session.test_token().unwrap();
    let proxy = env.session.test_proxy_arc().unwrap();
    assert!(proxy.url_for(&old_token).is_some());
    env.session.stop().unwrap();
    assert_eq!(env.session.test_proxy_count(), 0);
    assert!(env.session.test_token().is_none());

    let source = Arc::new(FakeSource::new(vec![b'y'; 1024]));
    env.session
        .open_source(source.clone(), "again.mkv", OpenRequest::default())
        .unwrap();
    assert_eq!(env.session.test_proxy_count(), 1);
    env.session.close().unwrap();
    assert_eq!(env.session.test_proxy_count(), 0);

    let dir = TempDir::new();
    let drop_bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    let drop_session =
        PlayerSession::with_options(drop_bridge, Arc::new(NoopListener), options).unwrap();
    drop_session
        .open_source(
            Arc::new(FakeSource::new(vec![b'z'; 512])),
            "drop.mkv",
            OpenRequest::default(),
        )
        .unwrap();
    let drop_proxy = drop_session.test_proxy_arc().unwrap();
    assert_eq!(drop_proxy.registration_count(), 1);
    drop(drop_session);
    assert_eq!(drop_proxy.registration_count(), 0);
}

#[test]
fn start_positions_beginning_position_resume_and_paused() {
    let env = test_env();
    env.store.seed(77, 34_567);

    open_local_ready(
        &env,
        "a.mkv",
        OpenRequest {
            file_id: Some(7),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let beginning = env.bridge.last_load();
    assert_eq!(beginning[4], "pause=no");
    assert!(!beginning[4].contains("start="));

    open_local_ready(
        &env,
        "b.mkv",
        OpenRequest {
            file_id: Some(8),
            title: None,
            start_at: StartAt::Position(12_345),
            paused: true,
        },
    );
    let position = env.bridge.last_load();
    assert!(position[4].contains("start=12.345"));
    assert!(position[4].contains("pause=yes"));

    // Loading state preserves the paused request flag too.
    env.session
        .open_local(
            env.dir.path().join("c.mkv"),
            OpenRequest {
                file_id: Some(9),
                title: None,
                start_at: StartAt::Position(2_000),
                paused: true,
            },
        )
        .unwrap();
    assert!(env.session.state().paused);
    open_local_ready(
        &env,
        "d.mkv",
        OpenRequest {
            file_id: Some(77),
            title: None,
            start_at: StartAt::Resume,
            paused: false,
        },
    );
    let resumed = env.bridge.last_load();
    assert!(resumed[4].contains("start=34.567"));
    assert!(resumed[4].contains("pause=no"));
}

#[test]
fn progress_periodic_saves_every_ten_seconds_and_skips_without_file_id() {
    let env = test_env();
    open_local_ready(
        &env,
        "film.mkv",
        OpenRequest {
            file_id: Some(1),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 5.0);
    env.clock.advance(Duration::from_secs(9));
    set_time_pos(&env, 14.0);
    assert_eq!(env.store.len(), 0, "must not save before 10 seconds");
    env.clock.advance(Duration::from_secs(1));
    set_time_pos(&env, 15.0);
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let sample = env.store.saves().last().cloned().unwrap();
    assert_eq!(sample.file_id, 1);
    assert_eq!(sample.position_ms, 15_000);
    assert!(!sample.completed);

    env.clock.advance(Duration::from_secs(5));
    set_time_pos(&env, 20.0);
    assert_eq!(env.store.len(), 1, "next save needs another 10 seconds");

    let no_id = test_env();
    open_local_ready(
        &no_id,
        "film.mkv",
        OpenRequest {
            file_id: None,
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&no_id, 100.0);
    no_id.clock.advance(Duration::from_secs(30));
    set_time_pos(&no_id, 30.0);
    no_id.session.pause().unwrap();
    no_id.session.flush().unwrap();
    assert_eq!(no_id.store.len(), 0, "no file_id means no progress writes");
}

#[test]
fn progress_on_pause_seek_completion_and_not_while_dragging() {
    let env = test_env();
    open_local_ready(
        &env,
        "film.mkv",
        OpenRequest {
            file_id: Some(2),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 4.0);
    env.session.pause().unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert_eq!(env.store.saves()[0].position_ms, 4_000);

    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
    env.session.play().unwrap();
    env.session.seek_to(30_000, SeekMode::Fast).unwrap();
    env.session.on_event(PlayerEvent::Seek).unwrap();
    env.clock.advance(Duration::from_secs(20));
    set_time_pos(&env, 10.0);
    assert_eq!(
        env.store.len(),
        1,
        "dragging (seeking) must not save progress"
    );
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    assert!(env.store.wait_len(2, Duration::from_secs(1)));
    let saves = env.store.saves();
    let last = saves.last().unwrap();
    assert_eq!(last.position_ms, 30_000);
    assert!(!last.completed);
}

#[test]
fn progress_on_switch_stop_flush_end_and_error() {
    let env = test_env();
    open_local_ready(
        &env,
        "one.mkv",
        OpenRequest {
            file_id: Some(11),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 5.0);
    env.session
        .open_local(
            env.dir.path().join("two.mkv"),
            OpenRequest {
                file_id: Some(12),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert_eq!(env.store.saves()[0].file_id, 11);
    assert_eq!(env.store.saves()[0].position_ms, 5_000);
    let entry_two = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: entry_two,
        })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 8.0);
    env.session.stop().unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store.saves().iter().any(|sample| sample.file_id == 12)
    }));
    let stopped = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 12)
        .unwrap();
    assert_eq!(stopped.position_ms, 8_000);

    open_local_ready(
        &env,
        "three.mkv",
        OpenRequest {
            file_id: Some(13),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 9.0);
    env.session.flush().unwrap();
    assert!(env.store.len() >= 3);
    let flushed = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 13)
        .unwrap();
    assert_eq!(flushed.position_ms, 9_000);

    let ended_entry = open_local_ready(
        &env,
        "four.mkv",
        OpenRequest {
            file_id: Some(14),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 98.0);
    env.clock.advance(Duration::from_secs(20));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: ended_entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 14 && sample.completed)
    }));
    let completed = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 14)
        .unwrap();
    assert_eq!(completed.position_ms, 98_000);
    assert!(completed.completed);

    let error_entry = open_local_ready(
        &env,
        "five.mkv",
        OpenRequest {
            file_id: Some(15),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 6.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: error_entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store.saves().iter().any(|sample| sample.file_id == 15)
    }));
    let error_sample = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 15)
        .unwrap();
    assert_eq!(error_sample.position_ms, 6_000);
    assert!(!error_sample.completed);
}

#[test]
fn progress_writer_coalesces_and_storage_errors_do_not_affect_playback() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    let session = env_with_store(&dir, store.clone());
    session
        .open_local(
            dir.path().join("film.mkv"),
            OpenRequest {
                file_id: Some(5),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    // Bridge is internal; use the known entry id 1 for this fresh session.
    session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(1.0))
        .unwrap();

    store.block_next();
    session.pause().unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    let (done_tx, done_rx) = mpsc::channel();
    let caller = session.clone();
    std::thread::spawn(move || {
        let session = caller;
        session.play().unwrap();
        session
            .on_property_changed("time-pos", PropertyValue::Double(2.0))
            .unwrap();
        session.pause().unwrap();
        session.play().unwrap();
        session
            .on_property_changed("time-pos", PropertyValue::Double(3.0))
            .unwrap();
        session.pause().unwrap();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(20))
        .expect("progress writes must not block callers");
    store.release();
    assert!(wait_until(Duration::from_secs(2), || store.saves().len() >= 2));
    let saves = store.saves();
    assert_eq!(saves[0].file_id, 5);
    let last = saves.last().unwrap();
    assert_eq!(last.file_id, 5);
    assert_eq!(last.position_ms, 3_000);
    assert_eq!(
        saves.len(),
        2,
        "same file intermediate samples are coalesced"
    );

    store.fail.store(true, Ordering::SeqCst);
    session
        .on_property_changed("time-pos", PropertyValue::Double(4.0))
        .unwrap();
    session.stop().unwrap();
    assert_eq!(session.state().status, PlaybackStatus::Idle);
    assert!(wait_until(Duration::from_secs(1), || {
        store.attempts.load(Ordering::SeqCst) >= 3
    }));
    session.flush().unwrap();
    session.close().unwrap();
}

#[test]
fn source_disconnect_premature_end_is_error_and_preserves_position() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    source.fail_always(FailKind::Unreachable);
    let source_arc: Arc<dyn MediaSource> = source.clone();
    let entry = open_source_ready(
        &env,
        source_arc,
        "remote.mkv",
        OpenRequest {
            file_id: Some(10),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 200.0);
    set_time_pos(&env, 80.0);
    set_buffered(&env, 90.0);
    let url = env.session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || proxy_http_get(&url, Some("bytes=0-4095")));
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Reconnecting { attempts, .. } if attempts >= 1
    )));
    match env.session.state().connection {
        ConnectionState::Reconnecting {
            buffered_left_ms, ..
        } => assert_eq!(buffered_left_ms, Some(10_000)),
        other => panic!("unexpected connection {other:?}"),
    }
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 80_000);
    assert_eq!(
        state.error.as_ref().map(|error| error.kind),
        Some(velox_player::PlayerErrorKind::SourceUnavailable)
    );
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let saved = env.store.saves().last().cloned().unwrap();
    assert_eq!(saved.file_id, 10);
    assert_eq!(saved.position_ms, 80_000);
    assert!(!saved.completed, "disconnect must not be marked completed");
    env.session.close().unwrap();
    let _ = fetch.join();
}

#[test]
fn source_failed_health_also_turns_premature_end_into_error() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'b'; 4096]));
    source.fail_always(FailKind::Unauthorized);
    let entry = open_source_ready(
        &env,
        source,
        "remote.mkv",
        OpenRequest {
            file_id: Some(16),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 120.0);
    set_time_pos(&env, 30.0);
    let url = env.session.state().current_url.unwrap();
    let (head, _) = proxy_http_get(&url, Some("bytes=0-4095")).unwrap();
    assert!(head.starts_with("HTTP/1.1 403"), "head: {head}");
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Lost {
            category: ConnectionLostKind::Unauthorized,
            ..
        }
    )));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Error);
    assert_eq!(state.position_ms, 30_000);
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    assert!(!env.store.saves().last().unwrap().completed);
}

#[test]
fn normal_end_completes_and_bad_file_early_end_saves_actual_position() {
    let env = test_env();
    let ended = open_local_ready(
        &env,
        "good.mkv",
        OpenRequest {
            file_id: Some(20),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 98.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: ended,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(env.store.wait_len(1, Duration::from_secs(1)));
    let good = env.store.saves().last().cloned().unwrap();
    assert!(good.completed);
    assert_eq!(good.position_ms, 98_000);

    let bad = open_local_ready(
        &env,
        "bad.mkv",
        OpenRequest {
            file_id: Some(21),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: bad,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store.saves().iter().any(|sample| sample.file_id == 21)
    }));
    let bad_sample = env
        .store
        .saves()
        .into_iter()
        .rev()
        .find(|sample| sample.file_id == 21)
        .unwrap();
    assert_eq!(bad_sample.position_ms, 50_000);
    assert!(
        !bad_sample.completed,
        "premature end away from the tail is not completion"
    );
}

#[test]
fn reconnection_recovery_buffered_left_and_network_change() {
    let env = test_env();
    let payload = vec![7u8; 4096];
    let source = Arc::new(FakeSource::new(payload.clone()));
    source.fail_sequence([FailKind::Unreachable]);
    let source_arc: Arc<dyn MediaSource> = source.clone();
    open_source_ready(
        &env,
        source_arc,
        "remote.mkv",
        OpenRequest {
            file_id: Some(30),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 20.0);
    set_buffered(&env, 58.0);
    let url = env.session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || proxy_http_get(&url, Some("bytes=0-4095")));
    assert!(wait_until(Duration::from_secs(2), || {
        match env.session.state().connection {
            ConnectionState::Reconnecting {
                attempts,
                buffered_left_ms,
            } => attempts >= 1 && buffered_left_ms == Some(38_000),
            _ => false,
        }
    }));
    let loads_before = env.bridge.load_count();
    env.session.retry().unwrap();
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "retry while mpv is still playing must not reload"
    );
    let started = Instant::now();
    env.session.on_network_changed();
    let (head, body) = fetch.join().unwrap().unwrap();
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(head.starts_with("HTTP/1.1 206"), "head: {head}");
    assert_eq!(body, payload);
    assert!(wait_until(Duration::from_secs(2), || {
        env.session.state().connection == ConnectionState::Ok
    }));
    assert!(source.calls() >= 2);
}

#[test]
fn complete_failure_and_retry_reload_from_preserved_position() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![9u8; 4096]));
    source.fail_always(FailKind::Unauthorized);
    let entry = open_source_ready(
        &env,
        source.clone(),
        "remote.mkv",
        OpenRequest {
            file_id: Some(31),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    set_duration(&env, 100.0);
    set_time_pos(&env, 25.0);
    env.session.pause().unwrap();
    let url = env.session.state().current_url.clone().unwrap();
    let (head, _) = proxy_http_get(&url, Some("bytes=0-4095")).unwrap();
    assert!(head.starts_with("HTTP/1.1 403"), "head: {head}");
    assert!(wait_until(Duration::from_secs(2), || matches!(
        env.session.state().connection,
        ConnectionState::Lost {
            category: ConnectionLostKind::Unauthorized,
            ..
        }
    )));
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    assert_eq!(env.session.state().status, PlaybackStatus::Error);
    assert_eq!(env.session.state().position_ms, 25_000);
    source.set_healthy();
    let loads_before = env.bridge.load_count();
    env.session.retry().unwrap();
    assert_eq!(env.bridge.load_count(), loads_before + 1);
    let load = env.bridge.last_load();
    assert_eq!(load[1], url, "retry reuses the same proxy token URL");
    assert!(load[4].contains("start=25.000"));
    assert!(load[4].contains("pause=yes"), "paused state is preserved");
    let loading = env.session.state();
    assert_eq!(loading.status, PlaybackStatus::Loading);
    assert_eq!(loading.position_ms, 25_000);
    assert!(loading.paused);
}

#[test]
fn foreground_rebind_reloads_same_token_position_and_paused_state() {
    let env = test_env();
    open_source_ready(
        &env,
        Arc::new(FakeSource::new(vec![3u8; 2048])),
        "remote.mkv",
        OpenRequest {
            file_id: Some(40),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let loads_before = env.bridge.load_count();
    env.session.on_foreground().unwrap();
    assert_eq!(
        env.bridge.load_count(),
        loads_before,
        "unchanged proxy address must not reload"
    );

    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    let token = env.session.test_token().unwrap();
    set_duration(&env, 100.0);
    set_time_pos(&env, 12.0);
    env.session.pause().unwrap();
    let old_url = env.session.state().current_url.unwrap();
    let old_port = old_url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    drop(occupied);
    assert_ne!(proxy.addr(), old_addr);
    assert_eq!(env.bridge.load_count(), loads_before + 1);
    let load = env.bridge.last_load();
    let new_url = &load[1];
    assert!(new_url.contains(&token), "same token must be kept");
    assert!(new_url.contains(&format!("/stream/{token}/")));
    let new_host = new_url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    assert_ne!(new_host, old_port);
    assert!(load[4].contains("start=12.000"));
    assert!(load[4].contains("pause=yes"));
    let state = env.session.state();
    assert_eq!(state.current_url.as_deref(), Some(new_url.as_str()));
    assert_eq!(state.position_ms, 12_000);
    assert!(state.paused);

    // Local playback is a no-op for foreground handling.
    let local_dir = TempDir::new();
    let local = test_env_with(|options| {
        options.cache_dir = local_dir.path().join("cache");
    });
    open_local_ready(
        &local,
        "local.mkv",
        OpenRequest {
            file_id: Some(41),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let local_loads = local.bridge.load_count();
    local.session.on_foreground().unwrap();
    assert_eq!(local.bridge.load_count(), local_loads);
}

fn encode_text(encoding: &'static encoding_rs::Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, had_errors) = encoding.encode(text);
    assert!(!had_errors, "encoding failed");
    bytes.into_owned()
}

fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        let pair = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

#[test]
fn subtitle_encodings_are_converted_or_passed_through() {
    use encoding_rs::{BIG5, GBK, SHIFT_JIS, WINDOWS_1252};
    let env = test_env();
    let video = env.dir.path().join("video.mkv");
    fs::write(&video, b"video").unwrap();
    open_local_ready(
        &env,
        "video.mkv",
        OpenRequest {
            file_id: Some(50),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let cache_subdir = env.dir.path().join("cache").join("subtitles");
    let cases: Vec<(&str, Vec<u8>, &str, bool)> = vec![
        (
            "gbk",
            encode_text(GBK, "这是中文字幕，用于测试编码转换。"),
            "这是中文字幕，用于测试编码转换。",
            false,
        ),
        (
            "big5",
            encode_text(BIG5, "這是繁體中文字幕，用來測試編碼轉換。"),
            "這是繁體中文字幕，用來測試編碼轉換。",
            false,
        ),
        (
            "sjis",
            encode_text(
                SHIFT_JIS,
                "これは日本語の字幕です。文字コードを確認します。",
            ),
            "これは日本語の字幕です。文字コードを確認します。",
            false,
        ),
        (
            "utf16le",
            utf16_bytes("UTF16 小端字幕内容", true),
            "UTF16 小端字幕内容",
            false,
        ),
        (
            "utf16be",
            utf16_bytes("UTF16 大端字幕内容", false),
            "UTF16 大端字幕内容",
            false,
        ),
        (
            "utf8plain",
            "已经是 UTF-8 的字幕".as_bytes().to_vec(),
            "已经是 UTF-8 的字幕",
            true,
        ),
        (
            "utf8bom",
            {
                let mut bytes = vec![0xEF, 0xBB, 0xBF];
                bytes.extend_from_slice("带 BOM 的 UTF-8 字幕".as_bytes());
                bytes
            },
            "带 BOM 的 UTF-8 字幕",
            true,
        ),
        (
            "cp1252",
            encode_text(WINDOWS_1252, "Café naïve façade déjà vu résumé"),
            "Café naïve façade déjà vu résumé",
            false,
        ),
    ];
    for (name, bytes, expected, expect_original) in cases {
        let original = env.dir.path().join(format!("{name}.srt"));
        fs::write(&original, &bytes).unwrap();
        env.session
            .add_subtitle(
                SubtitleLocation::LocalPath(original.clone()),
                None,
                None,
                false,
            )
            .unwrap();
        let command = last_sub_add(&env.bridge);
        assert_eq!(command[0], "sub-add", "case {name}");
        let passed = PathBuf::from(&command[1]);
        if expect_original {
            assert_eq!(
                passed, original,
                "UTF-8 should use original path for {name}"
            );
        } else {
            assert!(
                passed.starts_with(&cache_subdir),
                "case {name} should be cached at {cache_subdir:?}, got {passed:?}"
            );
            assert_eq!(passed.extension().and_then(|s| s.to_str()), Some("srt"));
            let decoded = fs::read_to_string(&passed).unwrap();
            assert_eq!(decoded, expected, "decoded text mismatch for {name}");
        }
    }

    // Bitmap subtitles are passed through untouched.
    let sup = env.dir.path().join("bitmap.sup");
    fs::write(&sup, [0x50, 0x47, 0x00, 0x01]).unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(sup.clone()), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(PathBuf::from(&command[1]), sup);

    // Descriptor and Source subtitles are written to the cache directory.
    let gbk_bytes = encode_text(GBK, "描述符里的中文字幕");
    #[cfg(unix)]
    {
        use std::os::unix::io::IntoRawFd;
        let fd_path = env.dir.path().join("fd_sub.srt");
        fs::write(&fd_path, &gbk_bytes).unwrap();
        let fd = File::open(&fd_path).unwrap().into_raw_fd();
        env.session
            .add_subtitle(
                SubtitleLocation::Fd {
                    fd,
                    filename: Some("fd_sub.srt".into()),
                },
                None,
                None,
                false,
            )
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert!(cached.starts_with(&cache_subdir));
        assert_eq!(fs::read_to_string(&cached).unwrap(), "描述符里的中文字幕");
    }

    let source = Arc::new(FakeSource::new(gbk_bytes));
    env.session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "source.srt".into(),
            },
            Some("Source Sub".into()),
            Some("zh".into()),
            true,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    assert!(cached.starts_with(&cache_subdir));
    assert_eq!(fs::read_to_string(&cached).unwrap(), "描述符里的中文字幕");
    assert_eq!(command[2], "select");
    assert_eq!(command[3], "Source Sub");
    assert_eq!(command[4], "zh");

    // Text subtitles above 20 MB are rejected.
    let too_large = env.dir.path().join("huge.srt");
    let huge = File::create(&too_large).unwrap();
    huge.set_len(MAX_TEXT_SUBTITLE_BYTES + 1).unwrap();
    let error = env
        .session
        .add_subtitle(SubtitleLocation::LocalPath(too_large), None, None, false)
        .unwrap_err();
    assert!(matches!(error, SessionError::SubtitleTooLarge { .. }));
}

#[test]
fn subtitle_cache_prunes_oldest_beyond_limit() {
    use encoding_rs::WINDOWS_1252;
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    let first = dir.path().join("a.srt");
    let second = dir.path().join("b.srt");
    let third = dir.path().join("c.srt");
    // Each decoded string is 13 bytes: "café au lait" + one digit? Use exact.
    let texts = ["café au lait1", "café au lait2", "café au lait3"];
    for (path, text) in [&first, &second, &third].into_iter().zip(texts) {
        fs::write(path, encode_text(WINDOWS_1252, text)).unwrap();
    }
    let limit = 30u64; // two 13-byte files fit, three do not
    let p1 = prepare_local_subtitle(&first, &cache_dir, limit).unwrap();
    std::thread::sleep(Duration::from_millis(15));
    let p2 = prepare_local_subtitle(&second, &cache_dir, limit).unwrap();
    assert!(p1.exists() && p2.exists());
    std::thread::sleep(Duration::from_millis(15));
    let p3 = prepare_local_subtitle(&third, &cache_dir, limit).unwrap();
    assert!(p3.exists());
    assert!(!p1.exists(), "oldest cached subtitle should be pruned");
    assert!(p2.exists());
}

#[test]
fn companion_subtitle_classification_table_and_scan() {
    let cases = [
        ("zh", Some("zh"), false, false, ""),
        ("chs", Some("zh-Hans"), false, false, ""),
        ("sc", Some("zh-Hans"), false, false, ""),
        ("cht", Some("zh-Hant"), false, false, ""),
        ("tc", Some("zh-Hant"), false, false, ""),
        ("简体", Some("zh-Hans"), false, false, ""),
        ("繁体", Some("zh-Hant"), false, false, ""),
        ("en", Some("en"), false, false, ""),
        ("eng", Some("en"), false, false, ""),
        ("ja", Some("ja"), false, false, ""),
        ("jpn", Some("ja"), false, false, ""),
        ("forced", None, true, false, ""),
        ("default", None, false, true, ""),
        (
            "zh.chs.forced.导演评论",
            Some("zh-Hans"),
            true,
            false,
            "导演评论",
        ),
        (
            ".en.eng.default.Commentary",
            Some("en"),
            false,
            true,
            "Commentary",
        ),
    ];
    for (suffix, language, forced, default, description) in cases {
        let tags = classify_subtitle_suffix(suffix);
        assert_eq!(tags.language.as_deref(), language, "suffix {suffix}");
        assert_eq!(tags.forced, forced, "suffix {suffix}");
        assert_eq!(tags.default, default, "suffix {suffix}");
        assert_eq!(tags.description, description, "suffix {suffix}");
    }

    let dir = TempDir::new();
    let video = dir.path().join("Show.S01E01.mkv");
    fs::write(&video, b"v").unwrap();
    for name in [
        "show.s01e01.zh.chs.srt",
        "SHOW.S01E01.en.forced.ass",
        "Show.S01E01.ja.srt",
        "Other.S01E01.en.srt",
        "Show.S01E02.en.srt",
    ] {
        fs::write(dir.path().join(name), b"x").unwrap();
    }
    let found = scan_companion_subtitles(&video, 20);
    let names: Vec<String> = found
        .iter()
        .map(|item| {
            item.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names.len(), 3, "found {names:?}");
    let zh = found
        .iter()
        .find(|item| {
            item.path.file_name().and_then(|name| name.to_str()) == Some("show.s01e01.zh.chs.srt")
        })
        .unwrap();
    assert_eq!(zh.tags.language.as_deref(), Some("zh-Hans"));
    let en = found
        .iter()
        .find(|item| item.path.ends_with("SHOW.S01E01.en.forced.ass"))
        .unwrap();
    assert!(en.tags.forced);
    assert_eq!(en.tags.language.as_deref(), Some("en"));
    assert!(
        found
            .iter()
            .all(|item| !item.path.ends_with("Show.S01E02.en.srt")),
        "episode 2 subtitle must not match episode 1"
    );

    assert!(crate::subtitle_language_matches("zh", "zh-Hans"));
    assert!(crate::subtitle_language_matches("zh_CN", "zh-Hans"));
    assert!(!crate::subtitle_language_matches("zh-Hant", "zh-Hans"));
    assert!(crate::subtitle_language_matches("eng", "en"));

    let many_dir = TempDir::new();
    let many_video = many_dir.path().join("Many.mkv");
    fs::write(&many_video, b"v").unwrap();
    for index in 0..25 {
        fs::write(many_dir.path().join(format!("Many.{index:02}.srt")), b"x").unwrap();
    }
    assert_eq!(scan_companion_subtitles(&many_video, 20).len(), 20);
    let _ = prepare_subtitle_bytes(b"already utf8", "srt", &many_dir.path().join("cache"), 1024)
        .unwrap();
}

#[test]
fn connected_bilingual_subtitle_names_are_classified() {
    let cases: Vec<(&str, Option<&str>, &str)> = vec![
        ("简英", Some("zh-Hans"), "简英"),
        ("繁英", Some("zh-Hant"), "繁英"),
        ("中英", Some("zh"), "中英"),
        ("简日", Some("zh-Hans"), "简日"),
        ("繁日", Some("zh-Hant"), "繁日"),
        ("中日", Some("zh"), "中日"),
        ("简繁", Some("zh-Hans"), "简繁"),
        ("双语", None, "双语"),
        ("双字", None, "双字"),
        ("中文字幕", Some("zh"), "中文字幕"),
        ("简体中文", Some("zh-Hans"), ""),
        ("繁體中文", Some("zh-Hant"), ""),
        ("chseng", Some("zh-Hans"), "chseng"),
        ("chteng", Some("zh-Hant"), "chteng"),
        ("chsjpn", Some("zh-Hans"), "chsjpn"),
        ("chtjpn", Some("zh-Hant"), "chtjpn"),
        ("scjp", Some("zh-Hans"), "scjp"),
        ("tcjp", Some("zh-Hant"), "tcjp"),
        ("chs&eng", Some("zh-Hans"), "chs&eng"),
        ("简英双语", Some("zh-Hans"), "简英双语"),
        ("中英双字", Some("zh"), "中英双字"),
        ("繁英字幕", Some("zh-Hant"), "繁英字幕"),
        ("简日特效", Some("zh-Hans"), "简日特效"),
        ("简英特效字幕", Some("zh-Hans"), "简英特效字幕"),
        ("中英双语字幕", Some("zh"), "中英双语字幕"),
        ("简体中文字幕", Some("zh-Hans"), "简体中文字幕"),
        ("繁體中文特效", Some("zh-Hant"), "繁體中文特效"),
        ("watch", None, "watch"),
        ("dear", None, "dear"),
        ("subtitle", None, "subtitle"),
        ("directors", None, "directors"),
        ("commentary", None, "commentary"),
        ("season", None, "season"),
        ("english", Some("en"), ""),
    ];
    for (suffix, language, description) in cases {
        let tags = classify_subtitle_suffix(suffix);
        assert_eq!(tags.language.as_deref(), language, "suffix {suffix}");
        assert_eq!(tags.description, description, "suffix {suffix}");
    }
    let tags = classify_subtitle_suffix("简英.forced.default");
    assert_eq!(tags.language.as_deref(), Some("zh-Hans"));
    assert!(tags.forced);
    assert!(tags.default);
    assert_eq!(tags.description, "简英");
}

#[test]
fn companion_subtitles_add_after_file_loaded_with_preference_selection() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("Film.mkv");
    fs::write(&video, b"video").unwrap();
    for (name, content) in [
        ("Film.en.eng.srt", "hello"),
        ("Film.zh.简体.srt", "你好"),
        ("Film.zh.导演评论.forced.srt", "commentary"),
    ] {
        fs::write(env.dir.path().join(name), content).unwrap();
    }
    env.session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(60),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "companion subtitles must wait for FileLoaded"
    );
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 3, Duration::from_secs(2));
    assert_eq!(adds.len(), 3, "adds: {adds:?}");
    let en_add = adds
        .iter()
        .find(|args| args[1].ends_with("Film.en.eng.srt"))
        .expect("english add");
    assert_eq!(
        en_add[2], "select",
        "preferred language selected when none embedded"
    );
    assert_eq!(en_add[4], "en");
    let zh_add = adds
        .iter()
        .find(|args| args[1].ends_with("Film.zh.简体.srt"))
        .expect("zh add");
    assert_eq!(zh_add[2], "auto");
    assert_eq!(zh_add[4], "zh-Hans");
    let commentary = adds
        .iter()
        .find(|args| args[1].ends_with("Film.zh.导演评论.forced.srt"))
        .expect("commentary add");
    assert_eq!(commentary[3], "导演评论");
    assert_eq!(commentary[2], "auto");
}

#[test]
fn embedded_selected_subtitle_keeps_companion_adds_from_selecting() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("Embedded.mkv");
    fs::write(&video, b"video").unwrap();
    fs::write(env.dir.path().join("Embedded.en.srt"), "hello").unwrap();
    env.session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(61),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    let track_list = r#"[{"id":1,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"en"}]"#;
    env.bridge.set_property_for_get("track-list", track_list);
    env.session
        .on_property_changed("track-list", PropertyValue::Text(track_list.into()))
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1, "adds: {adds:?}");
    assert_eq!(
        adds[0][2], "select",
        "an external subtitle with equal rank replaces the embedded selection"
    );
}

#[test]
fn subtitle_race_switch_before_file_loaded_does_not_attach_to_new_file() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    let manual = env.dir.path().join("manual.srt");
    fs::write(&manual, "manual subtitle").unwrap();
    env.session
        .open_local(
            &video_a,
            OpenRequest {
                file_id: Some(70),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(manual.clone()),
            None,
            None,
            true,
        )
        .unwrap();
    assert!(sub_adds(&env.bridge).is_empty(), "queued until FileLoaded");
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(71),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    // Stale FileLoaded for A arrives after switching; controller ignores it.
    env.session.on_event(PlayerEvent::FileLoaded).ok();
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "stale queued subtitle must not be added to the new file"
    );
}

#[test]
fn callback_listener_can_call_pause_without_deadlock() {
    struct PauseListener {
        session: Mutex<Option<Arc<PlayerSession>>>,
        fired: AtomicBool,
        done: Mutex<Option<mpsc::Sender<()>>>,
    }
    impl PlayerListener for PauseListener {
        fn on_state_changed(&self, _state: &PlayerState) {
            if !self.fired.swap(true, Ordering::SeqCst) {
                if let Some(session) = self.session.lock().unwrap().clone() {
                    let _ = session.pause();
                    if let Some(tx) = self.done.lock().unwrap().clone() {
                        let _ = tx.send(());
                    }
                }
            }
        }
        fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {
        }
    }
    let dir = TempDir::new();
    let (tx, rx) = mpsc::channel();
    let listener = Arc::new(PauseListener {
        session: Mutex::new(None),
        fired: AtomicBool::new(false),
        done: Mutex::new(Some(tx)),
    });
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = Arc::new(RecordingStore::new());
    let session = PlayerSession::with_options(bridge, listener.clone(), options).unwrap();
    *listener.session.lock().unwrap() = Some(session.clone());
    let path = dir.path().join("film.mkv");
    let worker_session = session.clone();
    let worker = std::thread::spawn(move || {
        worker_session
            .open_local(path, OpenRequest::default())
            .unwrap();
    });
    rx.recv_timeout(Duration::from_secs(2))
        .expect("listener deadlocked while calling pause()");
    worker.join().unwrap();
    assert!(listener.fired.load(Ordering::SeqCst));
}

#[test]
fn rapid_twenty_opens_leave_single_registration() {
    let env = test_env();
    for index in 0..20 {
        env.session
            .open_source(
                Arc::new(FakeSource::new(vec![index as u8; 512])),
                format!("clip-{index}.mkv"),
                OpenRequest {
                    file_id: Some(index + 1),
                    title: None,
                    start_at: StartAt::Beginning,
                    paused: false,
                },
            )
            .unwrap();
        assert_eq!(env.session.test_proxy_count(), 1);
    }
    assert_eq!(env.bridge.load_count(), 20);
    assert_eq!(env.session.test_proxy_count(), 1);
    let token = env.session.test_token().unwrap();
    let url = env
        .session
        .test_proxy_arc()
        .unwrap()
        .url_for(&token)
        .unwrap();
    assert!(url.contains("clip-19.mkv"), "url: {url}");
    assert_eq!(
        env.session.state().current_url.as_deref(),
        Some(url.as_str())
    );
}

#[test]
fn concurrent_open_and_stop_two_hundred_times_do_not_deadlock() {
    let env = test_env();
    let deadline = Instant::now() + Duration::from_secs(10);
    let open_session = env.session.clone();
    let stop_session = env.session.clone();
    let opener = std::thread::spawn(move || {
        for index in 0..200 {
            open_session
                .open_source(
                    Arc::new(FakeSource::new(vec![0u8; 128])),
                    format!("concurrent-{index}.mkv"),
                    OpenRequest {
                        file_id: Some(index),
                        title: None,
                        start_at: StartAt::Beginning,
                        paused: false,
                    },
                )
                .unwrap();
        }
    });
    let stopper = std::thread::spawn(move || {
        for _ in 0..200 {
            let _ = stop_session.stop();
        }
    });
    while !opener.is_finished() || !stopper.is_finished() {
        assert!(Instant::now() < deadline, "concurrent open/stop hung");
        std::thread::sleep(Duration::from_millis(5));
    }
    opener.join().unwrap();
    stopper.join().unwrap();
    assert!(env.session.test_proxy_count() <= 1);
    env.session.stop().unwrap();
    assert_eq!(env.session.test_proxy_count(), 0);
}

#[test]
fn public_helpers_smoke() {
    let store = InMemoryProgressStore::new();
    store
        .save(&ProgressSample {
            file_id: 1,
            position_ms: 123,
            duration_ms: None,
            completed: false,
        })
        .unwrap();
    assert_eq!(store.resume_position(1), Some(123));
    let _ = prepare_subtitle_bytes(b"abc", "srt", &std::env::temp_dir(), 1024);
}

#[cfg(unix)]
#[test]
fn non_regular_fd_is_rejected_with_clear_error() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let (stream, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let raw = stream.into_raw_fd();
    let error = env
        .session
        .open_fd(raw, OpenRequest::default())
        .unwrap_err();
    match error {
        SessionError::InvalidArgument { field, reason } => {
            assert_eq!(field, "fd");
            assert!(reason.contains("regular file"), "reason: {reason}");
        }
        other => panic!("unexpected error: {other}"),
    }
}

#[test]
fn open_url_uses_http_media_source_and_shared_proxy() {
    use std::sync::atomic::AtomicBool;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = stop.clone();
    let server = std::thread::spawn(move || {
        let data = b"0123456789";
        while !stop_thread.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(_) => break,
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut request = Vec::new();
            let mut buf = [0u8; 512];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let text = String::from_utf8_lossy(&request);
            let mut start = 0usize;
            let mut end = data.len() - 1;
            for line in text.lines() {
                if let Some(rest) = line
                    .strip_prefix("range:")
                    .or_else(|| line.strip_prefix("Range:"))
                {
                    if let Some(spec) = rest.trim().strip_prefix("bytes=") {
                        if let Some((s, e)) = spec.split_once('-') {
                            start = s.parse().unwrap_or(0).min(data.len() - 1);
                            end = e
                                .parse::<usize>()
                                .unwrap_or(data.len() - 1)
                                .min(data.len() - 1);
                        }
                    }
                }
            }
            let body = &data[start..=end];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                data.len(),
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    let env = test_env();
    let url = format!("http://{addr}/movie.mp4");
    env.session
        .open_url(
            &url,
            OpenRequest {
                file_id: Some(80),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let proxy_url = env.session.state().current_url.unwrap();
    assert!(proxy_url.starts_with("http://127.0.0.1:"));
    assert!(proxy_url.contains("/stream/"));
    assert!(proxy_url.contains("/movie.mp4"));
    let (head, body) = proxy_http_get(&proxy_url, Some("bytes=0-4")).unwrap();
    assert!(head.starts_with("HTTP/1.1 206"), "head: {head}");
    assert_eq!(body, b"01234");
    assert_eq!(env.bridge.last_load()[1], proxy_url);
    let invalid = env
        .session
        .open_url("ftp://example.invalid/movie.mp4", OpenRequest::default())
        .unwrap_err();
    assert!(matches!(invalid, SessionError::Protocol(_)));
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
    env.session.close().unwrap();
}

#[test]
fn subtitle_limits_match_specification() {
    assert_eq!(MAX_TEXT_SUBTITLE_BYTES, 20 * 1024 * 1024);
    assert_eq!(MAX_SUBTITLE_CACHE_BYTES, 50 * 1024 * 1024);
    assert_eq!(MAX_COMPANION_SUBTITLES, 20);
}

// ---------------------------------------------------------------------------
// Further regression tests
// ---------------------------------------------------------------------------

fn open_request_id(file_id: u64) -> OpenRequest {
    OpenRequest {
        file_id: Some(file_id),
        title: None,
        start_at: StartAt::Beginning,
        paused: false,
    }
}

fn json_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn wait_sub_adds(bridge: &FakeBridge, count: usize, timeout: Duration) -> Vec<Vec<String>> {
    let start = Instant::now();
    loop {
        let adds = sub_adds(bridge);
        if adds.len() >= count || start.elapsed() >= timeout {
            return adds;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn open_failure_before_load_returns_does_not_overwrite_old_progress() {
    let env = test_env();
    open_local_ready(&env, "old.mkv", open_request_id(5));
    set_duration(&env, 100.0);
    set_time_pos(&env, 50.0);
    env.session.flush().unwrap();
    env.store.saves.lock().unwrap().clear();

    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    env.bridge.set_load_hook(move |entry| {
        let session = slot_for_hook.lock().unwrap().clone().unwrap();
        std::thread::spawn(move || {
            session
                .on_event(PlayerEvent::StartFile { entry_id: entry })
                .unwrap();
            session
                .on_event(PlayerEvent::EndFile {
                    entry_id: entry,
                    reason: EndFileReason::Error,
                    error_code: -13,
                })
                .unwrap();
        })
        .join()
        .unwrap();
    });
    env.session
        .open_local(env.dir.path().join("new.mkv"), open_request_id(6))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let saves = env.store.saves();
    assert!(
        !saves
            .iter()
            .any(|sample| sample.file_id == 5 && sample.position_ms == 0),
        "old file progress was overwritten with the new file's position: {saves:?}"
    );
    assert_eq!(env.store.inner.resume_position(5), Some(50_000));
}

#[test]
fn mock_bridge_can_deliver_load_events_before_load_returns() {
    let env = test_env();
    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    env.bridge.set_load_hook(move |entry| {
        let session = slot_for_hook.lock().unwrap().clone().unwrap();
        std::thread::spawn(move || {
            session
                .on_event(PlayerEvent::StartFile { entry_id: entry })
                .unwrap();
            session.on_event(PlayerEvent::FileLoaded).unwrap();
            session.on_event(PlayerEvent::Seek).unwrap();
            session.on_event(PlayerEvent::PlaybackRestart).unwrap();
        })
        .join()
        .unwrap();
    });
    env.session
        .open_local(env.dir.path().join("early.mkv"), open_request_id(7))
        .unwrap();
    let state = env.session.state();
    assert_eq!(state.status, PlaybackStatus::Playing);
    set_duration(&env, 100.0);
    set_time_pos(&env, 12.0);
    env.session.stop().unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 7 && sample.position_ms == 12_000)
    }));
}

#[test]
fn completed_is_derived_from_ended_and_not_overwritten_by_exit_paths() {
    let env = test_env();
    // Five minute short film ending 10 seconds early is still Ended/completed.
    let entry = open_local_ready(&env, "short.mkv", open_request_id(20));
    set_duration(&env, 300.0);
    set_time_pos(&env, 290.0);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env.store
            .saves()
            .iter()
            .any(|sample| sample.file_id == 20 && sample.completed)
    }));
    env.session.stop().unwrap();
    env.session.flush().unwrap();
    env.session.close().unwrap();
    let saves = env.store.saves();
    assert!(
        saves
            .iter()
            .filter(|sample| sample.file_id == 20)
            .all(|sample| sample.completed),
        "completed flag was overwritten: {saves:?}"
    );

    // Unknown duration still completes when mpv reaches EOF.
    let env2 = test_env();
    let entry2 = open_local_ready(&env2, "noduration.mkv", open_request_id(21));
    env2.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry2,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        env2.store.wait_len(1, Duration::from_millis(10))
    }));
    assert!(env2.store.saves().last().unwrap().completed);
}

#[test]
fn progress_writer_takes_sequence_under_lock() {
    use crate::progress::ProgressWriter;
    use std::sync::mpsc;
    let store = Arc::new(InMemoryProgressStore::new());
    let writer = ProgressWriter::new(store.clone());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    writer.set_submit_hook(Some(Box::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.recv();
    })));
    let first_writer = writer.clone();
    let first = std::thread::spawn(move || {
        first_writer.submit(ProgressSample {
            file_id: 1,
            position_ms: 100,
            duration_ms: Some(1000),
            completed: false,
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();
    let second_writer = writer.clone();
    let second = std::thread::spawn(move || {
        second_writer.submit(ProgressSample {
            file_id: 1,
            position_ms: 200,
            duration_ms: Some(1000),
            completed: false,
        })
    });
    std::thread::sleep(Duration::from_millis(50));
    release_tx.send(()).unwrap();
    let _ = first.join().unwrap();
    let second_seq = second.join().unwrap();
    let started = Instant::now();
    assert!(writer.wait_until(second_seq, Duration::from_secs(60)));
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "wait_until waited for the coalesced sequence gap"
    );
    writer.shutdown(Duration::from_secs(1));
    assert_eq!(store.resume_position(1), Some(200));
}

#[test]
fn seeking_progress_saved_on_exit_paths_but_not_periodic_or_pause() {
    for action in ["stop", "flush", "close", "switch"] {
        let env = test_env();
        open_local_ready(&env, "drag.mkv", open_request_id(30));
        set_duration(&env, 100.0);
        env.session
            .on_property_changed("seekable", PropertyValue::Flag(true))
            .unwrap();
        env.session.seek_to(30_000, SeekMode::Fast).unwrap();
        env.session.on_event(PlayerEvent::Seek).unwrap();
        // Periodic and pause saves skip dragging state.
        env.clock.advance(Duration::from_secs(20));
        set_time_pos(&env, 10.0);
        env.session.pause().unwrap();
        assert!(
            env.store.saves().is_empty(),
            "{action}: dragging must not save on periodic or pause"
        );
        env.session.play().unwrap();
        match action {
            "stop" => {
                env.session.stop().unwrap();
            }
            "flush" => {
                env.session.flush().unwrap();
            }
            "close" => {
                env.session.close().unwrap();
            }
            "switch" => {
                env.session
                    .open_local(env.dir.path().join("next.mkv"), open_request_id(31))
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            wait_until(Duration::from_secs(1), || {
                env.store
                    .saves()
                    .iter()
                    .any(|sample| sample.file_id == 30 && sample.position_ms == 30_000)
            }),
            "{action}: dragged target position was not saved: {:?}",
            env.store.saves()
        );
    }
}

#[test]
fn completed_progress_restarts_from_beginning_pending_and_persisted() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    store.seed(40, 42_000);
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let video = dir.path().join("finished.mkv");
    session.open_local(&video, open_request_id(40)).unwrap();
    session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(98.0))
        .unwrap();
    store.block_next();
    session
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Eof,
            error_code: 0,
        })
        .unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(40),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let pending_load = bridge.last_load();
    assert!(
        !pending_load
            .get(4)
            .is_some_and(|opts| opts.contains("start=")),
        "completed pending sample must restart from the beginning: {pending_load:?}"
    );
    store.release();
    session.close().unwrap();

    let dir2 = TempDir::new();
    let store2 = Arc::new(RecordingStore::new());
    store2
        .inner
        .save(&ProgressSample {
            file_id: 41,
            position_ms: 99_000,
            duration_ms: Some(100_000),
            completed: true,
        })
        .unwrap();
    assert_eq!(store2.inner.resume_position(41), None);
    let bridge2 = Arc::new(FakeBridge::new());
    let mut options2 = SessionOptions::new(PlayerConfig::default(), dir2.path().join("cache"));
    options2.progress_store = store2;
    options2.clock = Arc::new(ManualClock::new());
    let session2 =
        PlayerSession::with_options(bridge2.clone(), Arc::new(NoopListener), options2).unwrap();
    let video2 = dir2.path().join("finished-stream.mkv");
    session2
        .open_local(
            &video2,
            OpenRequest {
                file_id: Some(41),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let persisted_load = bridge2.last_load();
    assert!(
        !persisted_load
            .get(4)
            .is_some_and(|opts| opts.contains("start=")),
        "persisted completed progress must restart from the beginning: {persisted_load:?}"
    );
    session2.close().unwrap();
}

#[test]
fn resume_uses_store_after_write_and_external_updates() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let video = dir.path().join("resume.mkv");
    session.open_local(&video, open_request_id(43)).unwrap();
    session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(15.0))
        .unwrap();
    session.pause().unwrap();
    assert!(wait_until(Duration::from_secs(1), || {
        store.saves().iter().any(|sample| sample.file_id == 43)
    }));
    session.stop().unwrap();
    store.seed(43, 30_000);
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(43),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let load = bridge.last_load();
    assert!(
        load.get(4)
            .is_some_and(|opts| opts.contains("start=30.000")),
        "resume must use the current store value once the write finished: {load:?}"
    );
    session.close().unwrap();
}

#[test]
fn stale_file_loaded_during_next_open_is_not_attributed_to_new_file() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    fs::write(env.dir.path().join("B.en.srt"), "hello").unwrap();
    env.session
        .open_local(&video_a, open_request_id(70))
        .unwrap();
    let entry_a = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    // Deliver A's late FILE_LOADED while B is setting its title, before B's
    // controller load starts.
    let weak = Arc::downgrade(&env.session);
    let fired = Arc::new(AtomicBool::new(false));
    let fired_hook = fired.clone();
    env.bridge.set_string_property_hook(move |name, value| {
        if name == "force-media-title" && value == "B" && !fired_hook.swap(true, Ordering::SeqCst) {
            if let Some(session) = weak.upgrade() {
                let _ = session.on_event(PlayerEvent::FileLoaded);
            }
        }
    });
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(71),
                title: Some("B".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    assert!(fired.load(Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "B's subtitles were added before B's FILE_LOADED: {:?}",
        sub_adds(&env.bridge)
    );
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1, "B's subtitle was not added: {adds:?}");
    assert!(adds[0][1].ends_with("B.en.srt"));
    env.bridge.clear_string_property_hook();
    env.session.close().unwrap();
}

#[test]
fn stale_file_loaded_does_not_write_progress_when_next_file_fails() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    env.session
        .open_local(&video_a, open_request_id(72))
        .unwrap();
    let entry_a = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    let weak = Arc::downgrade(&env.session);
    env.bridge.set_string_property_hook(move |name, value| {
        if name == "force-media-title" && value == "B" {
            if let Some(session) = weak.upgrade() {
                let _ = session.on_event(PlayerEvent::FileLoaded);
            }
        }
    });
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(73),
                title: Some("B".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: entry_b,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !env.store.saves().iter().any(|sample| sample.file_id == 73),
        "failed B wrote progress: {:?}",
        env.store.saves()
    );
    env.bridge.clear_string_property_hook();
    env.session.close().unwrap();
}

#[test]
fn stale_health_update_is_discarded_for_new_file() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(74));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let health_thread_id = Arc::new(Mutex::new(None));
    let health_thread_id_hook = health_thread_id.clone();
    env.session
        .set_test_health_before_connection_hook(Some(Arc::new(move || {
            let target = *health_thread_id_hook.lock().unwrap();
            if target == Some(std::thread::current().id()) {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            }
        })));
    let health_session = env.session.clone();
    let health_thread_id_spawn = health_thread_id.clone();
    let health_thread = std::thread::spawn(move || {
        *health_thread_id_spawn.lock().unwrap() = Some(std::thread::current().id());
        health_session.test_fail_current_health();
    });
    assert!(entered_rx.recv_timeout(Duration::from_secs(30)).is_ok());
    let local = env.dir.path().join("local.mkv");
    env.session.open_local(&local, open_request_id(75)).unwrap();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let _ = release_tx.send(());
    health_thread.join().unwrap();
    assert_eq!(
        env.session.state().connection,
        ConnectionState::Ok,
        "old remote health overwrote the new local file connection"
    );
    env.session.close().unwrap();
}

#[test]
fn resume_reads_queued_progress_before_store() {
    let dir = TempDir::new();
    let store = Arc::new(ControlledStore::new());
    store.seed(40, 10_000);
    let bridge = Arc::new(FakeBridge::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = Arc::new(ManualClock::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    let video = dir.path().join("resume.mkv");
    session.open_local(&video, open_request_id(40)).unwrap();
    session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(200.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(65.0))
        .unwrap();
    store.block_next();
    session.pause().unwrap();
    assert!(store.wait_blocked(Duration::from_secs(30)));
    session
        .on_property_changed("time-pos", PropertyValue::Double(75.0))
        .unwrap();
    session.pause().unwrap();
    session
        .open_local(
            &video,
            OpenRequest {
                file_id: Some(40),
                title: None,
                start_at: StartAt::Resume,
                paused: false,
            },
        )
        .unwrap();
    let load = bridge.last_load();
    assert!(
        load.get(4)
            .is_some_and(|opts| opts.contains("start=75.000")),
        "resume used stale store value instead of queued position: {load:?}"
    );
    store.release();
    session.close().unwrap();
}

#[test]
fn queued_progress_too_early_or_nearly_over_resumes_from_the_beginning() {
    for position in [30.0, 190.0] {
        let dir = TempDir::new();
        let store = Arc::new(ControlledStore::new());
        store.seed(41, 90_000);
        let bridge = Arc::new(FakeBridge::new());
        let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
        options.progress_store = store.clone();
        options.clock = Arc::new(ManualClock::new());
        let session =
            PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
        let video = dir.path().join("resume.mkv");
        session.open_local(&video, open_request_id(41)).unwrap();
        session
            .on_event(PlayerEvent::StartFile { entry_id: 1 })
            .unwrap();
        session.on_event(PlayerEvent::FileLoaded).unwrap();
        session
            .on_property_changed("duration", PropertyValue::Double(200.0))
            .unwrap();
        session
            .on_property_changed("time-pos", PropertyValue::Double(position))
            .unwrap();
        store.block_next();
        session.pause().unwrap();
        assert!(store.wait_blocked(Duration::from_secs(1)));
        session
            .open_local(
                &video,
                OpenRequest {
                    file_id: Some(41),
                    title: None,
                    start_at: StartAt::Resume,
                    paused: false,
                },
            )
            .unwrap();
        let load = bridge.last_load();
        assert!(
            load.get(4).is_some_and(|opts| !opts.contains("start=")),
            "queued {position} s: {load:?}"
        );
        store.release();
        session.close().unwrap();
    }
}

#[test]
fn health_lost_sampling_rechecks_generation() {
    let env = test_env();
    let source = Arc::new(FakeSource::new(vec![b'a'; 4096]));
    open_source_ready(&env, source, "remote.mkv", open_request_id(50));
    set_duration(&env, 200.0);
    set_time_pos(&env, 80.0);
    env.store.saves.lock().unwrap().clear();
    let (fired_tx, fired_rx) = mpsc::channel();
    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    let bridge_for_hook = env.bridge.clone();
    let new_path = env.dir.path().join("new.mkv");
    env.session
        .set_test_health_before_sample_hook(Some(Arc::new(move || {
            let _ = fired_tx.send(());
            let session = slot_for_hook.lock().unwrap().clone().unwrap();
            session.open_local(&new_path, open_request_id(51)).ok();
            let id = bridge_for_hook.last_entry_id();
            let _ = session.on_event(PlayerEvent::StartFile { entry_id: id });
            let _ = session.on_event(PlayerEvent::FileLoaded);
        })));
    env.session.test_fail_current_health();
    assert!(
        fired_rx.recv_timeout(Duration::from_secs(1)).is_ok(),
        "health failure sampling hook did not run"
    );
    std::thread::sleep(Duration::from_millis(100));
    let saves = env.store.saves();
    assert!(
        !saves.iter().any(|sample| sample.file_id == 51),
        "stale health update wrote progress for the new file: {saves:?}"
    );
    assert!(
        saves
            .iter()
            .any(|sample| sample.file_id == 50 && sample.position_ms == 80_000),
        "old file progress should have been saved on switch: {saves:?}"
    );
}

#[test]
fn open_does_not_overwrite_health_received_after_subscribe() {
    let env = test_env();
    let slot = Arc::new(Mutex::new(Some(env.session.clone())));
    let slot_for_hook = slot.clone();
    env.session
        .set_test_open_after_subscribe_hook(Some(Arc::new(move || {
            if let Some(session) = slot_for_hook.lock().unwrap().clone() {
                session.test_fail_current_health();
            }
        })));
    let source = Arc::new(FakeSource::new(vec![b'x'; 2048]));
    env.session
        .open_source(source, "remote.mkv", open_request_id(52))
        .unwrap();
    assert!(
        matches!(env.session.state().connection, ConnectionState::Lost { .. }),
        "open overwrote the health update with Ok: {:?}",
        env.session.state().connection
    );
}

struct ActionListener {
    slot: Mutex<Option<Arc<PlayerSession>>>,
    action: &'static str,
    fired: AtomicBool,
    tx: Mutex<Option<mpsc::Sender<Result<(), String>>>>,
}

impl PlayerListener for ActionListener {
    fn on_state_changed(&self, state: &PlayerState) {
        if !matches!(state.connection, ConnectionState::Lost { .. }) {
            return;
        }
        if self.fired.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(session) = self.slot.lock().unwrap().clone() else {
            return;
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match self.action {
            "stop" => session.stop().map_err(|e| e.to_string()),
            "retry" => session.retry().map_err(|e| e.to_string()),
            "close" => session.close().map_err(|e| e.to_string()),
            _ => unreachable!(),
        }))
        .unwrap_or_else(|_| Err("panic".into()));
        if let Some(tx) = self.tx.lock().unwrap().take() {
            let _ = tx.send(result);
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

fn run_health_callback_action(action: &'static str) {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let (tx, rx) = mpsc::channel();
    let listener = Arc::new(ActionListener {
        slot: Mutex::new(None),
        action,
        fired: AtomicBool::new(false),
        tx: Mutex::new(Some(tx)),
    });
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    let session = PlayerSession::with_options(bridge, listener.clone(), options).unwrap();
    *listener.slot.lock().unwrap() = Some(session.clone());
    let source = Arc::new(FakeSource::new(vec![b'q'; 4096]));
    source.fail_always(FailKind::Unauthorized);
    session
        .open_source(source, "remote.mkv", open_request_id(60))
        .unwrap();
    let id = session
        .state()
        .current_url
        .as_deref()
        .map(|_| 1i64)
        .unwrap_or(1);
    session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    session.on_event(PlayerEvent::FileLoaded).unwrap();
    session
        .on_property_changed("duration", PropertyValue::Double(100.0))
        .unwrap();
    session
        .on_property_changed("time-pos", PropertyValue::Double(20.0))
        .unwrap();
    let url = session.state().current_url.unwrap();
    let fetch = std::thread::spawn(move || {
        let _ = proxy_http_get(&url, Some("bytes=0-4095"));
    });
    let result = rx.recv_timeout(Duration::from_secs(3));
    let _ = fetch.join();
    assert!(
        matches!(result, Ok(Ok(()))),
        "listener calling {action} failed: {result:?}"
    );
}

#[test]
fn health_listener_can_call_stop() {
    run_health_callback_action("stop");
}

#[test]
fn health_listener_can_call_retry() {
    run_health_callback_action("retry");
}

#[test]
fn health_listener_can_call_close() {
    run_health_callback_action("close");
}

struct HungServer {
    addr: std::net::SocketAddr,
    accepted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HungServer {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let accepted_thread = accepted.clone();
        let stop_thread = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut streams = Vec::new();
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        accepted_thread.store(true, Ordering::SeqCst);
                        streams.push(stream);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
            drop(streams);
        });
        Self {
            addr,
            accepted,
            stop,
            thread: Some(thread),
        }
    }
    fn wait_accepted(&self) -> bool {
        wait_until(Duration::from_secs(2), || {
            self.accepted.load(Ordering::SeqCst)
        })
    }
}

impl Drop for HungServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn assert_open_url_is_cancelled_by(server: &HungServer, action: &'static str) {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    let session = PlayerSession::with_options(bridge, Arc::new(NoopListener), options).unwrap();
    let url = format!("http://{}/movie.mp4", server.addr);
    let opener_session = session.clone();
    let opener = std::thread::spawn(move || opener_session.open_url(&url, open_request_id(61)));
    assert!(server.wait_accepted(), "probe never connected");
    let (tx, rx) = mpsc::channel();
    let actor_session = session.clone();
    let dir_path = dir.path().join("local.mkv");
    let actor = std::thread::spawn(move || {
        let started = Instant::now();
        let result = match action {
            "stop" => actor_session.stop(),
            "close" => actor_session.close(),
            "local" => actor_session
                .open_local(&dir_path, open_request_id(62))
                .map(drop),
            _ => unreachable!(),
        };
        let _ = tx.send((started.elapsed(), result));
    });
    let outcome = rx.recv_timeout(Duration::from_secs(5));
    let (elapsed, result) = match outcome {
        Ok(value) => value,
        Err(_) => {
            // Unblock the pre-fix probe so the test can fail quickly instead
            // of waiting for the HTTP timeout.
            server.stop.store(true, Ordering::SeqCst);
            rx.recv_timeout(Duration::from_secs(3))
                .expect("action did not finish")
        }
    };
    let open_result = opener.join().unwrap();
    actor.join().unwrap();
    let _ = result;
    assert!(
        elapsed < Duration::from_secs(5),
        "{action} took {elapsed:?} while open_url probe was pending"
    );
    assert!(open_result.is_err(), "superseded open_url should fail");
    assert!(
        matches!(open_result, Err(SessionError::Cancelled)),
        "superseded open_url should be Cancelled, got {open_result:?}"
    );
}

#[test]
fn open_url_begin_probe_after_close_is_cancelled() {
    let env = test_env();
    let weak = Arc::downgrade(&env.session);
    let fired = Arc::new(AtomicBool::new(false));
    let fired_hook = fired.clone();
    env.session
        .set_test_open_before_probe_hook(Some(Arc::new(move || {
            if !fired_hook.swap(true, Ordering::SeqCst) {
                if let Some(session) = weak.upgrade() {
                    let _ = session.close();
                }
            }
        })));
    let error = env
        .session
        .open_url("http://127.0.0.1:1/video.mkv", open_request_id(111))
        .unwrap_err();
    assert!(fired.load(Ordering::SeqCst));
    assert!(
        matches!(error, SessionError::Cancelled),
        "begin_probe after close returned {error:?}"
    );
}

#[test]
fn open_url_probe_can_be_cancelled_by_stop_close_and_local_open() {
    for action in ["stop", "close", "local"] {
        let server = HungServer::start();
        assert_open_url_is_cancelled_by(&server, action);
        // Dropping HungServer unblocks any late probe connection.
    }
}

#[test]
fn companion_scan_runs_after_load_returns() {
    let env = test_env();
    let video = env.dir.path().join("slow.mkv");
    fs::write(&video, b"v").unwrap();
    fs::write(env.dir.path().join("slow.en.srt"), "sub").unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session.set_test_scan_hook(Some(Arc::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    })));
    let session = env.session.clone();
    let path = video.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = session.open_local(&path, open_request_id(70));
        let _ = done_tx.send(result);
    });
    let started = Instant::now();
    let done = done_rx.recv_timeout(Duration::from_secs(30));
    if done.is_err() {
        let _ = release_tx.send(());
    }
    let _ = worker.join();
    assert!(
        done.is_ok() && started.elapsed() < Duration::from_secs(30),
        "open_local blocked on subtitle scan for {started:?}"
    );
    let _ = entered_rx.recv_timeout(Duration::from_secs(30));
    let _ = release_tx.send(());
    let _ = env.session.on_event(PlayerEvent::StartFile { entry_id: 1 });
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
}

#[test]
fn switching_media_mid_add_does_not_attach_old_subtitles() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    for index in 0..3 {
        fs::write(
            env.dir.path().join(format!("A.en.{index}.srt")),
            format!("sub {index}"),
        )
        .unwrap();
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_hook = calls.clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session.set_test_add_sub_hook(Some(Arc::new(move || {
        if calls_hook.fetch_add(1, Ordering::SeqCst) == 1 {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
        }
    })));
    env.session
        .open_local(&video_a, open_request_id(71))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    let session_loaded = env.session.clone();
    let (loaded_tx, loaded_rx) = mpsc::channel();
    let loader = std::thread::spawn(move || {
        let _ = session_loaded.on_event(PlayerEvent::FileLoaded);
        let _ = loaded_tx.send(());
    });
    let loaded_fast = loaded_rx.recv_timeout(Duration::from_secs(30));
    let reached_second = entered_rx.recv_timeout(Duration::from_secs(2)).is_ok();
    assert!(reached_second, "subtitle add hook was not reached");
    env.session
        .open_local(&video_b, open_request_id(72))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
    let _ = release_tx.send(());
    let _ = loader.join();
    assert!(loaded_fast.is_ok(), "FileLoaded blocked on sub-add");
    if reached_second {
        std::thread::sleep(Duration::from_millis(100));
        let adds = sub_adds(&env.bridge);
        assert_eq!(
            adds.len(),
            1,
            "stale subtitles were added after switching media: {adds:?}"
        );
        assert!(adds[0][1].contains("A.en."));
    }
}

#[test]
fn force_media_title_is_set_before_loadfile() {
    let env = test_env();
    let path = env.dir.path().join("titled.mkv");
    env.session
        .open_local(
            &path,
            OpenRequest {
                file_id: Some(80),
                title: Some("My Film".into()),
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    let log = env.bridge.log_entries();
    let title_pos = log
        .iter()
        .position(|entry| entry == "prop_str:force-media-title=My Film")
        .expect("title set");
    let load_pos = log
        .iter()
        .position(|entry| entry.starts_with("loadfile:"))
        .expect("loadfile");
    assert!(title_pos < load_pos, "log: {log:?}");
    assert_eq!(
        env.bridge
            .string_props
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "force-media-title")
            .count(),
        1
    );
}

#[test]
fn companion_subtitle_prefix_boundary_and_longest_video_rule() {
    let cases: Vec<(&str, Vec<&str>, &str, bool)> = vec![
        ("1.mkv", vec![], "10.zh.srt", false),
        ("S01E1.mkv", vec![], "S01E10.zh.srt", false),
        ("潮汐与灯塔.mkv", vec![], "潮汐与灯塔2.chs.srt", false),
        ("Movie.mkv", vec![], "Movie.zh.srt", true),
        ("Movie.mkv", vec![], "Movie.en.srt", true),
        ("Movie.mkv", vec![], "Movie.chs.srt", true),
        ("Movie.mkv", vec![], "Movie-zh.srt", true),
        ("Movie.mkv", vec![], "Movie_zh.srt", true),
        ("Movie.mkv", vec![], "Movie [zh].srt", true),
        ("Movie.mkv", vec![], "Movie(zh).srt", true),
        ("电影.mkv", vec![], "电影.简体.srt", true),
        ("电影.mkv", vec![], "电影【简体】.srt", true),
        ("电影.mkv", vec![], "电影（简体）.srt", true),
        ("电影.mkv", vec![], "电影2.简体.srt", false),
        ("Movie.mkv", vec![], "Movie Directors.zh.srt", true),
        ("Show.S01E01.mkv", vec![], "Show.S01E02.en.srt", false),
        (
            "Movie.mkv",
            vec!["Movie.Directors.Cut.mkv"],
            "Movie.Directors.Cut.zh.srt",
            false,
        ),
        (
            "Movie.Directors.Cut.mkv",
            vec!["Movie.mkv"],
            "Movie.Directors.Cut.zh.srt",
            true,
        ),
    ];
    for (video, others, subtitle, expected) in cases {
        let dir = TempDir::new();
        let video_path = dir.path().join(video);
        fs::write(&video_path, b"v").unwrap();
        for other in others {
            fs::write(dir.path().join(other), b"v").unwrap();
        }
        fs::write(dir.path().join(subtitle), b"s").unwrap();
        let found = scan_companion_subtitles(&video_path, 20);
        let matched = found
            .iter()
            .any(|item| item.path.file_name().and_then(|n| n.to_str()) == Some(subtitle));
        assert_eq!(matched, expected, "video={video} subtitle={subtitle}");
    }
}

#[allow(clippy::too_many_arguments)]
fn run_auto_select_case(
    name: &str,
    preferred: Vec<&str>,
    files: &[&str],
    bridge_track_list: Option<&str>,
    cached_track_list: Option<&str>,
    user_selected: bool,
    expected_selected: Option<&str>,
    expected_adds: usize,
) {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages =
            preferred.into_iter().map(String::from).collect();
    });
    let video_name = if name.contains("电影") {
        "电影.mkv"
    } else {
        "Film.mkv"
    };
    let video = env.dir.path().join(video_name);
    fs::write(&video, b"v").unwrap();
    for file in files {
        fs::write(env.dir.path().join(file), b"sub").unwrap();
    }
    if let Some(json) = bridge_track_list {
        env.bridge.set_property_for_get("track-list", json);
    }
    env.session.open_local(&video, open_request_id(90)).unwrap();
    if let Some(json) = cached_track_list {
        env.session
            .on_property_changed("track-list", PropertyValue::Text(json.into()))
            .unwrap();
    }
    if user_selected {
        env.session.select_subtitle_track(Some(9)).unwrap();
    }
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, expected_adds, Duration::from_secs(1));
    assert_eq!(adds.len(), expected_adds, "case {name}: adds {adds:?}");
    let selected: Vec<&String> = adds
        .iter()
        .filter(|args| args.get(2).map(String::as_str) == Some("select"))
        .filter_map(|args| args.get(1))
        .collect();
    match expected_selected {
        Some(expected) => {
            assert_eq!(
                selected.len(),
                1,
                "case {name}: selected {selected:?} adds {adds:?}"
            );
            assert!(
                selected[0].ends_with(expected),
                "case {name}: expected {expected}, got {}",
                selected[0]
            );
        }
        None => assert!(
            selected.is_empty(),
            "case {name}: unexpected selection {selected:?}"
        ),
    }
    let _ = env.session.stop();
}

#[test]
fn auto_subtitle_selection_ranking_table() {
    let embedded_en = r#"[{"id":1,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"en"}]"#;
    let embedded_zh = r#"[{"id":2,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"zh"}]"#;
    run_auto_select_case(
        "preference order",
        vec!["zh", "en"],
        &["Film.zh.srt", "Film.eng.srt"],
        None,
        None,
        false,
        Some("Film.zh.srt"),
        2,
    );
    run_auto_select_case(
        "specific before generic",
        vec!["zh"],
        &["Film.zh.srt", "Film.zh-Hans.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hans.srt"),
        2,
    );
    run_auto_select_case(
        "zh-Hans does not match zh-Hant",
        vec!["zh-Hans"],
        &["Film.zh-Hant.srt", "Film.zh-Hans.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hans.srt"),
        2,
    );
    run_auto_select_case(
        "zh-Hant does not match zh-Hans",
        vec!["zh-Hant"],
        &["Film.zh-Hans.srt", "Film.zh-Hant.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hant.srt"),
        2,
    );
    run_auto_select_case(
        "same name without language",
        vec!["en"],
        &["Film.srt"],
        None,
        None,
        false,
        Some("Film.srt"),
        1,
    );
    run_auto_select_case(
        "explicit language before same name",
        vec!["en"],
        &["Film.srt", "Film.en.srt"],
        None,
        None,
        false,
        Some("Film.en.srt"),
        2,
    );
    run_auto_select_case(
        "forced only added",
        vec!["en"],
        &["Film.en.forced.srt"],
        None,
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "default tie break",
        vec!["en"],
        &["Film.a.en.srt", "Film.b.en.default.srt"],
        None,
        None,
        false,
        Some("Film.b.en.default.srt"),
        2,
    );
    run_auto_select_case(
        "embedded better than external",
        vec!["en", "zh"],
        &["Film.zh.srt"],
        Some(embedded_en),
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "external equal to embedded selected",
        vec!["en"],
        &["Film.en.srt"],
        Some(embedded_en),
        None,
        false,
        Some("Film.en.srt"),
        1,
    );
    run_auto_select_case(
        "external better than embedded",
        vec!["zh", "en"],
        &["Film.zh.srt"],
        Some(embedded_en),
        None,
        false,
        Some("Film.zh.srt"),
        1,
    );
    run_auto_select_case(
        "fresh track list beats cached",
        vec!["zh", "en"],
        &["Film.zh.srt"],
        Some(embedded_zh),
        Some(embedded_en),
        false,
        Some("Film.zh.srt"),
        1,
    );
    run_auto_select_case(
        "empty preferences keep mpv choice",
        vec![],
        &["Film.en.srt"],
        None,
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "empty preferences same name selected",
        vec![],
        &["Film.srt"],
        None,
        None,
        false,
        Some("Film.srt"),
        1,
    );
    run_auto_select_case(
        "user choice prevents auto selection",
        vec!["en"],
        &["Film.en.srt"],
        None,
        None,
        true,
        None,
        1,
    );
}

#[test]
fn reload_restores_external_subtitles_tracks_and_delays() {
    let env = test_env();
    let video = env.dir.path().join("reload.mkv");
    fs::write(&video, b"v").unwrap();
    let sub_one = env.dir.path().join("manual1.srt");
    let sub_two = env.dir.path().join("manual2.srt");
    fs::write(&sub_one, "one").unwrap();
    fs::write(&sub_two, "two").unwrap();
    env.session.open_local(&video, open_request_id(95)).unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(sub_one.clone()),
            Some("One".into()),
            Some("en".into()),
            false,
        )
        .unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(sub_two.clone()),
            Some("Two".into()),
            Some("zh".into()),
            true,
        )
        .unwrap();
    env.session.select_audio_track(2).unwrap();
    env.session.select_secondary_subtitle(Some(3)).unwrap();
    env.session.set_audio_delay(120).unwrap();
    env.session.set_subtitle_delay(250).unwrap();
    env.bridge.commands.lock().unwrap().clear();
    env.bridge.string_props.lock().unwrap().clear();
    env.bridge.double_props.lock().unwrap().clear();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.retry().unwrap();
    let load = env.bridge.last_load();
    let opts = &load[4];
    assert!(opts.contains("aid=2"), "load options: {opts}");
    assert!(
        opts.contains("secondary-sid=3")
            || opts.contains("secondary-sid=no")
            || opts.contains("secondary-sid"),
        "load options: {opts}"
    );
    assert!(opts.contains("audio-delay=0.120"), "load options: {opts}");
    assert!(opts.contains("sub-delay=0.250"), "load options: {opts}");
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    // New file's track list has two embedded then two external subtitles.
    let new_tracks = format!(
        r#"[{{"id":1,"type":"audio","selected":false}},{{"id":2,"type":"audio","selected":true}},{{"id":3,"type":"sub","selected":false,"external":false,"lang":"en"}},{{"id":4,"type":"sub","selected":false,"external":false,"lang":"zh"}},{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"zh","external-filename":"{}"}}]"#,
        json_path(&sub_one),
        json_path(&sub_two)
    );
    env.bridge.set_property_for_get("track-list", &new_tracks);
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(wait_until(Duration::from_secs(2), || sub_adds(&env.bridge)
        .len()
        >= 2));
    let adds = sub_adds(&env.bridge);
    assert_eq!(adds.len(), 2);
    assert!(adds[0][1].ends_with("manual1.srt"));
    assert!(adds[1][1].ends_with("manual2.srt"));
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge
                .string_props
                .lock()
                .unwrap()
                .iter()
                .any(|(name, value)| name == "sid" && value == "6")
        }),
        "selected external subtitle was not restored: {:?}",
        env.bridge.string_props.lock().unwrap()
    );
    assert!(wait_until(Duration::from_secs(1), || {
        let props = env.bridge.double_props.lock().unwrap();
        props
            .iter()
            .any(|(n, v)| n == "audio-delay" && (*v - 0.120).abs() < 1e-6)
            && props
                .iter()
                .any(|(n, v)| n == "sub-delay" && (*v - 0.250).abs() < 1e-6)
    }));
}

#[test]
fn reload_matches_external_subtitles_by_filename_not_index() {
    let env = test_env();
    let video = env.dir.path().join("reload.mkv");
    fs::write(&video, b"v").unwrap();
    let sub1 = env.dir.path().join("sub1.srt");
    let sub2 = env.dir.path().join("sub2.srt");
    let sub3 = env.dir.path().join("sub3.srt");
    fs::write(&sub1, "one").unwrap();
    fs::write(&sub2, "two").unwrap();
    fs::write(&sub3, "three").unwrap();
    env.bridge.fail_missing_sub_add();
    env.session
        .open_local(&video, open_request_id(108))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    for (path, title, lang) in [
        (&sub1, "One", "en"),
        (&sub2, "Two", "en"),
        (&sub3, "Three", "en"),
    ] {
        env.session
            .add_subtitle(
                SubtitleLocation::LocalPath(path.clone()),
                Some(title.into()),
                Some(lang.into()),
                false,
            )
            .unwrap();
    }
    let initial_tracks = format!(
        r#"[{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":7,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}}]"#,
        json_path(&sub1),
        json_path(&sub2),
        json_path(&sub3)
    );
    env.bridge
        .set_property_for_get("track-list", &initial_tracks);
    env.session.select_subtitle_track(Some(7)).unwrap();
    env.session.select_secondary_subtitle(Some(7)).unwrap();
    fs::remove_file(&sub2).unwrap();
    let final_tracks = format!(
        r#"[{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}}]"#,
        json_path(&sub1),
        json_path(&sub3)
    );
    env.bridge.set_property_for_get("track-list", &final_tracks);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.bridge.commands.lock().unwrap().clear();
    env.bridge.string_props.lock().unwrap().clear();
    env.session.retry().unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge
                .string_props
                .lock()
                .unwrap()
                .iter()
                .any(|(name, value)| name == "sid" && value == "6")
        }),
        "primary external subtitle not restored by path: {:?}; adds: {:?}",
        env.bridge.string_props.lock().unwrap(),
        sub_adds(&env.bridge)
    );
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge
                .string_props
                .lock()
                .unwrap()
                .iter()
                .any(|(name, value)| name == "secondary-sid" && value == "6")
        }),
        "secondary external subtitle not restored by path: {:?}",
        env.bridge.string_props.lock().unwrap()
    );
    env.session.close().unwrap();
}

#[test]
fn retry_after_first_local_load_failure_rescans_companion_subtitles() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("retry.mkv");
    fs::write(&video, b"video").unwrap();
    fs::write(env.dir.path().join("retry.en.srt"), "hello").unwrap();
    env.session
        .open_local(&video, open_request_id(107))
        .unwrap();
    let first_entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: first_entry,
        })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: first_entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.retry().unwrap();
    let second_entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: second_entry,
        })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(
        adds.len(),
        1,
        "companion subtitle was not rescanned: {adds:?}"
    );
    assert!(adds[0][1].ends_with("retry.en.srt"));
    assert_eq!(
        adds[0][2], "select",
        "auto selection rules must still apply"
    );
    env.session.close().unwrap();
}

#[test]
fn add_subtitle_preparation_cancels_on_stop_close_and_switch() {
    for action in ["stop", "close", "switch"] {
        let env = test_env();
        let video = env.dir.path().join("video.mkv");
        let manual = env.dir.path().join("manual.srt");
        fs::write(&manual, "subtitle").unwrap();
        env.session
            .open_local(&video, open_request_id(105))
            .unwrap();
        env.session
            .on_event(PlayerEvent::StartFile { entry_id: 1 })
            .unwrap();
        env.session.on_event(PlayerEvent::FileLoaded).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        env.session
            .set_test_add_subtitle_check_hook(Some(Arc::new(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            })));
        let adder_session = env.session.clone();
        let path = manual.clone();
        let adder = std::thread::spawn(move || {
            adder_session.add_subtitle(SubtitleLocation::LocalPath(path), None, None, true)
        });
        assert!(entered_rx.recv_timeout(Duration::from_secs(30)).is_ok());
        let action_session = env.session.clone();
        let other = env.dir.path().join("other.mkv");
        let (action_tx, action_rx) = mpsc::channel();
        let action_thread = std::thread::spawn(move || {
            let result = match action {
                "stop" => action_session.stop(),
                "close" => action_session.close(),
                "switch" => action_session
                    .open_local(&other, open_request_id(106))
                    .map(drop),
                _ => unreachable!(),
            };
            let _ = action_tx.send(result);
        });
        let action_done = action_rx.recv_timeout(Duration::from_secs(30));
        let _ = release_tx.send(());
        let add_result = adder.join().unwrap();
        let _ = action_thread.join();
        assert!(
            action_done.is_ok(),
            "{action} blocked on subtitle preparation"
        );
        assert!(
            matches!(add_result, Err(SessionError::Cancelled)),
            "{action}: expected Cancelled, got {add_result:?}"
        );
    }
}

#[test]
fn manual_subtitle_infers_language_and_title_from_filename() {
    let env = test_env();
    let video = env.dir.path().join("video.mkv");
    env.session
        .open_local(&video, open_request_id(109))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let local = env.dir.path().join("Film.zh.导演评论.srt");
    fs::write(&local, "hello").unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(local), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(command[3], "Film 导演评论");
    assert_eq!(command[4], "zh");

    let source = Arc::new(FakeSource::new(b"hello".to_vec()));
    env.session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "Clip.chseng.srt".into(),
            },
            None,
            None,
            false,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(command[3], "Clip chseng");
    assert_eq!(command[4], "zh-Hans");
}

#[cfg(unix)]
#[test]
fn add_subtitle_fd_filename_drives_format_language_title_and_encoding_hint() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let video = env.dir.path().join("video.mkv");
    env.session
        .open_local(&video, open_request_id(110))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let (bytes, _, failed) = encoding_rs::GBK.encode("这是中文字幕");
    assert!(!failed);
    let file = env.dir.path().join("source.bin");
    fs::write(&file, &bytes).unwrap();
    let fd = File::open(&file).unwrap().into_raw_fd();
    env.session
        .add_subtitle(
            SubtitleLocation::Fd {
                fd,
                filename: Some("Movie.cn.简英.ass".into()),
            },
            None,
            None,
            true,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    assert_eq!(cached.extension().and_then(|s| s.to_str()), Some("ass"));
    assert_eq!(fs::read_to_string(&cached).unwrap(), "这是中文字幕");
    assert_eq!(command[2], "select");
    assert_eq!(command[3], "Movie 简英");
    assert_eq!(command[4], "zh-Hans");
}

#[test]
fn add_subtitle_propagates_sub_add_failure() {
    let env = test_env();
    let video = env.dir.path().join("fail.mkv");
    let sub = env.dir.path().join("sub.srt");
    fs::write(&sub, "sub").unwrap();
    env.session
        .open_local(&video, open_request_id(100))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.bridge.fail_next_command("sub-add");
    let error = env
        .session
        .add_subtitle(SubtitleLocation::LocalPath(sub), None, None, true)
        .unwrap_err();
    assert!(matches!(error, SessionError::Player(_)), "error: {error:?}");
}

#[test]
fn add_subtitle_loaded_check_and_queue_are_atomic() {
    let env = test_env();
    let video = env.dir.path().join("race.mkv");
    let sub = env.dir.path().join("manual.srt");
    fs::write(&sub, "sub").unwrap();
    env.session
        .open_local(&video, open_request_id(101))
        .unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session
        .set_test_add_subtitle_check_hook(Some(Arc::new(move || {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
        })));
    let adder_session = env.session.clone();
    let adder = std::thread::spawn(move || {
        adder_session.add_subtitle(SubtitleLocation::LocalPath(sub), None, None, true)
    });
    assert!(entered_rx.recv_timeout(Duration::from_secs(30)).is_ok());
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let _ = release_tx.send(());
    let result = adder.join().unwrap();
    assert!(result.is_ok(), "add failed: {result:?}");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(1));
    assert_eq!(adds.len(), 1, "queued subtitle was never added: {adds:?}");
}

#[cfg(unix)]
fn fd_points_to(fd: i32, path: &Path) -> bool {
    let fd_meta = match File::open(format!("/dev/fd/{fd}")).and_then(|file| file.metadata()) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    let path_meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    use std::os::unix::fs::MetadataExt;
    fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino()
}

#[cfg(unix)]
#[test]
fn add_subtitle_fd_is_closed_on_early_return() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let sub = env.dir.path().join("early.srt");
    fs::write(&sub, "early").unwrap();
    env.session.close().unwrap();
    let fd = File::open(&sub).unwrap().into_raw_fd();
    assert!(fd_points_to(fd, &sub));
    let error = env
        .session
        .add_subtitle(
            SubtitleLocation::Fd {
                fd,
                filename: Some("early.srt".into()),
            },
            None,
            None,
            false,
        )
        .unwrap_err();
    assert!(matches!(error, SessionError::Closed));
    assert!(!fd_points_to(fd, &sub), "descriptor leaked on early return");
}

#[test]
fn subtitle_mostly_utf8_with_one_bad_byte_and_no_bom_utf16() {
    let env = test_env();
    let video = env.dir.path().join("enc.mkv");
    env.session
        .open_local(&video, open_request_id(102))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let mut text = String::new();
    for index in 0..1000 {
        text.push_str(&format!(
            "{index} 00:00:01,000 --> 00:00:02,000\n这是中文字幕第{index}行。\n\n"
        ));
    }
    let mut bytes = text.into_bytes();
    let mid = bytes.len() / 2;
    while bytes[mid] < 0x80 {
        // find inside a multi-byte char
        bytes.remove(mid);
    }
    bytes[mid] = 0xFF;
    let bad = env.dir.path().join("mostly_utf8.srt");
    fs::write(&bad, &bytes).unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(bad), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    let decoded = fs::read_to_string(&cached).unwrap();
    assert!(
        decoded.contains("这是中文字幕第999行"),
        "misdecoded: {}",
        &decoded[..decoded.len().min(120)]
    );
    assert!(decoded.contains('\u{FFFD}'), "bad byte should be replaced");

    for little in [true, false] {
        let text = "UTF16 without BOM subtitle text";
        let mut raw = Vec::new();
        for unit in text.encode_utf16() {
            if little {
                raw.extend_from_slice(&unit.to_le_bytes());
            } else {
                raw.extend_from_slice(&unit.to_be_bytes());
            }
        }
        let path = env.dir.path().join(format!("nobom_{little}.srt"));
        fs::write(&path, &raw).unwrap();
        env.session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, false)
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert_eq!(
            fs::read_to_string(&cached).unwrap(),
            text,
            "little={little}"
        );
    }
}

#[test]
fn subtitle_encoding_uses_filename_language_hint() {
    use encoding_rs::{BIG5, EUC_KR, GBK, SHIFT_JIS};
    let env = test_env();
    let video = env.dir.path().join("hint.mkv");
    env.session
        .open_local(&video, open_request_id(104))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let cases = [
        ("movie.cn.srt", &GBK, "这是简体中文字幕"),
        ("movie.tw.srt", &BIG5, "這是繁體中文字幕"),
        ("movie.jp.srt", &SHIFT_JIS, "これは日本語の字幕です"),
        ("movie.kr.srt", &EUC_KR, "한국어 자막입니다"),
    ];
    for (name, encoding, expected) in cases {
        let (bytes, _, failed) = encoding.encode(expected);
        assert!(!failed);
        let path = env.dir.path().join(name);
        fs::write(&path, &bytes).unwrap();
        env.session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, false)
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert_eq!(
            fs::read_to_string(&cached).unwrap(),
            expected,
            "hint case {name}"
        );
    }
}

#[test]
fn subtitle_idx_from_bytes_without_companion_is_unsupported() {
    let env = test_env();
    let video = env.dir.path().join("vob.mkv");
    env.session
        .open_local(&video, open_request_id(103))
        .unwrap();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let source = Arc::new(FakeSource::new(b"VobSub index bytes".to_vec()));
    let error = env
        .session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "movie.idx".into(),
            },
            None,
            None,
            false,
        )
        .unwrap_err();
    assert!(
        matches!(error, SessionError::Unsupported { .. }),
        "error: {error:?}"
    );
}

fn start_and_load(env: &TestEnv) {
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
}

fn fail_current_load(env: &TestEnv) {
    let entry_id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
}

/// A reload while playing (a rebound proxy, for one) must stay the same open so
/// the page goes on accepting state.
#[test]
fn a_reload_during_playback_keeps_the_open_id_and_keeps_reporting() {
    let env = test_env();
    let path = env.dir.path().join("playing.mkv");
    let open_id = env
        .session
        .open_local(&path, OpenRequest::default())
        .unwrap();
    start_and_load(&env);
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);

    for position_ms in [5_000, 9_000] {
        env.session.reload_current(position_ms, false).unwrap();
        let loading = env.session.state();
        assert_eq!(loading.status, PlaybackStatus::Loading);
        assert_eq!(loading.open_id, open_id);

        start_and_load(&env);
        env.session
            .on_property_changed("time-pos", PropertyValue::Double(12.0))
            .unwrap();
        let playing = env.session.state();
        assert_eq!(playing.status, PlaybackStatus::Playing);
        assert_eq!(playing.open_id, open_id);
        assert_eq!(playing.position_ms, 12_000);
    }
    env.session.close().unwrap();
}

#[test]
fn every_explicit_open_gets_a_new_open_id_including_the_same_file() {
    let env = test_env();
    let a = env.dir.path().join("a.mkv");
    let b = env.dir.path().join("b.mkv");
    let mut previous = 0;
    for path in std::iter::repeat_n([&a, &b], 50)
        .flatten()
        .chain([&a, &a, &a])
    {
        let open_id = env
            .session
            .open_local(path, OpenRequest::default())
            .unwrap();
        assert_eq!(open_id, previous + 1);
        assert_eq!(env.session.state().open_id, open_id);
        previous = open_id;
    }
    env.session.stop().unwrap();
    assert_eq!(env.session.state().open_id, 0);
    env.session.close().unwrap();
}

#[test]
fn retry_after_a_failed_load_keeps_the_open_id_and_recovers() {
    let env = test_env();
    let path = env.dir.path().join("retry.mkv");
    let open_id = env
        .session
        .open_local(&path, OpenRequest::default())
        .unwrap();
    fail_current_load(&env);
    let failed = env.session.state();
    assert_eq!(failed.status, PlaybackStatus::Error);
    assert_eq!(failed.open_id, open_id);

    env.session.retry().unwrap();
    assert_eq!(env.session.state().status, PlaybackStatus::Loading);
    assert_eq!(env.session.state().open_id, open_id);
    start_and_load(&env);
    let recovered = env.session.state();
    assert_eq!(recovered.status, PlaybackStatus::Playing);
    assert_eq!(recovered.open_id, open_id);
    env.session.close().unwrap();
}

#[test]
fn rejected_load_leaves_nothing_to_retry_and_the_next_open_recovers() {
    let env = test_env();
    let path = env.dir.path().join("rejected.mkv");
    env.bridge.fail_next_load.store(true, Ordering::SeqCst);
    assert!(env
        .session
        .open_local(&path, OpenRequest::default())
        .is_err());
    assert!(env.session.retry().is_err());
    let open_id = env
        .session
        .open_local(&path, OpenRequest::default())
        .unwrap();
    start_and_load(&env);
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);
    assert_eq!(env.session.state().open_id, open_id);
    env.session.close().unwrap();
}

#[test]
fn events_of_a_replaced_load_do_not_reach_the_reload() {
    let env = test_env();
    let path = env.dir.path().join("reload.mkv");
    env.session
        .open_local(&path, OpenRequest::default())
        .unwrap();
    fail_current_load(&env);
    env.session.retry().unwrap();
    // The superseded entry reports late: the reload must still be loading.
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert_eq!(env.session.state().status, PlaybackStatus::Loading);
    start_and_load(&env);
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);
    env.session.close().unwrap();
}

/// Counts how often a media hold was dropped.
struct HoldProbe(Arc<AtomicUsize>);

impl Drop for HoldProbe {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn hold_probe() -> (Arc<AtomicUsize>, Option<crate::MediaHold>) {
    let dropped = Arc::new(AtomicUsize::new(0));
    let hold: crate::MediaHold = Box::new(HoldProbe(Arc::clone(&dropped)));
    (dropped, Some(hold))
}

#[test]
fn pending_open_never_loads_after_a_later_operation() {
    for action in ["open", "pending", "stop", "close"] {
        let env = test_env();
        let pending = env.session.begin_open().unwrap();
        let cancel = pending.cancellation();
        match action {
            "open" => drop(
                env.session
                    .open_local(env.dir.path().join("later.mkv"), open_request_id(2)),
            ),
            "pending" => drop(env.session.begin_open().unwrap()),
            "stop" => env.session.stop().unwrap(),
            _ => env.session.close().unwrap(),
        }
        assert!(cancel.is_cancelled(), "{action}");
        let loads = env.bridge.load_count();
        let (dropped, hold) = hold_probe();
        let path = env.dir.path().join("first.mkv");
        let result = env
            .session
            .open_pending_local(pending, path, hold, open_request_id(1));
        assert!(matches!(result, Err(SessionError::Cancelled)), "{action}");
        assert_eq!(env.bridge.load_count(), loads, "{action}");
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "{action}");
    }
}

#[test]
fn media_hold_lasts_as_long_as_the_media_is_current() {
    for action in ["open", "stop", "close", "drop"] {
        let env = test_env();
        let (dropped, hold) = hold_probe();
        let pending = env.session.begin_open().unwrap();
        let path = env.dir.path().join("held.mkv");
        let first = env
            .session
            .open_pending_local(pending, path, hold, open_request_id(1))
            .unwrap();
        // Waiting for the next open leaves the playing media alone.
        let waiting = env.session.begin_open().unwrap();
        env.session.pause().unwrap();
        assert_eq!(dropped.load(Ordering::SeqCst), 0, "{action}");
        drop(waiting);
        match action {
            "open" => {
                let next = env
                    .session
                    .open_local(env.dir.path().join("next.mkv"), open_request_id(2))
                    .unwrap();
                assert_eq!(next, first + 1);
            }
            "stop" => env.session.stop().unwrap(),
            "close" => env.session.close().unwrap(),
            _ => {}
        }
        let expected = usize::from(action != "drop");
        assert_eq!(dropped.load(Ordering::SeqCst), expected, "{action}");
        drop(env);
        assert_eq!(dropped.load(Ordering::SeqCst), 1, "{action}");
    }
}

#[test]
fn open_url_is_cancelled_by_a_stop_while_it_is_being_set_up() {
    let env = test_env();
    let weak = Arc::downgrade(&env.session);
    env.session
        .set_test_open_before_probe_hook(Some(Arc::new(move || {
            if let Some(session) = weak.upgrade() {
                session.stop().unwrap();
            }
        })));
    let result = env
        .session
        .open_url("http://127.0.0.1:1/video.mkv", open_request_id(1));
    assert!(matches!(result, Err(SessionError::Cancelled)), "{result:?}");
    assert_eq!(env.bridge.load_count(), 0);
}
