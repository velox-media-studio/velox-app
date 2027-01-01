use super::*;
use crate::core::bridge::FENCE_PROPERTY;

pub(super) static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

pub(super) struct TempDir {
    pub(super) path: PathBuf,
}

impl TempDir {
    pub(super) fn new() -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path =
            std::env::temp_dir().join(format!("velox-session-test-{}-{}", std::process::id(), id));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Thread counts cover the whole process, so a test that looks at them runs
/// by itself in a child. Returns true inside that child, where the test body
/// should run; the parent returns false once the child has passed.
pub(super) fn alone(module: &str, name: &str) -> bool {
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    let test = format!("{module}::{name}");
    if std::env::var("VELOX_TEST_ALONE").is_ok_and(|running| running == test) {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &test, "--test-threads=1", "--nocapture"])
        .env("VELOX_TEST_ALONE", &test)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && report.contains("1 passed"),
        "{test} failed by itself:\n{report}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

/// Every descriptor the process holds, sockets included.
pub(super) fn process_descriptor_count() -> usize {
    fs::read_dir("/dev/fd").map_or(0, Iterator::count)
}

pub(super) fn process_thread_count() -> usize {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = fs::read_dir("/proc/self/task") {
            let count = entries.count();
            if count > 0 {
                return count;
            }
        }
    }
    let output = std::process::Command::new("ps")
        .args(["-M", "-p", &std::process::id().to_string()])
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .skip(1)
            .filter(|line| !line.trim().is_empty())
            .count(),
        Err(_) => 0,
    }
}

pub(super) fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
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
pub(super) fn open_fd_count_for_path(path: &Path) -> usize {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = fs::metadata(path) else {
        return 0;
    };
    let (dev, ino) = (meta.dev(), meta.ino());
    fs::read_dir("/dev/fd")
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                        return false;
                    };
                    if name.parse::<i32>().is_err() {
                        return false;
                    }
                    File::open(format!("/dev/fd/{name}"))
                        .and_then(|file| file.metadata())
                        .map(|meta| meta.dev() == dev && meta.ino() == ino)
                        .unwrap_or(false)
                })
                .count()
        })
        .unwrap_or(0)
}

#[cfg(unix)]
pub(super) fn fd_count_for_path(path: &Path) -> usize {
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

pub(super) type LoadHook = Arc<dyn Fn(i64) + Send + Sync>;

pub(super) type StringPropertyHook = Arc<dyn Fn(&str, &str) + Send + Sync>;

pub(super) struct FakeBridge {
    pub(super) loads: Mutex<Vec<Vec<String>>>,
    pub(super) commands: Mutex<Vec<Vec<String>>>,
    pub(super) string_props: Mutex<Vec<(String, String)>>,
    pub(super) bool_props: Mutex<Vec<(String, bool)>>,
    pub(super) double_props: Mutex<Vec<(String, f64)>>,
    pub(super) properties: Mutex<std::collections::HashMap<String, String>>,
    pub(super) log: Mutex<Vec<String>>,
    pub(super) fail_next_command: Mutex<Option<String>>,
    pub(super) fail_next_load: AtomicBool,
    /// An option value the player does not know.
    pub(super) refused_option: Mutex<Option<String>>,
    pub(super) load_hook: Mutex<Option<LoadHook>>,
    pub(super) string_property_hook: Mutex<Option<StringPropertyHook>>,
    pub(super) fail_missing_sub_add: AtomicBool,
    pub(super) next_entry: AtomicI64,
    pub(super) last_entry: AtomicI64,
    /// The entry reported as started and not yet as ended.
    started: Mutex<Option<i64>>,
    /// Where the events the player sends by itself go.
    pub(super) events: Mutex<std::sync::Weak<PlayerSession>>,
}

impl FakeBridge {
    /// Lets the fake answer on its own, as mpv does, for `session`.
    pub(super) fn connect(&self, session: &Arc<PlayerSession>) {
        *self.events.lock().unwrap() = Arc::downgrade(session);
    }

    fn session(&self) -> Option<Arc<PlayerSession>> {
        self.events.lock().unwrap().upgrade()
    }

    /// Ends the started entry, as mpv does on a stop or a replacing load.
    fn end_started(&self) {
        let ended = self.started.lock().unwrap().take();
        if let (Some(entry_id), Some(session)) = (ended, self.session()) {
            let _ = session.on_event(PlayerEvent::EndFile {
                entry_id,
                reason: EndFileReason::Stop,
                error_code: 0,
            });
        }
    }

    pub(super) fn new() -> Self {
        Self {
            events: Mutex::new(std::sync::Weak::new()),
            refused_option: Mutex::new(None),
            loads: Mutex::new(Vec::new()),
            commands: Mutex::new(Vec::new()),
            string_props: Mutex::new(Vec::new()),
            bool_props: Mutex::new(Vec::new()),
            double_props: Mutex::new(Vec::new()),
            properties: Mutex::new(std::collections::HashMap::new()),
            log: Mutex::new(Vec::new()),
            fail_next_command: Mutex::new(None),
            fail_next_load: AtomicBool::new(false),
            load_hook: Mutex::new(None),
            string_property_hook: Mutex::new(None),
            fail_missing_sub_add: AtomicBool::new(false),
            next_entry: AtomicI64::new(1),
            last_entry: AtomicI64::new(0),
            started: Mutex::new(None),
        }
    }

    pub(super) fn last_load(&self) -> Vec<String> {
        self.loads
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    pub(super) fn load_count(&self) -> usize {
        self.loads.lock().unwrap().len()
    }

    pub(super) fn commands(&self) -> Vec<Vec<String>> {
        self.commands.lock().unwrap().clone()
    }

    pub(super) fn last_entry_id(&self) -> i64 {
        self.last_entry.load(Ordering::SeqCst)
    }

    pub(super) fn set_property_for_get(&self, name: &str, value: &str) {
        self.properties
            .lock()
            .unwrap()
            .insert(name.into(), value.into());
    }

    pub(super) fn set_load_hook(&self, hook: impl Fn(i64) + Send + Sync + 'static) {
        *self.load_hook.lock().unwrap() = Some(Arc::new(hook));
    }

    pub(super) fn set_string_property_hook(
        &self,
        hook: impl Fn(&str, &str) + Send + Sync + 'static,
    ) {
        *self.string_property_hook.lock().unwrap() = Some(Arc::new(hook));
    }

    pub(super) fn clear_string_property_hook(&self) {
        *self.string_property_hook.lock().unwrap() = None;
    }

    pub(super) fn fail_missing_sub_add(&self) {
        self.fail_missing_sub_add.store(true, Ordering::SeqCst);
    }

    pub(super) fn fail_next_command(&self, command: &str) {
        *self.fail_next_command.lock().unwrap() = Some(command.into());
    }

    pub(super) fn fail_next_load(&self) {
        self.fail_next_load.store(true, Ordering::SeqCst);
    }

    pub(super) fn log_entries(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    #[cfg(unix)]
    pub(super) fn close_storage(&self) {}

    #[cfg(not(unix))]
    pub(super) fn close_storage(&self) {}
}

impl MpvBridge for FakeBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("option:{name}={value}"));
        let refused = self.refused_option.lock().unwrap();
        if refused.as_deref().is_some_and(|word| value.contains(word)) {
            return Err(format!("unknown value for {name}"));
        }
        Ok(())
    }
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        if name == FENCE_PROPERTY {
            if let Some(session) = self.session() {
                let _ = session.on_property_changed(name, PropertyValue::Text(value.into()));
            }
        }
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
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_bool:{name}={value}"));
        self.bool_props.lock().unwrap().push((name.into(), value));
        Ok(())
    }
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        self.log
            .lock()
            .unwrap()
            .push(format!("prop_double:{name}={value}"));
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
            self.end_started();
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
        self.log.lock().unwrap().push("initialize".into());
        Ok(())
    }
    fn observe_property(&self, name: &str, _format: PropertyFormat) -> Result<(), String> {
        self.log.lock().unwrap().push(format!("observe:{name}"));
        Ok(())
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        if self.fail_next_load.swap(false, Ordering::SeqCst) {
            return Err("simulated load failure".into());
        }
        self.end_started();
        self.close_storage();

        // Like the real player, report the start and leave the descriptor open.
        let reads_descriptor = args.get(1).is_some_and(|url| url.starts_with("fd://"));
        let id = self.next_entry.fetch_add(1, Ordering::SeqCst);
        if let Some(session) = self.session().filter(|_| reads_descriptor) {
            *self.started.lock().unwrap() = Some(id);
            let _ = session.on_event(PlayerEvent::StartFile { entry_id: id });
        }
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
        let properties = self.properties.lock().unwrap();
        if let Some(value) = properties.get(name) {
            return Ok(Some(value.clone()));
        }
        if name == "time-pos" {
            return Ok(Some("0".to_string()));
        }
        Ok(None)
    }
}

impl Drop for FakeBridge {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.close_storage();
    }
}

pub(super) struct NoopListener;

impl PlayerListener for NoopListener {
    fn on_state_changed(&self, _state: &PlayerState) {}
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

pub(super) struct RecordingStore {
    pub(super) inner: InMemoryProgressStore,
    pub(super) saves: Mutex<Vec<ProgressSample>>,
}

impl RecordingStore {
    pub(super) fn new() -> Self {
        Self {
            inner: InMemoryProgressStore::new(),
            saves: Mutex::new(Vec::new()),
        }
    }
    pub(super) fn seed(&self, file_id: u64, position_ms: u64) {
        self.inner
            .save(&ProgressSample {
                file_id,
                position_ms,
                duration_ms: Some(100_000),
                completed: false,
                urgent: false,
            })
            .unwrap();
    }
    pub(super) fn saves(&self) -> Vec<ProgressSample> {
        self.saves.lock().unwrap().clone()
    }
    pub(super) fn len(&self) -> usize {
        self.saves.lock().unwrap().len()
    }
    pub(super) fn wait_len(&self, expected: usize, timeout: Duration) -> bool {
        wait_until(timeout, || self.saves.lock().unwrap().len() >= expected)
    }
}

impl ProgressStore for RecordingStore {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        self.inner.resume_position(file_id)
    }
    fn resume_details(&self, file_id: u64) -> Option<(u64, Option<u64>)> {
        self.inner.resume_details(file_id)
    }
    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        self.saves.lock().unwrap().push(sample.clone());
        self.inner.save(sample)
    }
}

pub(super) struct ControlledStore {
    pub(super) saves: Mutex<Vec<ProgressSample>>,
    pub(super) positions: Mutex<std::collections::HashMap<u64, u64>>,
    pub(super) gate: Mutex<GateState>,
    pub(super) cv: Condvar,
    pub(super) attempts: AtomicUsize,
    pub(super) fail: AtomicBool,
}

pub(super) struct GateState {
    pub(super) block_next: bool,
    pub(super) blocked: bool,
    pub(super) released: bool,
}

impl ControlledStore {
    pub(super) fn new() -> Self {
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
    pub(super) fn block_next(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.block_next = true;
        gate.blocked = false;
        gate.released = false;
    }
    pub(super) fn wait_blocked(&self, timeout: Duration) -> bool {
        wait_until(timeout, || self.gate.lock().unwrap().blocked)
    }
    pub(super) fn release(&self) {
        let mut gate = self.gate.lock().unwrap();
        gate.released = true;
        self.cv.notify_all();
    }
    pub(super) fn saves(&self) -> Vec<ProgressSample> {
        self.saves.lock().unwrap().clone()
    }
    pub(super) fn seed(&self, file_id: u64, position_ms: u64) {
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

pub(super) struct TestEnv {
    pub(super) session: Arc<PlayerSession>,
    pub(super) bridge: Arc<FakeBridge>,
    pub(super) store: Arc<RecordingStore>,
    pub(super) clock: Arc<ManualClock>,
    pub(super) dir: TempDir,
}

pub(super) fn test_env() -> TestEnv {
    test_env_with(|_| {})
}

pub(super) fn test_env_with(configure: impl FnOnce(&mut SessionOptions)) -> TestEnv {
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
    bridge.connect(&session);
    TestEnv {
        session,
        bridge,
        store,
        clock,
        dir,
    }
}

pub(super) fn env_with_store(
    dir: &TempDir,
    store: Arc<ControlledStore>,
) -> (Arc<PlayerSession>, Arc<FakeBridge>) {
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store;
    options.clock = Arc::new(ManualClock::new());
    let bridge = Arc::new(FakeBridge::new());
    let session =
        PlayerSession::with_options(bridge.clone(), Arc::new(NoopListener), options).unwrap();
    bridge.connect(&session);
    (session, bridge)
}

pub(super) fn wait_for_load(bridge: &FakeBridge, before: usize, name: &str) -> i64 {
    assert!(
        wait_until(Duration::from_secs(2), || {
            bridge.load_count() > before
                && bridge
                    .last_load()
                    .get(1)
                    .is_some_and(|url| url.ends_with(name))
        }),
        "load for {name} never happened: {:?}",
        bridge.last_load()
    );
    bridge.last_entry_id()
}

pub(super) fn open_local_path_started(env: &TestEnv, path: &Path, request: OpenRequest) -> i64 {
    let before = env.bridge.load_count();
    env.session.open_local(path, request).unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge.load_count() > before
        }),
        "local open never loaded {}: {:?}",
        path.display(),
        env.bridge.last_load()
    );
    env.bridge.last_entry_id()
}

pub(super) fn open_local_path_ready(env: &TestEnv, path: &Path, request: OpenRequest) -> i64 {
    let entry = open_local_path_started(env, path, request);
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    entry
}

pub(super) fn open_local_ready(env: &TestEnv, name: &str, request: OpenRequest) -> i64 {
    let before = env.bridge.load_count();
    env.session
        .open_local(env.dir.path().join(name), request)
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge.load_count() > before
                && env
                    .bridge
                    .last_load()
                    .get(1)
                    .is_some_and(|url| url.ends_with(name))
        }),
        "local open never loaded {name}: {:?}",
        env.bridge.last_load()
    );
    // Events for a load are ignored until its reply is in.
    env.session.test_wait_player_quiet();
    let id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    id
}

pub(super) fn last_double(bridge: &FakeBridge, name: &str) -> Option<f64> {
    bridge
        .double_props
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| *value)
}

pub(super) fn wait_double(
    bridge: &FakeBridge,
    name: &str,
    timeout: Duration,
    predicate: impl Fn(f64) -> bool,
) -> Option<f64> {
    wait_until(timeout, || {
        last_double(bridge, name).is_some_and(&predicate)
    });
    last_double(bridge, name)
}

pub(super) fn last_bool(bridge: &FakeBridge, name: &str) -> Option<bool> {
    bridge
        .bool_props
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| *value)
}

pub(super) fn wait_bool(
    bridge: &FakeBridge,
    name: &str,
    timeout: Duration,
    predicate: impl Fn(bool) -> bool,
) -> Option<bool> {
    wait_until(timeout, || last_bool(bridge, name).is_some_and(&predicate));
    last_bool(bridge, name)
}

pub(super) fn record_property(bridge: &FakeBridge, name: &str, value: &PropertyValue) {
    let text = match value {
        PropertyValue::Flag(flag) => Some(if *flag { "yes" } else { "no" }.to_string()),
        PropertyValue::Int64(number) => Some(number.to_string()),
        PropertyValue::Double(number) => Some(format!("{number}")),
        PropertyValue::Text(text) => Some(text.clone()),
        PropertyValue::Unavailable => None,
    };
    if let Some(text) = text {
        bridge.set_property_for_get(name, &text);
    }
}

pub(super) fn notify_property(
    env: &TestEnv,
    name: &str,
    value: PropertyValue,
) -> Result<(), SessionError> {
    record_property(&env.bridge, name, &value);
    env.session.on_property_changed(name, value)
}

pub(super) fn send_seek(env: &TestEnv) {
    env.bridge.set_property_for_get("seeking", "yes");
    env.session.on_event(PlayerEvent::Seek).unwrap();
}

pub(super) fn send_restart(env: &TestEnv) {
    env.bridge.set_property_for_get("seeking", "no");
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
}

pub(super) fn set_duration(env: &TestEnv, seconds: f64) {
    env.bridge
        .set_property_for_get("duration", &format!("{seconds}"));
    env.session
        .on_property_changed("duration", PropertyValue::Double(seconds))
        .unwrap();
}

pub(super) fn set_time_pos(env: &TestEnv, seconds: f64) {
    env.bridge
        .set_property_for_get("time-pos", &format!("{seconds}"));
    env.session
        .on_property_changed("time-pos", PropertyValue::Double(seconds))
        .unwrap();
}

pub(super) fn set_buffered(env: &TestEnv, seconds: f64) {
    env.bridge
        .set_property_for_get("demuxer-cache-time", &format!("{seconds}"));
    env.session
        .on_property_changed("demuxer-cache-time", PropertyValue::Double(seconds))
        .unwrap();
}

#[derive(Clone, Copy)]
pub(super) enum FailKind {
    Unreachable,
    Unauthorized,
}

pub(super) enum FailPlan {
    Healthy,
    Always(FailKind),
    Sequence(VecDeque<FailKind>),
}

pub(super) struct FakeSourceState {
    pub(super) plan: Mutex<FailPlan>,
    pub(super) calls: AtomicUsize,
}

#[derive(Clone)]
pub(super) struct FakeSource {
    pub(super) data: Bytes,
    pub(super) state: Arc<FakeSourceState>,
}

impl FakeSource {
    pub(super) fn new(data: impl Into<Bytes>) -> Self {
        Self {
            data: data.into(),
            state: Arc::new(FakeSourceState {
                plan: Mutex::new(FailPlan::Healthy),
                calls: AtomicUsize::new(0),
            }),
        }
    }
    pub(super) fn fail_always(&self, kind: FailKind) {
        *self.state.plan.lock().unwrap() = FailPlan::Always(kind);
    }
    pub(super) fn fail_sequence(&self, kinds: impl IntoIterator<Item = FailKind>) {
        *self.state.plan.lock().unwrap() = FailPlan::Sequence(kinds.into_iter().collect());
    }
    pub(super) fn set_healthy(&self) {
        *self.state.plan.lock().unwrap() = FailPlan::Healthy;
    }
    pub(super) fn calls(&self) -> usize {
        self.state.calls.load(Ordering::SeqCst)
    }
}

pub(super) fn fail_error(kind: FailKind) -> ProtocolError {
    match kind {
        FailKind::Unreachable => ProtocolError::Unreachable("source offline".into()),
        FailKind::Unauthorized => ProtocolError::Unauthorized,
    }
}

impl MediaSource for FakeSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        None
    }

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

pub(super) fn proxy_http_get(url: &str, range: Option<&str>) -> std::io::Result<(String, Vec<u8>)> {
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

pub(super) fn open_source_ready(
    env: &TestEnv,
    source: Arc<dyn MediaSource>,
    name: &str,
    request: OpenRequest,
) -> i64 {
    let before = env.bridge.load_count();
    env.session.open_source(source, name, request).unwrap();
    assert!(
        wait_until(Duration::from_secs(2), || env.bridge.load_count() > before),
        "source open never loaded {name}"
    );
    // Events for a load are ignored until its reply is in.
    env.session.test_wait_player_quiet();
    let id = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: id })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    id
}

pub(super) fn sub_adds(bridge: &FakeBridge) -> Vec<Vec<String>> {
    bridge
        .commands()
        .into_iter()
        .filter(|args| args.first().is_some_and(|a| a == "sub-add"))
        .collect()
}

pub(super) fn last_sub_add(bridge: &FakeBridge) -> Vec<String> {
    sub_adds(bridge).pop().unwrap_or_default()
}

pub(super) fn open_request_id(file_id: u64) -> OpenRequest {
    OpenRequest {
        file_id: Some(file_id),
        title: None,
        start_at: StartAt::Beginning,
        paused: false,
    }
}

pub(super) fn json_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

pub(super) fn wait_sub_adds(
    bridge: &FakeBridge,
    count: usize,
    timeout: Duration,
) -> Vec<Vec<String>> {
    let start = Instant::now();
    loop {
        let adds = sub_adds(bridge);
        if adds.len() >= count || start.elapsed() >= timeout {
            return adds;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
