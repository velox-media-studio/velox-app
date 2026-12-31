//! A session over a real libmpv, with a recording store and listener.
//! The bridge sets `vo=null` and `ao=null`, so nothing is shown or heard.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use velox_player::{
    MpvBridge, PlaybackStatus, PlayerEvent, PlayerListener, PlayerPlatform, PlayerState,
    PropertyValue,
};
use velox_session::{
    Clock, OpenRequest, PlayerSession, ProgressSample, ProgressStore, SessionOptions, StartAt,
};

use super::mpv::EventSink;
pub use super::mpv::{require_libmpv, RealMpvBridge, TestDir};

/// Generous: it only stops a broken test from hanging.
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct Store {
    pub log: Mutex<Vec<ProgressSample>>,
    saved: Mutex<HashMap<u64, ProgressSample>>,
    pub broken: AtomicBool,
}

impl Store {
    pub fn saved(&self, file_id: u64) -> Option<ProgressSample> {
        self.saved.lock().unwrap().get(&file_id).cloned()
    }
}

impl ProgressStore for Store {
    fn resume_position(&self, file_id: u64) -> Option<u64> {
        let sample = self.saved(file_id)?;
        (!sample.completed).then_some(sample.position_ms)
    }

    fn save(&self, sample: &ProgressSample) -> Result<(), String> {
        if self.broken.load(Ordering::SeqCst) {
            return Err("disk full".into());
        }
        self.log.lock().unwrap().push(sample.clone());
        self.saved
            .lock()
            .unwrap()
            .insert(sample.file_id, sample.clone());
        Ok(())
    }
}

type Hook = Box<dyn Fn(&PlayerState) + Send + Sync>;

#[derive(Default)]
pub struct Seen {
    pub states: Mutex<Vec<PlayerState>>,
    pub calls: AtomicUsize,
    /// Runs inside every state callback.
    pub hook: Mutex<Option<Arc<Hook>>>,
}

impl PlayerListener for Seen {
    fn on_state_changed(&self, state: &PlayerState) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.states.lock().unwrap().push(state.clone());
        let hook = self.hook.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(state);
        }
    }

    fn on_position_changed(&self, _: u64, _: Option<u64>, _: u64) {
        self.calls.fetch_add(1, Ordering::SeqCst);
    }
}

/// Real time that a test can move forward, like a machine that slept.
pub struct SkewClock {
    start: Instant,
    pub skew_ms: AtomicU64,
}

impl Clock for SkewClock {
    fn now(&self) -> Duration {
        self.start.elapsed() + Duration::from_millis(self.skew_ms.load(Ordering::SeqCst))
    }
}

struct Sink(Arc<PlayerSession>);

impl EventSink for Sink {
    fn on_event(&self, event: PlayerEvent) {
        let _ = self.0.on_event(event);
    }
    fn on_property_changed(&self, name: &str, value: PropertyValue) {
        let _ = self.0.on_property_changed(name, value);
    }
}

pub struct Player {
    pub session: Arc<PlayerSession>,
    pub mpv: Arc<RealMpvBridge>,
    pub store: Arc<Store>,
    pub seen: Arc<Seen>,
    pub clock: Arc<SkewClock>,
    pub dir: TestDir,
    pump: Option<JoinHandle<()>>,
}

impl Player {
    /// `None` when there is no libmpv to test against.
    pub fn with(change: impl FnOnce(&mut SessionOptions)) -> Option<Self> {
        let library = require_libmpv()?;
        let dir = TestDir::new("user");
        let mpv = Arc::new(RealMpvBridge::new(&library).expect("libmpv"));
        let store = Arc::new(Store::default());
        let seen = Arc::new(Seen::default());
        let clock = Arc::new(SkewClock {
            start: Instant::now(),
            skew_ms: AtomicU64::new(0),
        });
        let mut options = SessionOptions::new(
            velox_player::PlayerConfig::for_platform(PlayerPlatform::Linux),
            dir.path().join("cache"),
        );
        options.progress_store = Arc::clone(&store) as _;
        options.clock = Arc::clone(&clock) as _;
        change(&mut options);
        let session = PlayerSession::with_options(
            Arc::clone(&mpv) as Arc<dyn MpvBridge>,
            Arc::clone(&seen) as _,
            options,
        )
        .expect("session");
        let pump = mpv.spawn_pump(Arc::new(Sink(Arc::clone(&session))));
        Some(Self {
            session,
            mpv,
            store,
            seen,
            clock,
            dir,
            pump: Some(pump),
        })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn property(&self, name: &str) -> String {
        self.mpv
            .get_property_string(name)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// The last states the app was told about.
    pub fn dump(&self) {
        let states = self.seen.states.lock().unwrap();
        for state in states.iter().skip(states.len().saturating_sub(12)) {
            eprintln!("  seen {}", brief(state));
        }
    }

    pub fn wait_within(
        &self,
        limit: Duration,
        what: &str,
        mut done: impl FnMut(&PlayerState) -> bool,
    ) -> PlayerState {
        let started = Instant::now();
        loop {
            let state = self.session.state();
            if done(&state) {
                return state;
            }
            if started.elapsed() >= limit {
                self.dump();
            }
            assert!(
                started.elapsed() < limit,
                "never happened: {what}; {}; mpv time-pos={} eof={} idle={}",
                brief(&state),
                self.property("time-pos"),
                self.property("eof-reached"),
                self.property("idle-active"),
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn wait(&self, what: &str, done: impl FnMut(&PlayerState) -> bool) -> PlayerState {
        self.wait_within(LIMIT, what, done)
    }

    pub fn playing_at(&self, position_ms: u64) -> PlayerState {
        self.wait(&format!("playing at {position_ms}"), |s| {
            s.status == PlaybackStatus::Playing && !s.seeking && s.position_ms >= position_ms
        })
    }

    pub fn paused(&self) -> PlayerState {
        self.wait("paused", |s| {
            s.status == PlaybackStatus::Paused && !s.seeking
        })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.session.close();
        self.mpv.quit();
        if let Some(pump) = self.pump.take() {
            // Always: the handle must outlive the thread waiting on it.
            let _ = pump.join();
        }
    }
}

pub fn brief(s: &PlayerState) -> String {
    format!(
        "status={:?} open_id={} pos={} dur={:?} buffered={:?} seeking={} paused={} error={:?} open_error={:?} connection={:?}",
        s.status,
        s.open_id,
        s.position_ms,
        s.duration_ms,
        s.buffered_ms,
        s.seeking,
        s.paused,
        s.error,
        s.open_error,
        s.connection,
    )
}

pub fn request(file_id: u64, start_at: StartAt, paused: bool) -> OpenRequest {
    OpenRequest {
        file_id: Some(file_id),
        title: None,
        start_at,
        paused,
    }
}

/// A tone of `ms`, `rate` samples a second, 16 bit.
pub fn wav(ms: u64, rate: u32, channels: u16) -> Vec<u8> {
    let frames = (rate as u64 * ms / 1000) as u32;
    let block = channels * 2;
    let len = frames * block as u32;
    let mut out = Vec::with_capacity(44 + len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * block as u32).to_le_bytes());
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&len.to_le_bytes());
    for index in 0..frames * channels as u32 {
        let sample = ((index % 40) as i16 - 20) * 100;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}
