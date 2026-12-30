//! A player and a listener that let a test act in the middle of a call.

use super::support::*;
use super::*;

pub(super) type DoubleHook = Arc<dyn Fn(&str, f64) + Send + Sync>;

/// Wraps [`FakeBridge`] so a test can stop a volume write just before it
/// reaches the player, or keep descriptors open after `stop` like real mpv.
pub(super) struct HookBridge {
    pub(super) inner: Arc<FakeBridge>,
    pub(super) double_hook: Mutex<Option<DoubleHook>>,
    /// Descriptors the player has taken over and not closed yet.
    pub(super) held_fds: Mutex<Vec<i32>>,
    pub(super) hold_fds: AtomicBool,
}

impl HookBridge {
    pub(super) fn new() -> Self {
        Self {
            inner: Arc::new(FakeBridge::new()),
            double_hook: Mutex::new(None),
            held_fds: Mutex::new(Vec::new()),
            hold_fds: AtomicBool::new(false),
        }
    }
}

impl MpvBridge for HookBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.inner.set_option(name, value)
    }
    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        self.inner.set_property_string(name, value)
    }
    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        self.inner.set_property_bool(name, value)
    }
    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        let hook = self.double_hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(name, value);
        }
        self.inner.set_property_double(name, value)
    }
    fn command(&self, args: &[String]) -> Result<(), String> {
        self.inner.command(args)
    }
    fn initialize(&self) -> Result<(), String> {
        Ok(())
    }
    fn observe_property(&self, _name: &str, _format: PropertyFormat) -> Result<(), String> {
        Ok(())
    }
    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        if self.hold_fds.load(Ordering::SeqCst) {
            if let Some(raw) = args
                .get(1)
                .and_then(|url| url.strip_prefix("fdclose://"))
                .and_then(|raw| raw.parse::<i32>().ok())
            {
                self.held_fds.lock().unwrap().push(raw);
                let id = self.inner.next_entry.fetch_add(1, Ordering::SeqCst);
                self.inner.last_entry.store(id, Ordering::SeqCst);
                let hook = self.inner.load_hook.lock().unwrap().clone();
                if let Some(hook) = hook {
                    hook(id);
                }
                return Ok(id);
            }
        }
        self.inner.load_file(args)
    }
    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        self.inner.get_property_string(name)
    }
}

pub(super) struct CallbackListener {
    pub(super) session: Mutex<Option<Arc<PlayerSession>>>,
    pub(super) states: Mutex<Vec<PlayerState>>,
    #[allow(clippy::type_complexity)]
    pub(super) action: Mutex<Option<Box<dyn FnMut(&PlayerSession, &PlayerState) -> bool + Send>>>,
}

impl CallbackListener {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            session: Mutex::new(None),
            states: Mutex::new(Vec::new()),
            action: Mutex::new(None),
        })
    }
    /// Runs `action` on every state until it returns true.
    pub(super) fn on_state(
        &self,
        action: impl FnMut(&PlayerSession, &PlayerState) -> bool + Send + 'static,
    ) {
        *self.action.lock().unwrap() = Some(Box::new(action));
    }
    pub(super) fn last(&self) -> PlayerState {
        self.states.lock().unwrap().last().cloned().unwrap()
    }
}

impl PlayerListener for CallbackListener {
    fn on_state_changed(&self, state: &PlayerState) {
        self.states.lock().unwrap().push(state.clone());
        let session = self.session.lock().unwrap().clone();
        let action = self.action.lock().unwrap().take();
        if let (Some(session), Some(mut action)) = (session, action) {
            if !action(&session, state) {
                let mut slot = self.action.lock().unwrap();
                if slot.is_none() {
                    *slot = Some(action);
                }
            }
        }
    }
    fn on_position_changed(&self, _position_ms: u64, _buffered_ms: Option<u64>, _open_id: u64) {}
}

pub(super) fn env_with_listener(
    configure: impl FnOnce(&mut SessionOptions),
) -> (TestEnv, Arc<CallbackListener>) {
    let dir = TempDir::new();
    let bridge = Arc::new(FakeBridge::new());
    let store = Arc::new(RecordingStore::new());
    let clock = Arc::new(ManualClock::new());
    let listener = CallbackListener::new();
    let mut options = SessionOptions::new(PlayerConfig::default(), dir.path().join("cache"));
    options.progress_store = store.clone();
    options.clock = clock.clone();
    configure(&mut options);
    let session = PlayerSession::with_options(bridge.clone(), listener.clone(), options).unwrap();
    bridge.connect(&session);
    *listener.session.lock().unwrap() = Some(session.clone());
    (
        TestEnv {
            session,
            bridge,
            store,
            clock,
            dir,
        },
        listener,
    )
}

pub(super) fn release(listener: &CallbackListener) {
    listener.action.lock().unwrap().take();
    listener.session.lock().unwrap().take();
}

/// `keep-open=yes`: mpv reports the end through `eof-reached`, not EndFile.
pub(super) fn reach_eof(env: &TestEnv, seconds: f64) {
    set_time_pos(env, seconds);
    notify_property(env, "eof-reached", PropertyValue::Flag(true)).unwrap();
    env.session.test_settle();
}

pub(super) fn replay_from_start(env: &TestEnv) {
    env.session.play().unwrap();
    env.session.test_settle();
    env.session.on_event(PlayerEvent::Seek).unwrap();
    notify_property(env, "eof-reached", PropertyValue::Flag(false)).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    set_time_pos(env, 1.0);
    assert_eq!(env.session.state().status, PlaybackStatus::Playing);
}

pub(super) fn seekable(env: &TestEnv) {
    env.session
        .on_property_changed("seekable", PropertyValue::Flag(true))
        .unwrap();
}
